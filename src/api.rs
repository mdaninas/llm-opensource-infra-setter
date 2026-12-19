//! HTTP API for the embedded dashboard. Authentication is applied in main.

mod evaluations;
mod history;
mod metrics;

use crate::{ApiResult, AppError, Shared, auth, bad, db, gcp, not_found, providers, system};
use axum::{
    Json, Router,
    extract::{ConnectInfo, DefaultBodyLimit, Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{
        IntoResponse, Response, Sse,
        sse::{Event, KeepAlive},
    },
    routing::{get, patch, post, put},
};
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    convert::Infallible,
    net::{IpAddr, SocketAddr},
};
use tokio_stream::wrappers::ReceiverStream;

type Reply = ApiResult<Json<Value>>;

pub fn router() -> Router<Shared> {
    Router::new()
        .route(
            "/api/health",
            get(|| async { Json(json!({"ok":true,"status":"ok"})) }),
        )
        .route("/api/auth/status", get(auth_status))
        .route("/api/auth/login", post(login))
        .route("/api/auth/logout", post(logout))
        .route("/api/providers", get(list_providers).post(create_provider))
        .route(
            "/api/providers/{id}",
            put(update_provider).delete(delete_provider),
        )
        .route("/api/providers/{id}/models", get(models))
        .route("/api/providers/{id}/test", post(test_provider))
        .route("/api/chat/stream", post(chat))
        .route(
            "/api/conversations",
            get(history::list).post(history::create),
        )
        .route(
            "/api/conversations/{id}",
            get(history::detail)
                .put(history::update)
                .delete(history::delete),
        )
        .route("/api/arena/vote", post(metrics::vote))
        .route(
            "/api/suites",
            get(evaluations::suites).post(evaluations::create_suite),
        )
        .route(
            "/api/suites/{id}",
            get(evaluations::suite)
                .put(evaluations::update_suite)
                .delete(evaluations::delete_suite),
        )
        .route(
            "/api/batch",
            get(evaluations::batches).post(evaluations::start_batch),
        )
        .route(
            "/api/batch/{id}",
            get(evaluations::batch).delete(evaluations::delete_batch),
        )
        .route("/api/batch/{id}/cancel", post(evaluations::cancel_batch))
        .route("/api/batch/{id}/export.csv", get(evaluations::csv))
        .route("/api/batch/results/{rid}", patch(evaluations::review))
        .route("/api/stats", get(metrics::stats))
        .route("/api/runs", get(metrics::runs).delete(metrics::clear_runs))
        .route("/api/system", get(snapshot))
        .route("/api/cloud/models", get(crate::cloud_run::list).post(crate::cloud_run::create))
        .route("/api/cloud/vms", get(crate::compute::list).post(crate::compute::create))
        .route("/api/cloud/vm-plan", post(crate::vm_plan::plan))
        .route("/api/cloud/vm-gguf", post(crate::vm_plan::gguf::alternative))
        .route("/api/cloud/hf-hub", post(crate::hf_hub::connect).delete(crate::hf_hub::disconnect))
        .route("/api/cloud/vm-check", post(crate::vm_check::check))
        .route("/api/cloud/vm-check/enable", post(crate::compute::enable_checks))
        .route("/api/cloud/gpu-quota/status", post(crate::vm_check::gpu_quota::status))
        .route("/api/cloud/gpu-quota/enable", post(crate::compute::enable_quota_api))
        .route("/api/cloud/gpu-quota/request", post(crate::vm_check::gpu_quota::submit))
        .route("/api/cloud/gpu-quota/request-both", post(crate::vm_check::gpu_quota::submit_both))
        .route("/api/cloud/vms/{id}/{action}", post(crate::compute::action))
        .route("/api/cloud/vms/{id}/transcribe", post(crate::compute::transcribe))
        .route("/api/cloud/oauth/configure", post(crate::cloud_oauth::configure))
        .route("/api/cloud/oauth/start", post(crate::cloud_oauth::start))
        .route("/api/cloud/oauth/disconnect", post(crate::cloud_oauth::disconnect))
        .route("/oauth/google/callback", get(crate::cloud_oauth::callback))
        .route("/api/cloud/projects", get(crate::cloud_projects::list))
        .route("/api/cloud/instances", get(crate::instances::list))
        .route("/api/cloud/projects/{project}/setup", get(crate::cloud_projects::setup))
        .route("/api/cloud/projects/{project}/enable", post(crate::cloud_projects::enable))
        .route("/api/cloud/models/{id}", axum::routing::delete(crate::cloud_run::remove))
        .route("/api/vm", get(vm))
        .route("/api/vm/stop", post(stop_vm))
        .route("/api/vm/autostop", put(autostop))
        .route("/api/vm/keepalive", post(keepalive))
        // Conversation JSON may contain base64-encoded image attachments.
        .layer(DefaultBodyLimit::max(32 * 1024 * 1024))
}

