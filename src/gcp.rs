//! Kontrol daya VM Compute Engine dari dalam VM itu sendiri.
//!
//! - Info VM (project, zone, nama) dari metadata server GCE.
//! - Token akses dari service account yang terpasang di VM.
//! - Stop VM: `POST compute/v1/projects/{p}/zones/{z}/instances/{nama}/stop`.
//! - Auto-stop: tanpa aktivitas chat/batch selama N menit → VM dimatikan.
//!
//! Menghidupkan VM tidak bisa dari dashboard ini (ikut mati), jadi pakai halaman
//! Starter di Cloud Run (folder `starter/`) atau `deploy/gcp/vm-power.sh start`.

use crate::{Shared, db};
use serde_json::{Value, json};
use std::{
    sync::{
        Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::sync::OnceCell;

const METADATA: &str = "http://metadata.google.internal/computeMetadata/v1";
const COMPUTE: &str = "https://compute.googleapis.com/compute/v1";

#[derive(Clone, Debug, serde::Serialize)]
pub struct VmInfo {
    pub project: String,
    pub zone: String,
    pub name: String,
    pub machine_type: String,
    pub external_ip: String,
    pub fake: bool,
}

pub struct Gcp {
    fake: bool,
    last_activity: AtomicU64,
    active_chats: AtomicUsize,
    info: OnceCell<Option<VmInfo>>,
    token: Mutex<Option<(String, f64)>>,
    fake_status: Mutex<String>,
    pub last_autostop_error: Mutex<Option<String>>,
    md: reqwest::Client,
    api: reqwest::Client,
}

impl Gcp {
    pub fn new(fake: bool) -> Self {
        Gcp {
            fake,
            last_activity: AtomicU64::new(db::now() as u64),
            active_chats: AtomicUsize::new(0),
            info: OnceCell::new(),
            token: Mutex::new(None),
            fake_status: Mutex::new("RUNNING".into()),
            last_autostop_error: Mutex::new(None),
            // metadata server tidak boleh lewat proxy
            md: reqwest::Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(3))
                .build()
                .unwrap(),
            api: reqwest::Client::builder()
                .timeout(Duration::from_secs(20))
                .build()
                .unwrap(),
        }
    }

    /// Tandai ada aktivitas (dipanggil saat chat/batch berjalan).
    pub fn touch(&self) {
        self.last_activity
            .store(db::now() as u64, Ordering::Relaxed);
    }

    pub fn idle_secs(&self) -> u64 {
        if self.active_chats.load(Ordering::Acquire) > 0 {
            return 0;
        }
        (db::now() as u64).saturating_sub(self.last_activity.load(Ordering::Relaxed))
    }

    pub fn chat_activity(&self) -> ChatActivity<'_> {
        self.active_chats.fetch_add(1, Ordering::AcqRel);
        self.touch();
        ChatActivity(self)
    }

    async fn md_get(&self, path: &str) -> Result<String, reqwest::Error> {
        self.md
            .get(format!("{METADATA}/{path}"))
            .header("Metadata-Flavor", "Google")
            .send()
            .await?
            .error_for_status()?
            .text()
            .await
            .map(|s| s.trim().to_string())
    }

    /// Info VM; `None` kalau tidak berjalan di Compute Engine.
    pub async fn info(&self) -> Option<VmInfo> {
        if self.fake {
            return Some(VmInfo {
                project: "demo-project".into(),
                zone: "asia-southeast2-a".into(),
                name: "llm-dashboard-vm".into(),
                machine_type: "n1-standard-8".into(),
                external_ip: "34.101.0.10".into(),
                fake: true,
            });
        }
        self.info
            .get_or_init(|| async {
                let project = self.md_get("project/project-id").await.ok()?;
                let zone = self
                    .md_get("instance/zone")
                    .await
                    .ok()?
                    .rsplit('/')
                    .next()?
                    .to_string();
                let name = self.md_get("instance/name").await.ok()?;
                let machine_type = self
                    .md_get("instance/machine-type")
                    .await
                    .ok()
                    .and_then(|m| m.rsplit('/').next().map(String::from))
                    .unwrap_or_default();
                let external_ip = self
                    .md_get("instance/network-interfaces/0/access-configs/0/external-ip")
                    .await
                    .unwrap_or_default();
                Some(VmInfo {
                    project,
                    zone,
                    name,
                    machine_type,
                    external_ip,
                    fake: false,
                })
            })
            .await
            .clone()
    }

    async fn access_token(&self) -> Result<String, String> {
        if let Some((t, exp)) = self.token.lock().unwrap().clone() {
            if exp - 60.0 > db::now() {
                return Ok(t);
            }
        }
        let txt = self
            .md_get("instance/service-accounts/default/token")
            .await
            .map_err(|e| e.to_string())?;
        let j: Value = serde_json::from_str(&txt).map_err(|e| e.to_string())?;
        let t = j["access_token"]
            .as_str()
            .ok_or("token kosong")?
            .to_string();
        let exp = db::now() + j["expires_in"].as_f64().unwrap_or(300.0);
        *self.token.lock().unwrap() = Some((t.clone(), exp));
        Ok(t)
    }

    fn instance_url(i: &VmInfo) -> String {
        format!(
            "{COMPUTE}/projects/{}/zones/{}/instances/{}",
            i.project, i.zone, i.name
        )
    }

    pub async fn status(&self) -> Value {
        let Some(i) = self.info().await else {
            return json!({ "on_gce": false });
        };
        let mut out = json!({ "on_gce": true });
        if let (Some(o), Ok(Value::Object(iv))) = (out.as_object_mut(), serde_json::to_value(&i)) {
            o.extend(iv);
        }
        if i.fake {
            out["status"] = json!(self.fake_status.lock().unwrap().clone());
            out["gpus"] = json!(["1× nvidia-tesla-t4 (simulasi)"]);
            return out;
        }
        out["status"] = json!("RUNNING");
        match self.access_token().await {
            Ok(tok) => match self
                .api
                .get(Self::instance_url(&i))
                .bearer_auth(tok)
                .send()
                .await
            {
                Ok(r) if r.status().is_success() => {
                    let j: Value = r.json().await.unwrap_or(Value::Null);
                    out["status"] = j["status"].clone();
                    let gpus: Vec<String> = j["guestAccelerators"]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .map(|g| {
                                    format!(
                                        "{}× {}",
                                        g["acceleratorCount"],
                                        g["acceleratorType"]
                                            .as_str()
                                            .unwrap_or("")
                                            .rsplit('/')
                                            .next()
                                            .unwrap_or("")
                                    )
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    out["gpus"] = json!(gpus);
                    out["provisioning_model"] = j["scheduling"]["provisioningModel"].clone();
                }
                Ok(r) => {
                    out["api_error"] = json!(perm_hint(
                        r.status().as_u16(),
                        &r.text().await.unwrap_or_default()
                    ))
                }
                Err(e) => out["api_error"] = json!(e.to_string()),
            },
            Err(e) => out["api_error"] = json!(format!("Gagal ambil token: {e}")),
        }
        out
    }

    pub async fn stop_vm(&self, st: &Shared, reason: &str) -> Value {
        let Some(i) = self.info().await else {
            return json!({"ok": false, "error": "Aplikasi tidak berjalan di Compute Engine."});
        };
        let _ = st
            .db
            .set_setting("last_stop", &json!({"at": db::now(), "reason": reason}));
        if i.fake {
            *self.fake_status.lock().unwrap() = "STOPPING".into();
            tracing::warn!("[GCP_FAKE] simulasi stop VM (alasan: {reason})");
            return json!({"ok": true, "fake": true, "message": "Simulasi: VM dimatikan."});
        }
        let tok = match self.access_token().await {
            Ok(t) => t,
            Err(e) => return json!({"ok": false, "error": format!("Gagal ambil token: {e}")}),
        };
        match self
            .api
            .post(format!("{}/stop", Self::instance_url(&i)))
            .bearer_auth(tok)
            .header("content-length", "0")
            .send()
            .await
        {
            Ok(r) if r.status().is_success() => {
                tracing::warn!("VM {} dimatikan (alasan: {reason})", i.name);
                let j: Value = r.json().await.unwrap_or(Value::Null);
                json!({"ok": true, "operation": j["name"]})
            }
            Ok(r) => {
                json!({"ok": false, "error": perm_hint(r.status().as_u16(), &r.text().await.unwrap_or_default())})
            }
            Err(e) => json!({"ok": false, "error": e.to_string()}),
        }
    }
}

fn perm_hint(code: u16, text: &str) -> String {
    if code == 403 {
        return "Akses ditolak (403). Pastikan VM memakai service account dengan role 'VM Power Operator' \
                dan access scope cloud-platform — lihat README bagian 'Izin service account'."
            .into();
    }
    format!(
        "HTTP {code}: {}",
        text.chars().take(300).collect::<String>()
    )
}

pub struct ChatActivity<'a>(&'a Gcp);

impl Drop for ChatActivity<'_> {
    fn drop(&mut self) {
        self.0.touch();
        self.0.active_chats.fetch_sub(1, Ordering::AcqRel);
    }
}

