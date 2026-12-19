//! Read and adjust standard GPU quota preferences for the current Cloud Shell project.
//! Google owns the latest preference per quota + dimensions, including changes made
//! outside the dashboard. Only Compute Engine's actual limits authorize deployment.
use super::{COMPUTE, Quota, Request, metric, quotas, region};
use crate::{ApiResult, AppError, Shared, bad, cloud_projects, compute, vm_plan};
use axum::{Json, extract::State, http::StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashSet;

const ROOT: &str = "https://cloudquotas.googleapis.com/v1";
const SERVICE: &str = "compute.googleapis.com";
const DISABLED: &str = "Cloud Quotas API belum aktif. Aktifkan untuk melihat dan mengajukan perubahan kuota. Jika baru diaktifkan, tunggu beberapa menit lalu periksa kembali.";

type Reply = ApiResult<Json<Value>>;

#[derive(Deserialize)]
pub struct Increase {
    #[serde(flatten)]
    vm: Request,
    #[serde(flatten)]
    details: Details,
    scope: String,
    target: i64,
}

#[derive(Deserialize)]
pub struct CombinedIncrease {
    #[serde(flatten)]
    vm: Request,
    #[serde(flatten)]
    details: Details,
    global: i64,
    regional: i64,
}

#[derive(Deserialize)]
struct Details {
    email: String,
    reason: String,
    confirm: bool,
}

impl Details {
    fn validate(&self, targets: &[i64]) -> ApiResult<()> {
        if !self.confirm {
            return Err(bad("Konfirmasikan pengajuan kenaikan kuota GPU."));
        }
        if targets
            .iter()
            .any(|target| !(1..=i32::MAX as i64).contains(target))
        {
            return Err(bad("Batas kuota tidak valid."));
        }
        let email = self.email.trim();
        let valid = email.split_once('@').is_some_and(|(user, domain)| {
            !user.is_empty()
                && user.len() <= 64
                && domain.contains('.')
                && domain.split('.').all(|s| {
                    !s.is_empty()
                        && !s.starts_with('-')
                        && !s.ends_with('-')
                        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                })
                && user
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b".!#$%&'*+/=?^_\x60{|}~-".contains(&b))
        });
        if email.len() > 254 || !valid {
            return Err(bad("Masukkan email kontak yang valid."));
        }
        if !(1..=1000).contains(&self.reason.trim().chars().count()) {
            return Err(bad("Alasan pengajuan harus terdiri dari 1–1.000 karakter."));
        }
        Ok(())
    }
}

struct Client<'a> {
    http: &'a reqwest::Client,
    project: &'a str,
    token: String,
    parent: String,
    root: &'a str,
}