fn deleted(count: usize, name: &str) -> Reply {
    if count == 0 {
        return Err(not_found(format!("{name} tidak ditemukan")));
    }
    Ok(Json(json!({"ok":true})))
}

async fn auth_status(State(st): State<Shared>, headers: HeaderMap) -> Json<Value> {
    Json(
        json!({"enabled":st.cfg.auth_enabled(),"authenticated":auth::is_authenticated(&st,&headers),
                "app_name":st.cfg.app_name}),
    )
}

#[derive(Deserialize)]
struct Login {
    password: String,
}

fn session_response(st: &Shared, token: &str, seconds: u64) -> Response {
    let secure = if st.cfg.cookie_secure { "; Secure" } else { "" };
    let cookie = format!(
        "{}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={seconds}{secure}",
        auth::COOKIE_NAME
    );
    ([(header::SET_COOKIE, cookie)], Json(json!({"ok":true}))).into_response()
}

async fn login(
    State(st): State<Shared>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<Login>,
) -> ApiResult<Response> {
    if !st.cfg.auth_enabled() {
        return Ok(Json(json!({"ok":true})).into_response());
    }
    let proxy_ip = if st.cfg.trust_proxy {
        headers
            .get("x-forwarded-for")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.rsplit(',').next())
            .and_then(|s| s.trim().parse::<IpAddr>().ok())
    } else {
        None
    };
    let ip = proxy_ip.unwrap_or(addr.ip()).to_string();
    auth::check_login(&st, ip, &body.password)?;
    Ok(session_response(
        &st,
        &auth::make_token(&st.cfg.secret_key, st.cfg.session_hours),
        st.cfg.session_hours.saturating_mul(3600),
    ))
}

async fn logout(State(st): State<Shared>) -> Response {
    session_response(&st, "", 0)
}

fn provider(st: &Shared, id: &str) -> ApiResult<providers::Provider> {
    providers::get(st, id)?.ok_or_else(|| not_found("Provider tidak ditemukan"))
}

async fn list_providers(State(st): State<Shared>) -> Reply {
    let rows: Vec<_> = providers::list(&st)?
        .iter()
        .map(providers::Provider::public)
        .collect();
    Ok(Json(json!(rows)))
}

#[derive(Deserialize, Default)]
struct ProviderInput {
    id: Option<String>,
    name: Option<String>,
    base_url: Option<String>,
    models: Option<Vec<String>>,
    enabled: Option<bool>,
    use_stream_usage: Option<bool>,
    api_key: Option<String>,
    api_key_env: Option<String>,
    extra_headers: Option<HashMap<String, String>>,
}

fn edit_provider(p: &mut providers::Provider, input: ProviderInput) -> ApiResult<()> {
    if let Some(name) = input.name {
        p.name = name.trim().to_owned();
    }
    if p.name.is_empty() {
        return Err(bad("Nama provider wajib diisi"));
    }
    if let Some(raw) = input.base_url {
        let base = raw.trim().trim_end_matches('/');
        let url = reqwest::Url::parse(base).map_err(|_| bad("Base URL tidak valid"))?;
        let host = url
            .host_str()
            .unwrap_or("")
            .trim_end_matches('.')
            .to_lowercase();
        if !matches!(url.scheme(), "http" | "https")
            || host.is_empty()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || matches!(
                host.as_str(),
                "metadata" | "metadata.google.internal" | "169.254.169.254" | "[fd20:ce::254]"
            )
        {
            return Err(bad("Gunakan URL HTTP(S) untuk server model"));
        }
        if p.builtin && base != p.base_url.trim_end_matches('/') {
            return Err(bad(
                "Base URL provider bawaan dikonfigurasi melalui environment",
            ));
        }
        if base != p.base_url.trim_end_matches('/') {
            p.api_key.clear();
            p.extra_headers.clear();
        }
        p.base_url = base.to_owned();
    }
    if p.base_url.is_empty() {
        return Err(bad("Base URL wajib diisi"));
    }
    if input
        .api_key_env
        .as_ref()
        .is_some_and(|k| k != &p.api_key_env)
    {
        return Err(bad("Variabel environment provider dikonfigurasi di server"));
    }
    if let Some(key) = input.api_key {
        p.api_key = key;
    }
    if let Some(headers) = input.extra_headers {
        for (key, value) in &headers {
            let name = header::HeaderName::from_bytes(key.as_bytes())
                .map_err(|_| bad("Nama header tidak valid"))?;
            if matches!(
                name.as_str(),
                "host"
                    | "content-length"
                    | "transfer-encoding"
                    | "metadata-flavor"
                    | "x-google-metadata-request"
            ) {
                return Err(bad("Header ini tidak tersedia untuk provider"));
            }
            header::HeaderValue::from_str(value).map_err(|_| bad("Nilai header tidak valid"))?;
        }
        p.extra_headers = headers;
    }
    if let Some(models) = input.models {
        if models.iter().any(|s| s.contains(',')) {
            return Err(bad("ID model tidak boleh mengandung koma"));
        }
        p.models = models
            .into_iter()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();
    }
    if let Some(v) = input.enabled {
        p.enabled = v;
    }
    if let Some(v) = input.use_stream_usage {
        p.use_stream_usage = v;
    }
    Ok(())
}

