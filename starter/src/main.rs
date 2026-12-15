use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State},
    http::{StatusCode, header},
    response::Html,
    routing::{get, post},
};
use reqwest::{Client, Url};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    env,
    error::Error,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use subtle::ConstantTimeEq;

const METADATA_TOKEN: &str =
    "http://metadata.google.internal/computeMetadata/v1/instance/service-accounts/default/token";

struct App {
    password_hash: [u8; 32],
    dashboard: Url,
    instance: String,
    zone: String,
    instance_url: String,
    simulated_power: Option<AtomicBool>,
    client: Client,
    metadata: Client,
}

#[derive(Deserialize)]
struct Input {
    password: String,
    #[serde(default)]
    confirm: String,
}

type ApiError = (StatusCode, Json<Value>);
type ApiResult = Result<Json<Value>, ApiError>;

fn error(status: StatusCode, message: &str) -> ApiError {
    (status, Json(json!({ "error": message })))
}

fn authorize(app: &App, input: &Input) -> Result<(), ApiError> {
    let hash: [u8; 32] = Sha256::digest(input.password.as_bytes()).into();
    if !bool::from(hash.ct_eq(&app.password_hash)) {
        return Err(error(StatusCode::UNAUTHORIZED, "Kata sandi salah."));
    }
    Ok(())
}

impl App {
    async fn compute(&self, action: Option<&str>) -> Result<Value, ApiError> {
        let token = self
            .metadata
            .get(METADATA_TOKEN)
            .header("Metadata-Flavor", "Google")
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|_| {
                error(
                    StatusCode::BAD_GATEWAY,
                    "Token service account tidak tersedia.",
                )
            })?
            .json::<Value>()
            .await
            .map_err(|_| error(StatusCode::BAD_GATEWAY, "Respons token tidak valid."))?;
        let token = token["access_token"].as_str().ok_or_else(|| {
            error(
                StatusCode::BAD_GATEWAY,
                "Respons metadata tidak berisi access_token.",
            )
        })?;
        let request = match action {
            Some(action) => self
                .client
                .post(format!("{}/{action}", self.instance_url))
                .body(""),
            None => self.client.get(&self.instance_url),
        };
        let res = request.bearer_auth(token).send().await.map_err(|_| {
            error(
                StatusCode::BAD_GATEWAY,
                "Compute Engine tidak dapat dijangkau.",
            )
        })?;
        match res.status() {
            s if s.is_success() => res.json().await.map_err(|_| {
                error(
                    StatusCode::BAD_GATEWAY,
                    "Respons Compute Engine tidak valid.",
                )
            }),
            StatusCode::FORBIDDEN => Err(error(
                StatusCode::BAD_GATEWAY,
                "Periksa izin service account pada VM.",
            )),
            StatusCode::NOT_FOUND => Err(error(
                StatusCode::BAD_GATEWAY,
                "VM tidak ditemukan. Periksa project, zona, dan nama.",
            )),
            StatusCode::CONFLICT | StatusCode::BAD_REQUEST => Err(error(
                StatusCode::CONFLICT,
                "Compute Engine menolak permintaan. Periksa status VM dan kuota di Google Cloud.",
            )),
            _ => Err(error(
                StatusCode::BAD_GATEWAY,
                "Compute Engine gagal memproses permintaan.",
            )),
        }
    }

    async fn dashboard_ready(&self) -> bool {
        let url = self.dashboard.join("api/health").expect("dashboard URL");
        let res = self
            .client
            .get(url)
            .timeout(Duration::from_secs(4))
            .send()
            .await;
        match res {
            Ok(res) if res.status().is_success() => res
                .json::<Value>()
                .await
                .is_ok_and(|body| body["ok"].as_bool() == Some(true)),
            _ => false,
        }
    }
}