impl Client<'_> {
    async fn send(&self, req: reqwest::RequestBuilder, write: bool) -> ApiResult<Value> {
        let req = req.header("x-goog-user-project", self.project);
        cloud_projects::google_json(req, &self.token)
            .await
            .map_err(|e| {
                let msg = e.1.to_lowercase();
                if e.0 == StatusCode::FORBIDDEN
                    && (msg.contains("service_disabled")
                        || msg.contains("has not been used")
                        || msg.contains("is disabled"))
                {
                    AppError(e.0, DISABLED.into())
                } else if e.0 == StatusCode::FORBIDDEN {
                    let permission = if write {
                        "cloudquotas.quotas.update"
                    } else {
                        "cloudquotas.quotas.get"
                    };
                    AppError(
                        e.0,
                        format!(
                            "Periksa izin {permission} dan akses billing di project ini. {}",
                            e.1
                        ),
                    )
                } else if e.0 == StatusCode::CONFLICT {
                    AppError(
                        e.0,
                        "Pengajuan sudah ada atau berubah. Periksa kembali status dari Google."
                            .into(),
                    )
                } else if write && e.0.is_server_error() {
                    AppError(
                        e.0,
                        "Belum ada konfirmasi dari Google. Periksa status sebelum mengirim ulang."
                            .into(),
                    )
                } else {
                    e
                }
            })
    }

    // Restrict responses to quota identifiers, eligibility and request state.
    // Don't fetch contact details or other users' justifications.
    async fn list(&self, collection: &str, fields: &str) -> ApiResult<Vec<Value>> {
        let key = collection.rsplit('/').next().unwrap();
        let url = reqwest::Url::parse(&format!("{}/{}/{}", self.root, self.parent, collection))
            .map_err(|_| bad("Alamat Cloud Quotas API tidak valid."))?;
        let fields = format!("nextPageToken,{key}({fields})");
        let mut rows = Vec::new();
        let mut page = String::new();
        let mut seen = HashSet::new();
        loop {
            let mut page_url = url.clone();
            page_url
                .query_pairs_mut()
                .append_pair("pageSize", "500")
                .append_pair("fields", &fields);
            if !page.is_empty() {
                page_url.query_pairs_mut().append_pair("pageToken", &page);
            }
            let mut data = self.send(self.http.get(page_url), false).await?;
            match data[key].take() {
                Value::Array(items) => rows.extend(items),
                Value::Null => (),
                _ => return Err(bad("Daftar kuota Google tidak valid.")),
            }
            page = data["nextPageToken"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            if page.is_empty() {
                return Ok(rows);
            }
            if !seen.insert(page.clone()) || seen.len() > 100 {
                return Err(bad("Daftar kuota belum lengkap. Coba lagi."));
            }
        }
    }

    async fn read(&self, gpu: &str, region: &str, compute_root: &str) -> ApiResult<Report> {
        let (limits, infos, preferences) = tokio::try_join!(
            quotas(
                self.http,
                compute_root,
                self.project,
                &self.token,
                region,
                gpu
            ),
            self.list(
                "services/compute.googleapis.com/quotaInfos",
                "quotaId,metric,dimensions,isFixed,quotaIncreaseEligibility"
            ),
            self.list(
                "quotaPreferences",
                "name,service,quotaId,dimensions,quotaConfig,reconciling,updateTime,etag"
            ),
        )?;
        Ok(Report {
            global: Scope::resolve(
                limits.global,
                "GPUS_ALL_REGIONS",
                region,
                &infos,
                &preferences,
            ),
            regional: Scope::resolve(limits.regional, gpu, region, &infos, &preferences),
        })
    }

    async fn submit(&self, scope: &mut Scope, target: i64, details: &Details) -> ApiResult<()> {
        if let Some(reason) = &scope.blocked {
            return Err(bad(reason.clone()));
        }
        if scope.pending() {
            return Err(bad("Google masih meninjau pengajuan untuk kuota ini."));
        }
        if scope.awaiting_activation() {
            return Err(bad(
                "Batas baru telah disetujui. Periksa kembali setelah Compute Engine memperbarui kuota.",
            ));
        }
        if target as f64 <= scope.quota.limit.max(scope.quota.usage) {
            return Err(bad(
                "Batas baru harus lebih tinggi dari kuota saat ini. Periksa kembali status.",
            ));
        }
        let mut annotations = scope.previous["quotaConfig"]["annotations"].clone();
        if !annotations.is_object() {
            annotations = json!({});
        }
        // A rejected increase from 2 to 3 can return grantedValue=2.
        annotations["llmd-baseline"] = json!((scope.quota.limit as i64).to_string());
        annotations["llmd-target"] = json!(target.to_string());
        let mut body = json!({
            "service": SERVICE, "quotaId":scope.quota_id, "dimensions":scope.dimensions,
            "quotaConfig":{"preferredValue":target.to_string(),"annotations":annotations},
            "contactEmail": details.email.trim(), "justification":details.reason.trim(),
        });
        let base = format!("{}/quotaPreferences", self.parent);
        let req = if scope.previous.is_null() {
            self.http.post(format!("{}/{base}", self.root))
        } else {
            let name = scope.previous["name"].as_str().unwrap_or_default();
            let id = name.strip_prefix(&format!("{base}/")).unwrap_or_default();
            if id.is_empty()
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            {
                return Err(bad("ID pengajuan Google tidak valid untuk project ini."));
            }
            body["name"] = json!(name);
            body["etag"] = json!(
                scope.previous["etag"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| bad(
                        "Versi pengajuan belum tersedia. Periksa status sebelum mengirim ulang."
                    ))?
            );
            self.http.patch(format!("{}/{name}?updateMask=quotaConfig.preferredValue,quotaConfig.annotations,contactEmail,justification", self.root))
        };
        let response = self.send(req.json(&body), true).await?;
        let result = summary(&response)
            .filter(|r| r.requested == target && scope.matches(&response))
            .ok_or_else(|| bad("Google belum mengonfirmasi nilai kuota. Periksa status sebelum mengirim ulang."))?;
        scope.request = Some(result);
        Ok(())
    }

    async fn submit_missing(&self, mut quota: Scope, target: i64, details: &Details) -> Outcome {
        // Both quotas cover the same one-GPU VM. Recheck the current state in
        // case the other request succeeded in a previous attempt or another tab.
        if quota.quota.remaining >= 1.0 || quota.pending() || quota.awaiting_activation() {
            return Outcome {
                quota,
                sent: false,
                error: None,
            };
        }
        let result = self.submit(&mut quota, target, details).await;
        Outcome {
            quota,
            sent: result.is_ok(),
            error: result.err().map(|e| e.1),
        }
    }

    async fn submit_both(&self, report: Report, input: &CombinedIncrease) -> Value {
        // Google processes preferences independently. Always collect both
        // outcomes, including the successful one if the other write fails.
        let (global, regional) = tokio::join!(
            self.submit_missing(report.global, input.global, &input.details),
            self.submit_missing(report.regional, input.regional, &input.details)
        );
        json!({ "global": global, "regional": regional })
    }
}