async fn create_provider(State(st): State<Shared>, Json(mut input): Json<ProviderInput>) -> Reply {
    let id = input.id.take().unwrap_or_else(db::new_id);
    if id.is_empty()
        || id.len() > 100
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
    {
        return Err(bad("ID provider tidak valid"));
    }
    if id.starts_with("gcp-run-") || id.starts_with("gcp-vm-") || matches!(id.as_str(), "huggingface" | "vllm" | "ollama" | "openai") {
        return Err(bad("ID ini khusus provider bawaan"));
    }
    let mut p = providers::Provider {
        id,
        name: String::new(),
        base_url: String::new(),
        api_key: String::new(),
        api_key_env: String::new(),
        models: vec![],
        enabled: true,
        use_stream_usage: true,
        extra_headers: HashMap::new(),
        builtin: false,
    };
    edit_provider(&mut p, input)?;
    if let Err(e) = providers::save(&st, &p, true) {
        if e.sqlite_error_code() == Some(rusqlite::ErrorCode::ConstraintViolation) {
            return Err(AppError(
                StatusCode::CONFLICT,
                "ID provider sudah digunakan".into(),
            ));
        }
        return Err(e.into());
    }
    Ok(Json(p.public()))
}

async fn update_provider(
    State(st): State<Shared>,
    Path(id): Path<String>,
    Json(input): Json<ProviderInput>,
) -> Reply {
    let mut p = provider(&st, &id)?;
    if p.is_managed() {
        return Err(bad("Kelola layanan ini melalui halaman Server & VM."));
    }
    edit_provider(&mut p, input)?;
    providers::save(&st, &p, false)?;
    Ok(Json(provider(&st, &id)?.public()))
}

async fn delete_provider(State(st): State<Shared>, Path(id): Path<String>) -> Reply {
    let p = provider(&st, &id)?;
    if p.is_managed() {
        return Err(bad("Hapus deployment melalui halaman Server & VM."));
    }
    if p.builtin {
        return Err(bad("Provider bawaan hanya dapat dinonaktifkan"));
    }
    deleted(
        st.db
            .exec("DELETE FROM providers WHERE id=?1 AND builtin=0", [&id])?,
        "Provider",
    )
}

async fn models(State(st): State<Shared>, Path(id): Path<String>) -> Reply {
    let p = provider(&st, &id)?;
    if p.is_managed() {
        // The managed service serves a single preset. Opening a picker should not wake it.
        return Ok(Json(json!({"models":p.models,"remote_count":0,"error":null})));
    }
    Ok(Json(providers::fetch_models(&st, &p).await))
}

async fn test_provider(State(st): State<Shared>, Path(id): Path<String>) -> Reply {
    let mut info = providers::fetch_models(&st, &provider(&st, &id)?).await;
    info["ok"] = json!(info["error"].is_null());
    Ok(Json(info))
}

fn empty_object() -> Value {
    json!({})
}

#[derive(Deserialize)]
struct Chat {
    provider_id: String,
    model: String,
    messages: Vec<Value>,
    #[serde(default = "empty_object")]
    params: Value,
    mode: Option<String>,
    ref_id: Option<String>,
}

fn check_params(params: &Value) -> ApiResult<()> {
    if !params.is_object() {
        return Err(bad("Parameter model harus berupa objek JSON"));
    }
    let extra = match params.get("extra_body") {
        None | Some(Value::Null) => return Ok(()),
        Some(Value::String(s)) if s.trim().is_empty() => return Ok(()),
        Some(Value::String(s)) => {
            serde_json::from_str(s).map_err(|_| bad("JSON tambahan tidak valid"))?
        }
        Some(value) => value.clone(),
    };
    let obj = extra
        .as_object()
        .ok_or_else(|| bad("JSON tambahan harus berupa objek"))?;
    if ["messages", "model", "stream", "stream_options"]
        .iter()
        .any(|k| obj.contains_key(*k))
    {
        return Err(bad(
            "JSON tambahan tidak bisa mengganti model, messages, stream atau stream_options",
        ));
    }
    Ok(())
}

