//! On-demand public SKU prices and project quota, using only the Cloud Shell host identity.
use crate::{ApiResult, Shared, bad, cloud_projects::google_json, compute, vm_plan};
use axum::{Json, extract::State};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub mod gpu_quota;

const BILLING: &str = "https://cloudbilling.googleapis.com/v1beta/skus";
const COMPUTE: &str = "https://compute.googleapis.com/compute/v1/projects";
const IPV4: &str = "C054-7F72-A02E";

#[derive(Deserialize)]
pub struct Request {
    project: String,
    zone: String,
    machine: String,
}

// Google Cloud on-demand SKU groups for Linux predefined VMs. These are identifiers,
// never prices. The US Central location uses Americas CPU/RAM/GPU and US balanced PD.
struct Skus {
    core: &'static str,
    ram: &'static str,
    gpu: Option<&'static str>,
    disk: &'static str,
}

fn family(machine: &str) -> &str {
    machine.split('-').next().unwrap_or_default()
}

fn skus(machine: &str, region: &str) -> ApiResult<Skus> {
    let disk = match region {
        "asia-southeast2" => "7CD6-D519-82F7",
        "asia-southeast1" => "16D2-FC49-A127",
        "us-central1" => "6AE1-525F-8B80",
        _ => return Err(bad("Region tidak didukung.")),
    };
    let (core, ram, gpu) = match (family(machine), region) {
        ("e2", "asia-southeast2") => ("621C-41D1-4D05", "2526-CC04-D642", None),
        ("e2", "asia-southeast1") => ("7102-B9AA-2ACF", "E277-7DC2-2C7D", None),
        ("e2", "us-central1") => ("CF4E-A0C7-E3BF", "F449-33EC-A5EF", None),
        ("n1", "asia-southeast2") => ("E495-6D54-813B", "CDA7-F08D-9E3B", Some("4FA5-3B69-F7D5")),
        ("n1", "asia-southeast1") => ("7ED6-57D6-C844", "0143-7EA7-329F", Some("589B-0FAB-031A")),
        ("n1", "us-central1") => ("2E27-4F75-95CD", "6C71-E844-38BC", Some("88B8-C3ED-03F0")),
        ("g2", "asia-southeast1") => ("B5E8-8750-8D07", "1930-29C0-2AFB", Some("0117-733F-6A96")),
        ("g2", "us-central1") => ("D18E-3563-415F", "F0A4-E3D3-33BD", Some("A88A-5A60-E821")),
        ("a2", "asia-southeast1") => ("10F0-EE60-26C7", "03D0-B47F-1938", Some("D37C-7DA9-71FA")),
        ("a2", "us-central1") => ("2922-40C5-B19F", "2390-DCAF-DA38", Some("039F-D0DA-4055")),
        _ => return Err(bad("SKU mesin belum didukung.")),
    };
    Ok(Skus {
        core,
        ram,
        gpu,
        disk,
    })
}

fn unit_price(body: &Value, sku: &str, unit: &str) -> ApiResult<f64> {
    let rate = &body["rate"];
    let info = &rate["unitInfo"];
    let invalid = || {
        bad(format!(
            "Tarif USD per {unit} tidak tersedia untuk SKU {sku}."
        ))
    };
    let tiers = rate["tiers"].as_array().ok_or_else(invalid)?;
    if body["name"] != format!("skus/{sku}/price")
        || body["currencyCode"] != "USD"
        || info["unit"] != unit
        || tiers.len() != 1
        || tiers[0]["startAmount"]["value"] != "0"
    {
        return Err(invalid());
    }
    let quantity = info["unitQuantity"]["value"]
        .as_str()
        .and_then(|v| v.parse::<f64>().ok())
        .ok_or_else(invalid)?;
    let money = &tiers[0]["listPrice"];
    if money["currencyCode"] != "USD" {
        return Err(invalid());
    }
    // Protobuf JSON omits zero-valued units and nanos.
    let whole = match money.get("units") {
        None => 0,
        Some(v) => v
            .as_str()
            .and_then(|s| s.parse::<u64>().ok())
            .ok_or_else(invalid)?,
    };
    let nanos = match money.get("nanos") {
        None => 0,
        Some(v) => v
            .as_u64()
            .filter(|n| *n < 1_000_000_000)
            .ok_or_else(invalid)?,
    };
    let value = (whole as f64 + nanos as f64 / 1e9) / quantity;
    if !value.is_finite() || value <= 0.0 {
        return Err(invalid());
    }
    Ok(value)
}

