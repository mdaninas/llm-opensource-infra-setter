//! Server-side credentials for the Cloud Run control plane and private inference.

use crate::{Shared, cloud_oauth, cloud_projects};
use reqwest::{Client, Response, redirect::Policy};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;

const METADATA: &str = "http://metadata.google.internal/computeMetadata/v1";
const CONNECT: &str = "Hubungkan akun Google pada halaman Server & VM atau pasang service account pada host dashboard.";

#[derive(Clone)]
pub struct MetadataProject {
    pub id: String,
    pub number: Option<String>,
}

pub struct Credentials {
    metadata: Client,
    metadata_probe: Mutex<Option<(Instant, Option<MetadataProject>)>>,
    tokens: Mutex<HashMap<String, (Instant, String)>>,
}

impl Credentials {
    pub fn new() -> Self {
        Self {
            metadata: Client::builder()
                .no_proxy()
                .redirect(Policy::none())
                .timeout(Duration::from_secs(3))
                .build()
                .expect("tidak bisa membuat klien metadata Google"),
            metadata_probe: Mutex::new(None),
            tokens: Mutex::new(HashMap::new()),
        }
    }

    async fn metadata_value(&self, path: &str) -> Option<String> {
        let response = self
            .metadata
            .get(format!("{METADATA}/project/{path}"))
            .header("Metadata-Flavor", "Google")
            .timeout(Duration::from_millis(1200))
            .send()
            .await
            .ok()?;
        if !response.status().is_success() || !google_metadata(&response) {
            return None;
        }
        Some(response.text().await.ok()?.trim().to_owned())
    }

    pub async fn project(&self) -> Option<MetadataProject> {
        let mut probe = self.metadata_probe.lock().await;
        if let Some((time, cached)) = &*probe {
            if cached.is_some() || time.elapsed() < Duration::from_secs(30) {
                return cached.clone();
            }
        }
        let result = match self.metadata_value("project-id").await {
            Some(id) if cloud_projects::valid_project(&id) => {
                let number = self
                    .metadata_value("numeric-project-id")
                    .await
                    .filter(|n| cloud_projects::valid_number(n));
                Some(MetadataProject { id, number })
            }
            _ => None,
        };
        *probe = Some((Instant::now(), result.clone()));
        result
    }

    async fn token(&self, audience: Option<&str>) -> Result<String, String> {
        if self.project().await.is_none() {
            return Err(CONNECT.into());
        }
        let key = audience.unwrap_or("access");
        let mut cache = self.tokens.lock().await;
        cache.retain(|_, (expires, _)| *expires > Instant::now());
        if let Some((_, value)) = cache.get(key) {
            return Ok(value.clone());
        }
        let (value, keep_seconds) = self.metadata_token(audience).await?;
        if cache.len() < 64 && keep_seconds > 0 {
            cache.insert(
                key.into(),
                (
                    Instant::now() + Duration::from_secs(keep_seconds),
                    value.clone(),
                ),
            );
        }
        Ok(value)
    }

    async fn metadata_token(&self, audience: Option<&str>) -> Result<(String, u64), String> {
        let accounts = format!("{METADATA}/instance/service-accounts/default");
        let request = match audience {
            Some(audience) => {
                let mut url = reqwest::Url::parse(&format!("{accounts}/identity"))
                    .expect("URL metadata harus valid");
                url.query_pairs_mut().append_pair("audience", audience);
                self.metadata.get(url)
            }
            None => self.metadata.get(format!("{accounts}/token")),
        };
        let response = request
            .header("Metadata-Flavor", "Google")
            .send()
            .await
            .map_err(|_| "Metadata Google tidak dapat diakses. Coba lagi.".to_string())?;
        if !response.status().is_success() || !google_metadata(&response) {
            return Err(format!(
                "Service account dashboard gagal memberi token (HTTP {}). Periksa identitas runtime di Google Cloud.",
                response.status().as_u16()
            ));
        }
        if audience.is_some() {
            let raw = response
                .text()
                .await
                .map_err(|_| "Gagal membaca token identitas dari metadata.")?;
            return Ok((validate_token(&raw)?, 45));
        }
        let info: Value = response
            .json()
            .await
            .map_err(|_| "Respons token metadata tidak valid.")?;
        let token = validate_token(info["access_token"].as_str().unwrap_or(""))?;
        let ttl = info["expires_in"].as_u64().unwrap_or(0).saturating_sub(60);
        Ok((token, ttl.min(300)))
    }
}