// ------------------------------------------------------------------ auto-stop
pub fn autostop_settings(st: &Shared) -> Value {
    let s = st.db.get_setting("autostop").unwrap_or(json!({}));
    json!({
        "enabled": s["enabled"].as_bool().unwrap_or(false),
        "idle_minutes": s["idle_minutes"].as_u64().unwrap_or(st.cfg.auto_stop_default_min),
    })
}

pub fn autostop_state(st: &Shared) -> Value {
    let mut s = autostop_settings(st);
    let idle = st.gcp.idle_secs();
    let enabled = s["enabled"].as_bool().unwrap_or(false);
    let limit = s["idle_minutes"].as_u64().unwrap_or(60).saturating_mul(60);
    s["idle_seconds"] = json!(idle);
    s["seconds_until_stop"] = if enabled {
        json!(limit.saturating_sub(idle))
    } else {
        Value::Null
    };
    s["last_error"] = json!(st.gcp.last_autostop_error.lock().unwrap().clone());
    s
}

fn batch_running(st: &Shared) -> bool {
    st.db
        .query_one(
            "SELECT COUNT(*) AS n FROM batch_runs WHERE status='running'",
            [],
        )
        .ok()
        .flatten()
        .and_then(|r| r["n"].as_i64())
        .unwrap_or(0)
        > 0
}

pub async fn autostop_loop(st: Shared) {
    tokio::time::sleep(Duration::from_secs(20)).await;
    loop {
        if batch_running(&st) {
            st.gcp.touch();
        }
        let s = autostop_settings(&st);
        if s["enabled"].as_bool() == Some(true) && st.cfg.gcp_enable_power {
            let limit = s["idle_minutes"].as_u64().unwrap_or(60).saturating_mul(60);
            if st.gcp.idle_secs() >= limit
                && st.gcp.info().await.is_some()
                && st.gcp.idle_secs() >= limit
                && autostop_settings(&st) == s
            {
                let mins = limit / 60;
                tracing::warn!("[auto-stop] idle ≥ {mins} menit → stop VM");
                let res = st
                    .gcp
                    .stop_vm(&st, &format!("auto-stop setelah {mins} menit idle"))
                    .await;
                *st.gcp.last_autostop_error.lock().unwrap() = if res["ok"].as_bool() == Some(true) {
                    None
                } else {
                    res["error"].as_str().map(String::from)
                };
                st.gcp.touch(); // kalau gagal, coba lagi setelah periode berikutnya
            }
        }
        tokio::time::sleep(Duration::from_secs(30)).await;
    }
}