async fn status(State(app): State<Arc<App>>, Json(input): Json<Input>) -> ApiResult {
    authorize(&app, &input)?;
    let state = if let Some(power) = &app.simulated_power {
        if power.load(Ordering::Relaxed) {
            "RUNNING"
        } else {
            "TERMINATED"
        }
        .to_owned()
    } else {
        app.compute(None).await?["status"]
            .as_str()
            .unwrap_or("UNKNOWN")
            .to_owned()
    };
    let ready = state == "RUNNING" && app.dashboard_ready().await;
    Ok(Json(json!({
        "instance": app.instance, "zone": app.zone, "status": state,
        "fake": app.simulated_power.is_some(), "ready": ready,
        "dashboard_url": if ready { Some(app.dashboard.as_str()) } else { None },
    })))
}

async fn change_power(app: Arc<App>, input: Input, action: &str) -> ApiResult {
    authorize(&app, &input)?;
    if action == "stop" && input.confirm != "STOP" {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "Konfirmasi STOP diperlukan.",
        ));
    }
    if let Some(power) = &app.simulated_power {
        power.store(action == "start", Ordering::Relaxed);
    } else {
        app.compute(Some(action)).await?;
    }
    Ok(Json(json!({"ok": true})))
}

async fn start(State(app): State<Arc<App>>, Json(input): Json<Input>) -> ApiResult {
    change_power(app, input, "start").await
}

async fn stop(State(app): State<Arc<App>>, Json(input): Json<Input>) -> ApiResult {
    change_power(app, input, "stop").await
}

fn required(key: &str) -> Result<String, String> {
    env::var(key)
        .ok()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| format!("Isi {key} untuk menjalankan Starter."))
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let fake = env::var("GCP_FAKE").is_ok_and(|s| s == "1");
    let password_hash = Sha256::digest(required("STARTER_PASSWORD")?.as_bytes()).into();
    let dashboard = Url::parse(&required("DASHBOARD_URL")?)?;
    let local = matches!(
        dashboard.host_str(),
        Some("localhost" | "127.0.0.1" | "[::1]")
    );
    if !(dashboard.scheme() == "https" || (fake && local && dashboard.scheme() == "http"))
        || dashboard.host_str().is_none()
        || !dashboard.username().is_empty()
        || dashboard.password().is_some()
        || dashboard.query().is_some()
        || dashboard.fragment().is_some()
        || dashboard.path() != "/"
    {
        return Err("Gunakan origin HTTPS dashboard, atau HTTP localhost untuk simulasi.".into());
    }
    let setting = |key, fallback: &str| {
        if fake {
            Ok(fallback.to_owned())
        } else {
            required(key)
        }
    };
    let project = setting("GCP_PROJECT", "demo-project")?;
    let zone = setting("GCP_ZONE", "local")?;
    let instance = setting("GCP_INSTANCE", "demo-vm")?;
    let mut instance_url = Url::parse("https://compute.googleapis.com/compute/v1/")?;
    instance_url
        .path_segments_mut()
        .unwrap()
        .pop_if_empty()
        .extend(["projects", &project, "zones", &zone, "instances", &instance]);
    let app = Arc::new(App {
        password_hash,
        dashboard,
        instance,
        zone,
        instance_url: instance_url.to_string(),
        simulated_power: fake.then(|| AtomicBool::new(false)),
        client: Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(12))
            .build()?,
        metadata: Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(3))
            .build()?,
    });
    let router = Router::new()
        .route(
            "/",
            get(|| async {
                (
                    [(header::CACHE_CONTROL, "no-store")],
                    Html(include_str!("../index.html")),
                )
            }),
        )
        .route("/api/status", post(status))
        .route("/api/start", post(start))
        .route("/api/stop", post(stop))
        .layer(DefaultBodyLimit::max(8192))
        .with_state(app);
    let port: u16 = env::var("PORT").unwrap_or_else(|_| "8080".into()).parse()?;
    let addr = if fake { "127.0.0.1" } else { "0.0.0.0" };
    let listener = tokio::net::TcpListener::bind((addr, port)).await?;
    eprintln!("Starter berjalan pada {addr}:{port}");
    axum::serve(listener, router).await?;
    Ok(())
}
