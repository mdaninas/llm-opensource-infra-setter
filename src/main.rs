//! LLM Test Dashboard — server Rust (axum) untuk menguji model LLM
//! (Hugging Face, vLLM, Ollama, OpenAI-compatible) dengan kontrol daya VM GCP.

mod api;
mod auth;
mod cloud_auth;
mod cloud_oauth;
mod cloud_projects;
mod cloud_run;
mod compute;
mod config;
mod db;
mod evals;
mod gcp;
mod hf_hub;
mod instances;
mod providers;
mod system;
mod vm_check;
mod vm_plan;

use axum::{
    Json,
    http::{StatusCode, Uri, header},
    middleware,
    response::{IntoResponse, Response},
};
use rust_embed::RustEmbed;
use serde_json::json;
use std::{
    collections::{HashMap, VecDeque},
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

pub struct AppState {
    pub cfg: config::Config,
    pub db: db::Db,
    pub http: reqwest::Client,
    pub gcp: gcp::Gcp,
    pub cloud_auth: cloud_auth::Credentials,
    pub tunnels: compute::Tunnels,
    pub oauth: cloud_oauth::OAuthState,
    pub batches: Mutex<HashMap<String, tokio::task::AbortHandle>>,
    pub login_fails: Mutex<HashMap<String, VecDeque<Instant>>>,
    pub sys: Mutex<sysinfo::System>,
}

pub type Shared = Arc<AppState>;

/// Error API → JSON {"error": "..."}
#[derive(Debug)]
pub struct AppError(pub StatusCode, pub String);

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

impl From<rusqlite::Error> for AppError {
    fn from(e: rusqlite::Error) -> Self {
        tracing::error!("db error: {e}");
        AppError(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Database error: {e}"),
        )
    }
}

pub fn bad(msg: impl Into<String>) -> AppError {
    AppError(StatusCode::BAD_REQUEST, msg.into())
}

pub fn not_found(msg: impl Into<String>) -> AppError {
    AppError(StatusCode::NOT_FOUND, msg.into())
}

pub type ApiResult<T> = Result<T, AppError>;

#[derive(RustEmbed)]
#[folder = "static/"]
struct Assets;

async fn static_handler(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    if path.starts_with("api/") {
        return AppError(StatusCode::NOT_FOUND, "Endpoint tidak ditemukan".into()).into_response();
    }
    let (file, name) = match Assets::get(path) {
        Some(f) if !path.is_empty() => (f, path.to_string()),
        _ => match Assets::get("index.html") {
            Some(f) => (f, "index.html".to_string()),
            None => return (StatusCode::NOT_FOUND, "index.html tidak ada").into_response(),
        },
    };
    let mime = mime_guess::from_path(&name).first_or_octet_stream();
    let cache = if name.starts_with("vendor/") || name.starts_with("fonts/") {
        "public, max-age=3600"
    } else {
        "no-cache"
    };
    (
        [
            (header::CONTENT_TYPE, mime.as_ref().to_string()),
            (header::CACHE_CONTROL, cache.to_string()),
        ],
        file.data.into_owned(),
    )
        .into_response()
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "llm_dashboard=info".into()),
        )
        .init();

    let cfg = config::Config::from_env();
    let db = db::Db::open(&cfg.data_dir.join("dashboard.db")).expect("gagal membuka database");

    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(cfg.request_timeout_s))
        .connect_timeout(Duration::from_secs(cfg.connect_timeout_s))
        .user_agent(concat!("llm-dashboard/", env!("CARGO_PKG_VERSION")))
        .build()
        .expect("gagal membuat HTTP client");

    let mut sys = sysinfo::System::new().expect("sysinfo");
    sys.refresh_cpu_usage();

    let state: Shared = Arc::new(AppState {
        gcp: gcp::Gcp::new(cfg.gcp_fake),
        cloud_auth: cloud_auth::Credentials::new(),
        tunnels: Default::default(),
        oauth: cloud_oauth::OAuthState::new(),
        cfg,
        db,
        http,
        batches: Mutex::new(HashMap::new()),
        login_fails: Mutex::new(HashMap::new()),
        sys: Mutex::new(sys),
    });

    providers::seed_builtin(&state).expect("gagal seed provider");
    cloud_run::init(&state).expect("gagal menyiapkan deployment Cloud Run");
    compute::init(&state).expect("gagal menyiapkan deployment Compute Engine");
    evals::seed_default_suite(&state).expect("gagal seed test suite");
    evals::mark_orphans(&state);

    if !state.cfg.auth_enabled() {
        tracing::warn!("APP_PASSWORD kosong → dashboard TANPA login. Jangan expose ke internet!");
    }

    tokio::spawn(gcp::autostop_loop(state.clone()));

    let app = api::router()
        .fallback(static_handler)
        .layer(middleware::from_fn_with_state(
            state.clone(),
            auth::require_auth,
        ))
        .with_state(state.clone());

    let addr: SocketAddr = state.cfg.bind.parse().expect("BIND tidak valid");
    tracing::info!("{} berjalan di http://{addr}", state.cfg.app_name);
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .expect("gagal bind port");
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await
    .unwrap();
}