#[derive(Serialize)]
struct Outcome {
    quota: Scope,
    sent: bool,
    error: Option<String>,
}

#[derive(Serialize)]
struct Report {
    global: Scope,
    regional: Scope,
}

#[derive(Serialize)]
struct Scope {
    #[serde(flatten)]
    quota: Quota,
    blocked: Option<String>,
    request: Option<Summary>,
    #[serde(skip)]
    quota_id: String,
    #[serde(skip)]
    dimensions: Value,
    #[serde(skip)]
    previous: Value,
}

fn eligibility(info: &Value) -> Option<String> {
    let eligible = &info["quotaIncreaseEligibility"];
    let reason = eligible["ineligibilityReason"].as_str().unwrap_or_default();
    let message = match reason {
        "NO_VALID_BILLING_ACCOUNT" => {
            "Google memerlukan akun billing berbayar yang aktif untuk kenaikan kuota."
        }
        "NOT_ENOUGH_USAGE_HISTORY" => {
            "Google memerlukan riwayat penggunaan project yang lebih panjang."
        }
        "NOT_SUPPORTED" => "Google tidak menerima pengajuan untuk kuota ini.",
        _ if info["isFixed"] == true => "Kuota ini ditetapkan oleh Google dan tidak dapat diubah.",
        _ if eligible["isEligible"] == false || reason == "OTHER" => {
            "Project belum memenuhi syarat kenaikan kuota menurut Google."
        }
        _ => return None,
    };
    Some(message.into())
}

impl Scope {
    fn pending(&self) -> bool {
        self.request.as_ref().is_some_and(|r| r.status == "pending")
    }

    fn awaiting_activation(&self) -> bool {
        self.request
            .as_ref()
            .and_then(|r| r.granted)
            .is_some_and(|n| n == -1 || n as f64 > self.quota.limit)
    }

    fn matches(&self, p: &Value) -> bool {
        p["service"] == SERVICE
            && p["quotaId"] == self.quota_id
            && (p["dimensions"] == self.dimensions
                || (p["dimensions"].is_null() && self.dimensions == json!({})))
    }

    fn resolve(quota: Quota, metric: &str, region: &str, infos: &[Value], prefs: &[Value]) -> Self {
        let mut scope = Self {
            quota,
            request: None,
            blocked: None,
            quota_id: String::new(),
            dimensions: Value::Null,
            previous: Value::Null,
        };
        // Cloud Quotas uses a GPU family dimension for L4. T4 and A100
        // have dedicated metrics. Never fall back to Spot, VWS or committed quota.
        let direct = format!("{SERVICE}/{}", metric.to_ascii_lowercase());
        let mut candidates = Vec::new();
        if metric == "NVIDIA_L4_GPUS" {
            candidates.push((
                "compute.googleapis.com/gpus_per_gpu_family",
                json!({"region":region,"gpu_family":"NVIDIA_L4"}),
            ));
        }
        let dimensions = if metric == "GPUS_ALL_REGIONS" {
            json!({})
        } else {
            json!({"region":region})
        };
        candidates.push((&direct, dimensions));
        for (key, dims) in candidates {
            let mut valid = infos.iter().filter(|info| {
                if info["metric"] != key || info["quotaId"].as_str().is_none_or(str::is_empty) {
                    return false;
                }
                let keys = info["dimensions"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                keys.len() == dims.as_object().unwrap().len()
                    && keys
                        .iter()
                        .all(|k| k.as_str().is_some_and(|s| dims.get(s).is_some()))
            });
            let Some(info) = valid.next() else { continue };
            if valid.next().is_some() {
                break;
            }
            scope.quota_id = info["quotaId"].as_str().unwrap().into();
            scope.dimensions = dims;
            scope.blocked = eligibility(info);
            let mut matching = prefs.iter().filter(|p| scope.matches(p));
            if let Some(pref) = matching.next() {
                if matching.next().is_some() {
                    scope.blocked = Some(
                        "Ada beberapa pengaturan untuk kuota ini. Periksa di Google Cloud.".into(),
                    );
                } else {
                    scope.previous = pref.clone();
                    scope.request = summary(pref);
                    if scope.request.is_none() {
                        scope.blocked = Some("Status pengajuan belum dapat diverifikasi.".into());
                    }
                }
            }
            return scope;
        }
        scope.blocked = Some(
            "Google belum menyediakan informasi kuota ini untuk pengajuan melalui API.".into(),
        );
        scope
    }
}

#[derive(Serialize)]
struct Summary {
    id: String,
    status: &'static str,
    requested: i64,
    granted: Option<i64>,
    detail: String,
    updated_at: String,
}

fn number(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| value.as_str()?.parse().ok())
}