fn google_metadata(response: &Response) -> bool {
    response
        .headers()
        .get("Metadata-Flavor")
        .and_then(|v| v.to_str().ok())
        == Some("Google")
}

// Only Google-issued Cloud Run service origins can be used as token audiences.
fn is_service_origin(audience: &str) -> bool {
    let Some(service) = audience
        .strip_prefix("https://")
        .and_then(|s| s.strip_suffix(".run.app"))
    else {
        return false;
    };
    service.len() <= 245
        && service.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

fn validate_token(raw: &str) -> Result<String, String> {
    let value = raw.trim();
    if value.is_empty() || value.len() > 32768 || !value.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("Google tidak mengembalikan token yang valid.".into());
    }
    Ok(value.to_owned())
}

/// The boolean indicates that the access token belongs to the connected Google user.
/// Deriving both from the same call avoids confusing workspace and host identities.
pub async fn control_credentials(st: &Shared) -> Result<(String, bool), String> {
    match cloud_oauth::access_token(st).await? {
        Some(token) => Ok((token, true)),
        None => Ok((st.cloud_auth.token(None).await?, false)),
    }
}

pub async fn access_token(st: &Shared) -> Result<String, String> {
    Ok(control_credentials(st).await?.0)
}

pub async fn identity_token(st: &Shared, audience: &str) -> Result<String, String> {
    if !is_service_origin(audience) {
        return Err("Origin Cloud Run untuk token identitas tidak valid.".into());
    }
    let Some(access) = cloud_oauth::access_token(st).await? else {
        return st.cloud_auth.token(Some(audience)).await;
    };
    let row = st
        .db
        .query_one(
            "SELECT project FROM cloud_models WHERE uri=? AND status='ready' AND uid!=''",
            [audience],
        )
        .map_err(|_| "Gagal membaca identitas deployment.")?
        .ok_or("Deployment Cloud Run belum siap.")?;
    let project = row["project"]
        .as_str()
        .filter(|p| cloud_projects::valid_project(p))
        .ok_or("Project deployment tidak valid.")?;
    let email = match cloud_projects::configured_invoker()? {
        Some(email) => email,
        None => {
            let number = cloud_projects::project_number(st, project, &access, false)
                .await
                .map_err(|e| e.1)?;
            cloud_projects::default_invoker(&number)
        }
    };
    let url = format!(
        "https://iamcredentials.googleapis.com/v1/projects/-/serviceAccounts/{email}:generateIdToken"
    );
    let request = st
        .http
        .post(url)
        .header("x-goog-user-project", project)
        .json(&json!({"audience": audience, "includeEmail":true}));
    let result = cloud_projects::google_json(request,&access).await.map_err(|err| format!("Gagal membuat token invokasi untuk {email}. Periksa IAM Credentials API dan izin Service Account OpenID Connect Identity Token Creator. {}", err.1))?;
    validate_token(result["token"].as_str().unwrap_or(""))
}

pub async fn setup_status(st: &Shared) -> Value {
    let oauth = cloud_oauth::status(st);
    let (source, available, message) = if oauth["connected"] == true {
        (
            "oauth",
            true,
            "Menggunakan akun Google yang terhubung ke ruang kerja.",
        )
    } else if oauth["reconnect_required"] == true {
        ("unavailable", false, "Hubungkan ulang atau putuskan akun Google yang tersimpan.")
    } else if st.cloud_auth.project().await.is_some() {
        (
            "metadata",
            true,
            "Menggunakan service account yang terpasang pada server Google Cloud.",
        )
    } else {
        ("unavailable", false, CONNECT)
    };
    json!({"source":source, "available":available, "message":message, "oauth":oauth})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restricts_identity_to_cloud_run_service_origins() {
        assert!(is_service_origin(
            "https://small-123.asia-southeast2.run.app"
        ));
        assert!(is_service_origin("https://small-ab12-as.a.run.app"));
        for invalid in [
            "http://svc.run.app",
            "https://run.app",
            "https://.run.app",
            "https://svc.run.app:443",
            "https://svc.run.app/v1",
            "https://a@svc.run.app",
            "https://svc.run.app?x",
            "https://svc.run.app.evil.test",
            "https://a&&b.run.app",
        ] {
            assert!(!is_service_origin(invalid), "{invalid}");
        }
    }
}
