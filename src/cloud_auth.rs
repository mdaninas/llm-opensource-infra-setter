//! Server-side credentials for the Cloud Run control plane and private inference.

use crate::{Shared, cloud_oauth, cloud_projects, instances};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::{Client, Response, redirect::Policy};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    process::Stdio,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::Mutex;

const METADATA: &str = "http://metadata.google.internal/computeMetadata/v1";
const CLOUD_PLATFORM: &str = "https://www.googleapis.com/auth/cloud-platform";
const CONNECT: &str = "Hubungkan akun Google pada halaman Server & VM atau pasang service account pada host dashboard.";
const SHELL_LOGIN: &str = "Akun Google Cloud Shell belum siap. Jalankan gcloud auth login atau pilih Authorize saat Cloud Shell meminta izin, lalu segarkan halaman.";

#[derive(Clone)]
pub struct MetadataProject {
    pub id: String,
    pub number: Option<String>,
}

/// A Google identity that the dashboard host provides without a browser sign-in.
#[derive(Clone)]
pub enum HostIdentity {
    /// A Compute Engine service account with the cloud-platform scope.
    Metadata,
    /// The account that gcloud is authorized for in Cloud Shell.
    Gcloud(String),
}

#[derive(Clone)]
struct Probe {
    project: Option<MetadataProject>,
    identity: bool,
}