fn summary(pref: &Value) -> Option<Summary> {
    let config = &pref["quotaConfig"];
    let requested = number(&config["preferredValue"])?;
    let granted = number(&config["grantedValue"]);
    let annotations = &config["annotations"];
    let baseline = number(&annotations["llmd-baseline"])
        .filter(|_| number(&annotations["llmd-target"]) == Some(requested));
    let detail = config["stateDetail"].as_str().unwrap_or_default();
    let status = match granted {
        _ if pref["reconciling"] == true => "pending",
        Some(n) if n == -1 || (requested >= 0 && n >= requested) => "approved",
        _ if detail.to_ascii_lowercase().contains("denied") => "denied",
        Some(n) if n <= baseline.unwrap_or(0) => "denied",
        Some(_) if baseline.is_some() || detail.to_ascii_lowercase().contains("partial") => {
            "partial"
        }
        _ => "closed",
    };
    Some(Summary {
        id: config["traceId"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or_else(|| pref["name"].as_str()?.rsplit('/').next())
            .unwrap_or_default()
            .into(),
        status,
        requested,
        granted,
        detail: detail.chars().take(600).collect(),
        updated_at: pref["updateTime"].as_str().unwrap_or_default().into(),
    })
}

async fn load<'a>(st: &'a Shared, vm: &'a Request) -> ApiResult<(Client<'a>, Report)> {
    vm_plan::machine(&vm.machine, &vm.zone)?;
    let region = region(&vm.zone)?;
    let gpu = metric(&vm.machine)?.ok_or_else(|| bad("Pilih mesin GPU untuk mengajukan kuota."))?;
    let (project, _) = compute::identity(st).await?;
    if vm.project != project {
        return Err(bad("Project berbeda dari Cloud Shell."));
    }
    let token = st.cloud_auth.token(None).await.map_err(bad)?;
    let number = cloud_projects::project_number(st, &project, &token, false).await?;
    let client = Client {
        http: &st.http,
        project: &vm.project,
        token,
        root: ROOT,
        parent: format!("projects/{number}/locations/global"),
    };
    let report = client.read(gpu, region, COMPUTE).await?;
    Ok((client, report))
}

pub async fn status(State(st): State<Shared>, Json(vm): Json<Request>) -> Reply {
    match load(&st, &vm).await {
        Ok((_, report)) => Ok(Json(json!(report))),
        Err(e) if e.1 == DISABLED => Ok(Json(json!({"api_disabled":true,"message":DISABLED}))),
        Err(e) => Err(e),
    }
}

pub async fn submit(State(st): State<Shared>, Json(input): Json<Increase>) -> Reply {
    input.details.validate(&[input.target])?;
    if !matches!(input.scope.as_str(), "regional" | "global") {
        return Err(bad("Cakupan kuota tidak valid."));
    }
    let (client, mut report) = load(&st, &input.vm).await?;
    let scope = if input.scope == "global" {
        &mut report.global
    } else {
        &mut report.regional
    };
    client.submit(scope, input.target, &input.details).await?;
    Ok(Json(json!(scope)))
}

pub async fn submit_both(State(st): State<Shared>, Json(input): Json<CombinedIncrease>) -> Reply {
    input.details.validate(&[input.global, input.regional])?;
    let (client, report) = load(&st, &input.vm).await?;
    Ok(Json(client.submit_both(report, &input).await))
}

#[cfg(test)]
mod tests;