async fn prices(
    http: &reqwest::Client,
    billing: &str,
    project: &str,
    token: &str,
    region: &str,
    choice: &vm_plan::Choice,
) -> ApiResult<Value> {
    let ids = skus(&choice.machine, region)?;
    let get = |sku: &'static str, unit: &'static str| async move {
        let req = http
            .get(format!("{billing}/{sku}/price?currencyCode=USD"))
            .header("x-goog-user-project", project);
        unit_price(&google_json(req, token).await?, sku, unit)
    };
    let (core, ram, gpu, disk, ip) = tokio::try_join!(
        get(ids.core, "h"),
        get(ids.ram, "GiBy.h"),
        async {
            match ids.gpu {
                Some(id) => get(id, "h").await,
                None => Ok(0.0),
            }
        },
        get(ids.disk, "GiBy.mo"),
        get(IPV4, "h")
    )?;
    Ok(
        json!({"compute": core * choice.cpu as f64 + ram * choice.ram as f64,
        "gpu": gpu, "disk": disk, "ipv4": ip}),
    )
}

fn metric(machine: &str) -> ApiResult<Option<&'static str>> {
    match family(machine) {
        "e2" => Ok(None),
        "n1" => Ok(Some("NVIDIA_T4_GPUS")),
        "g2" => Ok(Some("NVIDIA_L4_GPUS")),
        "a2" => Ok(Some("NVIDIA_A100_GPUS")),
        _ => Err(bad("Jenis GPU tidak dikenali.")),
    }
}

#[derive(Serialize)]
struct Quota {
    limit: f64,
    usage: f64,
    remaining: f64,
}

fn quota(body: &Value, name: &str) -> ApiResult<Quota> {
    let invalid = || {
        bad(format!(
            "Kuota {name} belum dapat diverifikasi. Periksa akses Compute Engine dan coba lagi."
        ))
    };
    if !body["quotaStatusWarning"].is_null() {
        return Err(invalid());
    }
    let item = body["quotas"]
        .as_array()
        .and_then(|values| values.iter().find(|v| v["metric"] == name))
        .ok_or_else(invalid)?;
    let read = |key: &str| {
        item[key]
            .as_f64()
            .filter(|n| *n >= 0.0 && n.fract() == 0.0)
            .ok_or_else(invalid)
    };
    let limit = read("limit")?;
    let usage = read("usage")?;
    Ok(Quota {
        limit,
        usage,
        remaining: (limit - usage).max(0.0),
    })
}

#[derive(Serialize)]
struct Availability {
    regional: Quota,
    global: Quota,
    remaining: f64,
}
fn availability(regional: &Value, global: &Value, name: &str) -> ApiResult<Availability> {
    let regional = quota(regional, name)?;
    let global = quota(global, "GPUS_ALL_REGIONS")?;
    let remaining = regional.remaining.min(global.remaining);
    Ok(Availability {
        regional,
        global,
        remaining,
    })
}

async fn quotas(
    http: &reqwest::Client,
    compute: &str,
    project: &str,
    token: &str,
    region: &str,
    name: &str,
) -> ApiResult<Availability> {
    let url = format!("{compute}/{project}");
    let (regional, global) = tokio::try_join!(
        google_json(
            http.get(format!(
                "{url}/regions/{region}?fields=quotas,quotaStatusWarning"
            )),
            token
        ),
        google_json(http.get(format!("{url}?fields=quotas")), token)
    )?;
    availability(&regional, &global, name)
}

fn region(zone: &str) -> ApiResult<&str> {
    zone.rsplit_once('-')
        .map(|v| v.0)
        .filter(|id| vm_plan::REGIONS.iter().any(|r| r.0 == *id))
        .ok_or_else(|| bad("Zona tidak didukung."))
}