pub struct Credentials {
    metadata: Client,
    metadata_probe: Mutex<Option<(Instant, Probe)>>,
    gcloud_probe: Mutex<Option<(Instant, Option<String>)>>,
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
            gcloud_probe: Mutex::new(None),
            tokens: Mutex::new(HashMap::new()),
        }
    }

    async fn metadata_value(&self, path: &str) -> Option<String> {
        let response = self
            .metadata
            .get(format!("{METADATA}/{path}"))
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

    async fn probe(&self) -> Probe {
        let mut probe = self.metadata_probe.lock().await;
        if let Some((time, cached)) = &*probe
            && (cached.identity || time.elapsed() < Duration::from_secs(30))
        {
            return cached.clone();
        }
        let project = match self.metadata_value("project/project-id").await {
            Some(id) if cloud_projects::valid_project(&id) => {
                let number = self
                    .metadata_value("project/numeric-project-id")
                    .await
                    .filter(|n| cloud_projects::valid_number(n));
                Some(MetadataProject { id, number })
            }
            _ => None,
        };
        // A VM created without a service account still answers project queries.
        let identity = project.is_some()
            && self
                .metadata_value("instance/service-accounts/default/scopes")
                .await
                .is_some_and(|scopes| scopes.split_whitespace().any(|s| s == CLOUD_PLATFORM));
        let result = Probe { project, identity };
        *probe = Some((Instant::now(), result.clone()));
        result
    }

    pub async fn project(&self) -> Option<MetadataProject> {
        self.probe().await.project
    }

    /// The project that the host identity belongs to, when it is known without an API call.
    pub async fn home_project(&self) -> Option<MetadataProject> {
        if instances::in_cloud_shell() {
            return instances::shell_project().map(|id| MetadataProject { id, number: None });
        }
        self.project().await
    }

    async fn gcloud_account(&self) -> Option<String> {
        let mut probe = self.gcloud_probe.lock().await;
        if let Some((time, cached)) = &*probe
            && time.elapsed() < Duration::from_secs(60)
        {
            return cached.clone();
        }
        let account = gcloud(&["config", "get-value", "account"])
            .await
            .ok()
            .filter(|a| valid_account(a));
        *probe = Some((Instant::now(), account.clone()));
        account
    }

    /// Cloud Shell always uses its gcloud account. Elsewhere only an attached
    /// service account that may call Google Cloud APIs counts.
    pub async fn host(&self) -> Option<HostIdentity> {
        if instances::in_cloud_shell() {
            return self.gcloud_account().await.map(HostIdentity::Gcloud);
        }
        self.probe()
            .await
            .identity
            .then_some(HostIdentity::Metadata)
    }

    pub(crate) async fn token(&self, audience: Option<&str>) -> Result<String, String> {
        let Some(host) = self.host().await else {
            return Err(if instances::in_cloud_shell() {
                SHELL_LOGIN
            } else {
                CONNECT
            }
            .into());
        };
        let identity = match &host {
            HostIdentity::Metadata => "metadata",
            HostIdentity::Gcloud(account) => account,
        };
        let key = format!("{identity} {}", audience.unwrap_or("access"));
        let mut cache = self.tokens.lock().await;
        cache.retain(|_, (expires, _)| *expires > Instant::now());
        if let Some((_, value)) = cache.get(&key) {
            return Ok(value.clone());
        }
        let (value, keep_seconds) = match &host {
            HostIdentity::Metadata => self.metadata_token(audience).await?,
            HostIdentity::Gcloud(account) => gcloud_token(account, audience).await?,
        };
        if cache.len() < 64 && keep_seconds > 0 {
            cache.insert(
                key,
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

/// Runs gcloud without prompts. Its output can contain a token, so it never reaches the log.
async fn gcloud(args: &[&str]) -> Result<String, ()> {
    let mut cmd = tokio::process::Command::new("gcloud");
    cmd.args(args)
        .arg("--quiet")
        .env("CLOUDSDK_CORE_DISABLE_PROMPTS", "1")
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    let output = tokio::time::timeout(Duration::from_secs(20), cmd.output())
        .await
        .map_err(|_| ())?
        .map_err(|_| ())?;
    if !output.status.success() {
        return Err(());
    }
    String::from_utf8(output.stdout)
        .map(|s| s.trim().to_owned())
        .map_err(|_| ())
}

fn valid_account(account: &str) -> bool {
    account.len() <= 254
        && account.split_once('@').is_some_and(|(name, domain)| {
            !name.is_empty() && !domain.is_empty() && !domain.contains('@')
        })
        && account.bytes().all(|b| b.is_ascii_graphic())
}

async fn gcloud_token(account: &str, audience: Option<&str>) -> Result<(String, u64), String> {
    let account_flag = format!("--account={account}");
    let Some(audience) = audience else {
        let token = gcloud(&["auth", "print-access-token", &account_flag])
            .await
            .map_err(|_| SHELL_LOGIN.to_string())?;
        // gcloud refreshes access tokens well before this window ends.
        return Ok((validate_token(&token)?, 120));
    };
    // User accounts cannot choose an audience; Cloud Run accepts their gcloud ID token.
    let audience_flag = format!("--audiences={audience}");
    let mut args = vec!["auth", "print-identity-token", account_flag.as_str()];
    if account.ends_with(".gserviceaccount.com") {
        args.push(&audience_flag);
    }
    let token = gcloud(&args).await.map_err(|_| {
        format!("Cloud Shell gagal memberi token identitas untuk {account}. Jalankan gcloud auth login, lalu coba lagi.")
    })?;
    let token = validate_token(&token)?;
    let keep = seconds_left(&token)
        .unwrap_or(0)
        .saturating_sub(60)
        .min(300);
    Ok((token, keep))
}

fn seconds_left(jwt: &str) -> Option<u64> {
    let payload = URL_SAFE_NO_PAD.decode(jwt.split('.').nth(1)?).ok()?;
    let expires = serde_json::from_slice::<Value>(&payload).ok()?["exp"].as_u64()?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    expires.checked_sub(now)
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

/// A connected Google account takes precedence. A saved grant that must be
/// reconnected does not block a host that has its own Google identity.
async fn workspace_token(st: &Shared) -> Result<Option<String>, String> {
    match cloud_oauth::access_token(st).await {
        Err(_)
            if cloud_oauth::status(st)["reconnect_required"] == true
                && st.cloud_auth.host().await.is_some() =>
        {
            Ok(None)
        }
        result => result,
    }
}

/// The boolean indicates that the access token belongs to the connected Google user.
/// Deriving both from the same call avoids confusing workspace and host identities.
pub async fn control_credentials(st: &Shared) -> Result<(String, bool), String> {
    match workspace_token(st).await? {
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
    let Some(access) = workspace_token(st).await? else {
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
    let shell = instances::in_cloud_shell();
    let host = if oauth["connected"] == true {
        None
    } else {
        st.cloud_auth.host().await
    };
    let (source, available, message, account) = if oauth["connected"] == true {
        (
            "oauth",
            true,
            "Menggunakan akun Google yang terhubung ke ruang kerja.".to_owned(),
            None,
        )
    } else if let Some(HostIdentity::Gcloud(account)) = host {
        (
            "gcloud",
            true,
            format!("Terhubung otomatis dengan akun Cloud Shell {account}."),
            Some(account),
        )
    } else if host.is_some() {
        (
            "metadata",
            true,
            "Menggunakan service account yang terpasang pada server Google Cloud.".to_owned(),
            None,
        )
    } else if oauth["reconnect_required"] == true {
        (
            "unavailable",
            false,
            "Hubungkan ulang atau putuskan akun Google yang tersimpan.".to_owned(),
            None,
        )
    } else {
        (
            "unavailable",
            false,
            if shell { SHELL_LOGIN } else { CONNECT }.to_owned(),
            None,
        )
    };
    let project = if available && source != "oauth" {
        st.cloud_auth.home_project().await.map(|p| p.id)
    } else {
        None
    };
    json!({"source":source, "available":available, "message":message, "account":account,
        "project":project, "cloud_shell":shell, "oauth":oauth})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_gcloud_identity_token_lifetime() {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let claims = URL_SAFE_NO_PAD.encode(format!(r#"{{"exp":{}}}"#, now + 600));
        let left = seconds_left(&format!("header.{claims}.signature")).unwrap();
        assert!((595..=600).contains(&left));
        let expired = URL_SAFE_NO_PAD.encode(format!(r#"{{"exp":{}}}"#, now - 5));
        assert_eq!(seconds_left(&format!("h.{expired}.s")), None);
        assert_eq!(seconds_left("opaque-access-token"), None);
    }

    #[test]
    fn accepts_only_plain_gcloud_accounts() {
        assert!(valid_account("dev@example.com"));
        assert!(valid_account("runner@demo-project.iam.gserviceaccount.com"));
        for invalid in [
            "",
            "(unset)",
            "dev",
            "@example.com",
            "dev@",
            "a@b@c",
            "dev @example.com",
        ] {
            assert!(!valid_account(invalid), "{invalid}");
        }
    }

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