async fn chat(
    State(st): State<Shared>,
    Query(scope): Query<history::Scope>,
    Json(body): Json<Chat>,
) -> ApiResult<Response> {
    let target = scope.target(&st, true).await?;
    history::check_binding(target.as_ref(), Some(&body.provider_id), Some(&body.model))?;
    if let Some(id) = &body.ref_id {
        let row = st.db.query_one("SELECT provider_id FROM conversations WHERE id=?", [id])?;
        if let Some(row) = row {
            let provider = row["provider_id"].as_str().unwrap_or_default();
            history::check_binding(target.as_ref(), Some(provider), None)?;
        } else if target.is_some() {
            return Err(not_found("Percakapan VM tidak ditemukan."));
        }
    }
    let p = provider(&st, &body.provider_id)?;
    p.check_model(&body.model)?;
    if body.model.trim().is_empty() || body.messages.is_empty() {
        return Err(bad("Model dan pesan wajib diisi"));
    }
    if body
        .messages
        .iter()
        .any(|m| !m["role"].is_string() || !(m["content"].is_string() || m["content"].is_array()))
    {
        return Err(bad("Pesan memerlukan role dan content"));
    }
    check_params(&body.params)?;
    let mode = body.mode.as_deref().unwrap_or("chat");
    if !matches!(mode, "chat" | "arena") {
        return Err(bad("Mode chat tidak valid"));
    }
    let (tx, rx) = tokio::sync::mpsc::channel(32);
    tokio::spawn(async move {
        let ctx = providers::ChatCtx {
            mode: body.mode.as_deref().unwrap_or("chat"),
            ref_id: body.ref_id.as_deref(),
            tx: Some(&tx),
        };
        providers::stream_chat(
            &st,
            &p,
            &body.model,
            &Value::Array(body.messages),
            &body.params,
            ctx,
        )
        .await;
    });
    let events =
        ReceiverStream::new(rx).map(|v| Ok::<_, Infallible>(Event::default().data(v.to_string())));
    Ok(Sse::new(events)
        .keep_alive(KeepAlive::default())
        .into_response())
}

async fn snapshot(State(st): State<Shared>) -> Json<Value> {
    Json(system::snapshot(&st).await)
}

async fn vm(State(st): State<Shared>) -> Json<Value> {
    let mut data = if crate::instances::in_cloud_shell() {
        json!({"on_gce":false, "cloud_shell":true})
    } else {
        st.gcp.status().await
    };
    data["autostop"] = gcp::autostop_state(&st);
    data["power_enabled"] = json!(st.cfg.gcp_enable_power);
    data["starter_url"] = json!(st.cfg.starter_url);
    Json(data)
}

#[derive(Deserialize)]
struct Confirm {
    confirm: String,
}

async fn stop_vm(State(st): State<Shared>, Json(body): Json<Confirm>) -> Reply {
    if !st.cfg.gcp_enable_power {
        return Err(AppError(
            StatusCode::FORBIDDEN,
            "Kontrol daya dinonaktifkan".into(),
        ));
    }
    if body.confirm != "STOP" {
        return Err(bad("Ketik STOP untuk mengonfirmasi"));
    }
    let result = st.gcp.stop_vm(&st, "manual").await;
    if result["ok"] != true {
        return Err(AppError(
            StatusCode::BAD_GATEWAY,
            result["error"]
                .as_str()
                .unwrap_or("Gagal mematikan VM")
                .into(),
        ));
    }
    Ok(Json(result))
}

#[derive(Deserialize)]
struct Idle {
    enabled: bool,
    idle_minutes: u64,
}

async fn autostop(State(st): State<Shared>, Json(body): Json<Idle>) -> Reply {
    if body.enabled && !st.cfg.gcp_enable_power {
        return Err(AppError(
            StatusCode::FORBIDDEN,
            "Kontrol daya dinonaktifkan".into(),
        ));
    }
    if !(1..=10080).contains(&body.idle_minutes) {
        return Err(bad("Durasi idle harus 1 sampai 10080 menit"));
    }
    st.gcp.touch();
    st.db.set_setting(
        "autostop",
        &json!({"enabled":body.enabled,"idle_minutes":body.idle_minutes}),
    )?;
    Ok(Json(gcp::autostop_state(&st)))
}

async fn keepalive(State(st): State<Shared>) -> Json<Value> {
    st.gcp.touch();
    Json(gcp::autostop_state(&st))
}