pub async fn require_gpu(st: &Shared, project: &str, zone: &str, machine: &str) -> ApiResult<()> {
    let Some(name) = metric(machine)? else {
        return Ok(());
    };
    let region = region(zone)?;
    let token = st.cloud_auth.token(None).await.map_err(bad)?;
    let q = quotas(&st.http, COMPUTE, project, &token, region, name)
        .await
        .map_err(|e| bad(format!("Gagal memeriksa kuota GPU. {}", e.1)))?;
    if q.remaining < 1.0 {
        return Err(bad(format!(
            "Kuota GPU tidak cukup. Sisa {name} di {region} {}, global {}. Diperlukan 1 GPU.",
            q.regional.remaining, q.global.remaining
        )));
    }
    Ok(())
}

pub async fn check(State(st): State<Shared>, Json(req): Json<Request>) -> ApiResult<Json<Value>> {
    let (project, _) = compute::identity(&st).await?;
    if req.project != project {
        return Err(bad("Project berbeda dari Cloud Shell."));
    }
    let region = region(&req.zone)?;
    let choice = vm_plan::machine(&req.machine, &req.zone)?;
    let token = st.cloud_auth.token(None).await.map_err(bad)?;
    let (price, quota) = tokio::join!(
        prices(&st.http, BILLING, &project, &token, region, &choice),
        async {
            match metric(&req.machine)? {
                Some(name) => quotas(&st.http, COMPUTE, &project, &token, region, name)
                    .await
                    .map(Some),
                None => Ok(None),
            }
        }
    );
    // Show each result independently, even if the other service is disabled.
    let can_enable = [price.as_ref().err(), quota.as_ref().err()]
        .into_iter()
        .flatten()
        .any(|e| e.0 == axum::http::StatusCode::FORBIDDEN);
    Ok(Json(json!({
        "rates": price.as_ref().ok(), "price_error": price.as_ref().err().map(|e| &e.1),
        "quota": quota.as_ref().ok(), "quota_error": quota.as_ref().err().map(|e| &e.1),
        "can_enable": can_enable,
        "checked_at": crate::db::now()
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn read_google_rates_and_quota_for_one_selected_machine() {
        use axum::{
            Router,
            extract::{Path, Query},
            http::HeaderMap,
            routing::get,
        };
        use std::collections::HashMap;
        let app = Router::new()
            .route("/skus/{sku}/price", get(|Path(sku): Path<String>, headers: HeaderMap,
                Query(params): Query<HashMap<String,String>>| async move {
                assert_eq!(headers["authorization"], "Bearer fake");
                assert_eq!(headers["x-goog-user-project"], "demo-project");
                assert_eq!(params["currencyCode"], "USD");
                let (unit, nanos) = match sku.as_str() {
                    "B5E8-8750-8D07" => ("h", 30_000_000),
                    "1930-29C0-2AFB" => ("GiBy.h", 5_000_000),
                    "0117-733F-6A96" => ("h", 600_000_000),
                    "16D2-FC49-A127" => ("GiBy.mo", 120_000_000),
                    IPV4 => ("h", 6_000_000),
                    _ => panic!("Unexpected SKU"),
                };
                Json(json!({"name":format!("skus/{sku}/price"), "currencyCode":"USD",
                    "rate":{"unitInfo":{"unit":unit,"unitQuantity":{"value":"1"}},
                    "tiers":[{"startAmount":{"value":"0"},"listPrice":{"currencyCode":"USD","nanos":nanos}}]}}))
            }))
            .route("/projects/demo-project/regions/asia-southeast1", get(|headers: HeaderMap| async move {
                assert_eq!(headers["authorization"], "Bearer fake");
                Json(json!({"quotas":[{"metric":"NVIDIA_L4_GPUS","usage":1,"limit":3}]}))
            }))
            .route("/projects/demo-project", get(|| async {
                Json(json!({"quotas":[{"metric":"GPUS_ALL_REGIONS","usage":3,"limit":4}]}))
            }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let root = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let machine = vm_plan::machine("g2-standard-4", "asia-southeast1-a").unwrap();
        let cost = prices(
            &http,
            &format!("{root}/skus"),
            "demo-project",
            "fake",
            "asia-southeast1",
            &machine,
        )
        .await
        .unwrap();
        assert_eq!(
            cost,
            json!({"compute":0.2,"gpu":0.6,"disk":0.12,"ipv4":0.006})
        );
        let available = quotas(
            &http,
            &format!("{root}/projects"),
            "demo-project",
            "fake",
            "asia-southeast1",
            "NVIDIA_L4_GPUS",
        )
        .await
        .unwrap();
        assert_eq!(available.remaining, 1.);
        task.abort();
    }

    #[test]
    fn billing_money_units_and_tiers() {
        let mut p = json!({"name":"skus/id/price","currencyCode":"USD","rate":{
            "unitInfo":{"unit":"GiBy.mo","unitQuantity":{"value":"1"}},
            "tiers":[{"startAmount":{"value":"0"},"listPrice":{"currencyCode":"USD","nanos":120000000}}]}});
        assert_eq!(unit_price(&p, "id", "GiBy.mo").unwrap(), 0.12);
        assert!(unit_price(&p, "id", "h").is_err());
        assert!(unit_price(&p, "wrong", "GiBy.mo").is_err());
        p["rate"]["tiers"][0]["listPrice"]["units"] = json!("2");
        p["rate"]["unitInfo"]["unitQuantity"]["value"] = json!("2");
        assert_eq!(unit_price(&p, "id", "GiBy.mo").unwrap(), 1.06);
        p["rate"]["tiers"][0]["listPrice"]["currencyCode"] = json!("IDR");
        assert!(unit_price(&p, "id", "GiBy.mo").is_err());
        p["rate"]["tiers"][0]["listPrice"]["currencyCode"] = json!("USD");
        p["rate"]["tiers"].as_array_mut().unwrap().push(json!({}));
        assert!(unit_price(&p, "id", "GiBy.mo").is_err());
    }

    #[test]
    fn every_deployable_machine_has_a_matching_sku_and_quota_type() {
        for c in vm_plan::preset(vm_plan::PRESETS[0].0).unwrap().options {
            let zone = &c.zones[0];
            let ids = skus(&c.machine, region(zone).unwrap()).unwrap();
            assert_eq!(ids.gpu.is_some(), metric(&c.machine).unwrap().is_some());
            assert_eq!(c.cpu, vm_plan::machine(&c.machine, zone).unwrap().cpu);
        }
        assert!(vm_plan::machine("g2-standard-4", "asia-southeast2-a").is_err());
        assert!(vm_plan::machine("n1-standard-4", "asia-southeast2-c").is_err());
        assert!(metric("unknown").is_err());
        assert_eq!(metric("g2-standard-4").unwrap(), Some("NVIDIA_L4_GPUS"));
        assert_eq!(metric("a2-highgpu-1g").unwrap(), Some("NVIDIA_A100_GPUS"));
    }

    #[test]
    fn standard_gpu_quota_is_limited_by_both_scopes() {
        let name = metric("n1-standard-4").unwrap().unwrap();
        let mut r = json!({"quotas":[{"metric":"PREEMPTIBLE_NVIDIA_T4_GPUS","limit":100,"usage":0},
            {"metric":"NVIDIA_T4_GPUS","limit":4,"usage":1}]});
        let mut g = json!({"quotas":[{"metric":"GPUS_ALL_REGIONS","limit":2,"usage":1}]});
        assert_eq!(availability(&r, &g, name).unwrap().remaining, 1.);
        g["quotas"][0]["usage"] = json!(2);
        assert_eq!(availability(&r, &g, name).unwrap().remaining, 0.);
        g["quotas"][0]["usage"] = json!(0);
        r["quotas"][1]["usage"] = json!(5);
        assert_eq!(availability(&r, &g, name).unwrap().remaining, 0.);
        assert!(availability(&r, &g, "NVIDIA_L4_GPUS").is_err());
        assert!(availability(&r, &json!({}), name).is_err());
        r["quotaStatusWarning"] = json!({"code":"NO_RESULTS_ON_PAGE"});
        assert!(availability(&r, &g, name).is_err());
        r["quotaStatusWarning"] = Value::Null;
        r["quotas"][1]["usage"] = Value::Null;
        assert!(availability(&r, &g, name).is_err());
    }
}
