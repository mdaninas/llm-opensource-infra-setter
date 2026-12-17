//! A durable deployment queue for IAM-protected inference on Cloud Run.
use crate::{ApiResult, AppError, Shared, bad, cloud_auth, db, not_found};
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use futures_util::{StreamExt, stream};
use rusqlite::params;
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;

const RUN: &str = "https://run.googleapis.com/v2";
// Official ollama/ollama 0.40.19, Linux AMD64 platform digest.
pub const IMAGE: &str = "docker.io/ollama/ollama@sha256:937b59fe25ffdcc9da5bb392243d72f18b2b8e5ddfdd7a29f015ef8e79fb5ba3";
const PRESETS: &[(&str, &str)] = &[
    ("qwen2.5:0.5b", "Qwen2.5 0.5B"),
    ("smollm2:360m", "SmolLM2 360M"),
];
const REGIONS: &[&str] = &[
    "asia-southeast2",
    "asia-southeast1",
    "us-central1",
    "europe-west1",
];
const PUBLIC: &str = "SELECT id, project, region, service, model, status, message, CASE WHEN status='ready' THEN 'gcp-run-' || id END AS provider_id FROM cloud_models";
// A TCP probe on the ingress port succeeds only after the model is installed.
const BOOT: &str = r#"set -eu
export OLLAMA_HOST=127.0.0.1:11434
ollama serve &
pid=$!
trap 'kill "$pid" 2>/dev/null || true' EXIT HUP INT TERM
until ollama list >/dev/null 2>&1; do kill -0 "$pid"; sleep 1; done
ollama pull "$MODEL_ID"
ollama show "$MODEL_ID" >/dev/null
kill "$pid"
wait "$pid" || true
trap - EXIT HUP INT TERM
export OLLAMA_HOST="0.0.0.0:${PORT:-8080}"
exec ollama serve"#;

pub fn init(st: &Shared) -> rusqlite::Result<()> {
    init_schema(&st.db)?;
    tokio::spawn(worker(st.clone()));
    Ok(())
}

fn init_schema(db: &db::Db) -> rusqlite::Result<()> {
    db.exec("CREATE TABLE IF NOT EXISTS cloud_models (
        id TEXT PRIMARY KEY, project TEXT NOT NULL, region TEXT NOT NULL, service TEXT NOT NULL,
        model TEXT NOT NULL, status TEXT NOT NULL, message TEXT NOT NULL DEFAULT '',
        operation TEXT NOT NULL DEFAULT '', op_kind TEXT NOT NULL DEFAULT '', uid TEXT NOT NULL DEFAULT '',
        uri TEXT NOT NULL DEFAULT '', next_check REAL NOT NULL DEFAULT 0, created_at REAL NOT NULL,
        UNIQUE(project, region, service))", [])?;
    db.exec(
        "INSERT OR IGNORE INTO settings(key,value) VALUES('cloud_owner',?1)",
        [json!(db::new_id()).to_string()],
    )?;
    db.exec(
        "CREATE TRIGGER IF NOT EXISTS cloud_model_reserve BEFORE INSERT ON cloud_models
        WHEN EXISTS(SELECT 1 FROM providers WHERE id='gcp-run-'||NEW.id)
        BEGIN SELECT RAISE(ABORT,'Provider ID sudah digunakan'); END",
        [],
    )?;
    // Publish the provider in the same SQLite transaction as its ready state.
    db.exec("CREATE TRIGGER IF NOT EXISTS cloud_model_ready AFTER UPDATE OF status,uri ON cloud_models
        WHEN NEW.status='ready' AND NEW.uri!=''
        BEGIN INSERT INTO providers(id,name,base_url,models,enabled,builtin,created_at)
        VALUES ('gcp-run-'||NEW.id,'GCP · '||NEW.service,NEW.uri||'/v1',NEW.model,1,1,NEW.created_at)
        ON CONFLICT(id) DO UPDATE SET name=excluded.name,base_url=excluded.base_url,models=excluded.models,enabled=1
        WHERE providers.builtin=1; END", [])?;
    db.exec("CREATE TRIGGER IF NOT EXISTS cloud_model_pending AFTER UPDATE OF status ON cloud_models
        WHEN NEW.status!='ready' BEGIN UPDATE providers SET enabled=0 WHERE id='gcp-run-'||NEW.id AND builtin=1; END", [])?;
    db.exec(
        "CREATE TRIGGER IF NOT EXISTS cloud_model_removed AFTER DELETE ON cloud_models
        BEGIN DELETE FROM providers WHERE id='gcp-run-'||OLD.id AND builtin=1; END",
        [],
    )?;
    Ok(())
}

// Only a URI returned by Google for a ready, owned deployment may receive an ID token.
pub fn managed_provider(st: &Shared, id: &str) -> ApiResult<Option<String>> {
    let Some(key) = id.strip_prefix("gcp-run-") else {
        return Ok(None);
    };
    let row = st.db.query_one("SELECT m.uri FROM cloud_models m JOIN providers p ON p.id='gcp-run-'||m.id
        WHERE m.id=? AND m.status='ready' AND m.uid!='' AND p.enabled=1 AND p.builtin=1 AND p.base_url=m.uri||'/v1'", [key])?;
    Ok(row.and_then(|r| {
        r["uri"]
            .as_str()
            .filter(|s| valid_origin(s))
            .map(str::to_owned)
    }))
}

fn valid_origin(uri: &str) -> bool {
    reqwest::Url::parse(uri).is_ok_and(|u| {
        u.scheme() == "https"
            && u.username().is_empty()
            && u.password().is_none()
            && u.port().is_none()
            && u.query().is_none()
            && u.fragment().is_none()
            && u.path() == "/"
            && u.host_str().is_some_and(|h| h.ends_with(".run.app"))
    })
}

#[derive(Deserialize)]
pub struct CreateInput {
    project: String,
    region: String,
    service: String,
    model: String,
    confirm: bool,
}
#[derive(Deserialize)]
pub struct DeleteInput {
    confirm: bool,
}

fn valid_name(s: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&s.len())
        && s.as_bytes()[0].is_ascii_lowercase()
        && !s.ends_with('-')
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}
fn valid(input: &CreateInput) -> ApiResult<()> {
    if !input.confirm {
        return Err(bad("Konfirmasikan biaya deployment terlebih dahulu."));
    }
    if !valid_name(&input.project, 6, 30) {
        return Err(bad("Project ID Google Cloud tidak valid."));
    }
    if !valid_name(&input.service, 1, 49) {
        return Err(bad("Nama layanan Cloud Run tidak valid."));
    }
    if !REGIONS.contains(&input.region.as_str()) {
        return Err(bad("Region tidak tersedia."));
    }
    if !PRESETS.iter().any(|(id, _)| *id == input.model) {
        return Err(bad("Pilih model dari katalog GCP."));
    }
    Ok(())
}
type Reply = ApiResult<Json<Value>>;

pub async fn list(State(st): State<Shared>) -> Reply {
    let rows = st
        .db
        .query(&format!("{PUBLIC} ORDER BY created_at DESC"), [])?;
    Ok(Json(
        json!({"deployments":rows, "auth":cloud_auth::setup_status(&st).await, "regions":REGIONS,
        "presets":PRESETS.iter().map(|(id,label)| json!({"id":id,"label":label})).collect::<Vec<_>>()}),
    ))
}

pub async fn create(State(st): State<Shared>, Json(input): Json<CreateInput>) -> Reply {
    valid(&input)?;
    cloud_auth::access_token(&st)
        .await
        .map_err(|e| AppError(StatusCode::SERVICE_UNAVAILABLE, e))?;
    enqueue(&st.db, &input).map(Json)
}
fn enqueue(db: &db::Db, input: &CreateInput) -> ApiResult<Value> {
    let name = params![input.project, input.region, input.service];
    db.exec(
        "INSERT INTO cloud_models(id,project,region,service,model,status,message,created_at)
        VALUES (?1,?2,?3,?4,?5,'creating','Menunggu provisioning Cloud Run.',?6)
        ON CONFLICT(project,region,service) DO UPDATE SET status='creating',next_check=0,
            message='Memeriksa kembali deployment di Cloud Run.'
        WHERE cloud_models.status='failed' AND cloud_models.model=excluded.model",
        params![
            db::new_id(),
            input.project,
            input.region,
            input.service,
            input.model,
            db::now()
        ],
    )?;
    let row = db
        .query_one(
            &format!("{PUBLIC} WHERE project=? AND region=? AND service=?"),
            name,
        )?
        .ok_or_else(|| not_found("Deployment sudah dihapus."))?;
    if row["model"] != input.model || row["status"] == "deleting" {
        return Err(AppError(
            StatusCode::CONFLICT,
            "Nama layanan sudah tercatat. Periksa deployment yang ada atau pilih nama lain.".into(),
        ));
    }
    Ok(row)
}

pub async fn remove(
    State(st): State<Shared>,
    Path(id): Path<String>,
    Json(input): Json<DeleteInput>,
) -> Reply {
    if !input.confirm {
        return Err(bad("Konfirmasikan penghapusan deployment."));
    }
    cloud_auth::access_token(&st)
        .await
        .map_err(|e| AppError(StatusCode::SERVICE_UNAVAILABLE, e))?;
    queue_remove(&st.db, &id).map(Json)
}
fn queue_remove(db: &db::Db, id: &str) -> ApiResult<Value> {
    let row = db.query_one("UPDATE cloud_models SET status='deleting', next_check=0,
        message='Menunggu penghapusan dari Cloud Run.' WHERE id=? RETURNING id,project,region,service,model,status,message,NULL AS provider_id",[&id])?;
    row.ok_or_else(|| not_found("Deployment tidak ditemukan."))
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}
fn service_body(model: &str, owner: &str, id: &str) -> Value {
    let mut body = json!({
        "labels":{"llmd-owner":owner,"llmd-deployment":id},
        "invokerIamDisabled":false,
        "template":{
            "executionEnvironment":"EXECUTION_ENVIRONMENT_GEN2",
            "scaling":{"minInstanceCount":0,"maxInstanceCount":1},
            "maxInstanceRequestConcurrency":1,"timeout":"600s",
            "containers":[{
                "image":IMAGE,"command":["/bin/sh"],"args":["-c", BOOT],
                "env":[{"name":"MODEL_ID","value":model},{"name":"OLLAMA_CONTEXT_LENGTH","value":"2048"},
                       {"name":"OLLAMA_NUM_PARALLEL","value":"1"},{"name":"OLLAMA_NO_CLOUD","value":"1"}],
                "ports":[{"containerPort":8080}],
                "resources":{"limits":{"cpu":"2","memory":"4Gi"},"cpuIdle":true,"startupCpuBoost":true},
                "startupProbe":{"tcpSocket":{"port":8080},"periodSeconds":10,"timeoutSeconds":2,"failureThreshold":24}
            }]
        }
    });
    if let Some(account) = std::env::var("CLOUD_RUN_SERVICE_ACCOUNT")
        .ok()
        .filter(|s| !s.trim().is_empty())
    {
        body["template"]["serviceAccount"] = json!(account.trim());
    }
    body
}

struct GoogleError {
    code: u16,
    service_disabled: bool,
    message: String,
}
impl GoogleError {
    fn awaiting_activation(&self, row: &Value) -> bool {
        self.service_disabled && row["status"] == "creating" && text(row, "uid").is_empty()
            && row["created_at"].as_f64().is_some_and(|t| db::now() - t < 120.0)
    }

    fn retry_on_next_check(&self, row: &Value) -> bool {
        matches!(self.code, 0 | 408 | 409 | 412 | 429 | 500..=599)
            || (matches!(self.code, 401 | 403)
                && (row["status"] == "deleting" || !text(row, "uid").is_empty()))
    }
}
async fn google(req: reqwest::RequestBuilder, token: &str) -> Result<Value, GoogleError> {
    let resp = req
        .bearer_auth(token)
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| GoogleError {
            code: 0,
            service_disabled: false,
            message: format!("Koneksi ke Google Cloud gagal: {e}"),
        })?;
    let code = resp.status();
    let body = resp.json::<Value>().await.map_err(|_| GoogleError {
        code: code.as_u16(),
        service_disabled: false,
        message: format!("Google Cloud mengirim respons tidak valid (HTTP {code})."),
    })?;
    if code.is_success() {
        return Ok(body);
    }
    let detail = body["error"]["message"]
        .as_str()
        .unwrap_or("Permintaan ditolak.");
    let service_disabled = body["error"]["details"]
        .as_array()
        .is_some_and(|a| a.iter().any(|v| v["reason"] == "SERVICE_DISABLED"));
    let hint = if service_disabled {
        " Klik Coba lagi untuk memeriksa aktivasi Cloud Run API di dashboard."
    } else if code == StatusCode::FORBIDDEN {
        " Periksa akses Cloud Run pada project dan izin menggunakan service account runtime."
    } else if code == StatusCode::UNAUTHORIZED {
        " Periksa kredensial pada host dashboard."
    } else {
        ""
    };
    Err(GoogleError {
        code: code.as_u16(),
        service_disabled,
        message: format!(
            "Google Cloud ({}): {}{}",
            code.as_u16(),
            detail.chars().take(600).collect::<String>(),
            hint
        ),
    })
}

fn state(db: &db::Db, row: &Value, status: &str, message: &str, uri: &str) -> rusqlite::Result<()> {
    // A cancellation received while a cloud request was outstanding must win.
    db.exec(
        "UPDATE cloud_models SET status=?1,message=?2,uri=?3 WHERE id=?4 AND status=?5",
        params![status, message, uri, text(row, "id"), text(row, "status")],
    )?;
    Ok(())
}

fn remember_op(db: &db::Db, row: &Value, op: &Value, kind: &str) -> rusqlite::Result<()> {
    let name = text(op, "name");
    // An operation path is read from Google, never from the browser.
    if !name.is_empty() {
        db.exec(
            "UPDATE cloud_models SET operation=?,op_kind=? WHERE id=?",
            params![name, kind, text(row, "id")],
        )?;
    }
    Ok(())
}

fn forget(db: &db::Db, id: &str) -> rusqlite::Result<()> {
    db.exec(
        "DELETE FROM cloud_models WHERE id=? AND status='deleting'",
        [id],
    )?;
    Ok(())
}
fn owned(row: &Value, service: &Value, owner: &str) -> bool {
    service["labels"]["llmd-owner"] == owner
        && service["labels"]["llmd-deployment"] == row["id"]
        && !text(service, "uid").is_empty()
        && (text(row, "uid").is_empty() || service["uid"] == row["uid"])
}

fn query_url(base: &str, key: &str, value: &str) -> reqwest::Url {
    // base is assembled only from the fixed Google origin and validated path segments.
    let mut url = reqwest::Url::parse(base).expect("valid Cloud Run API URL");
    url.query_pairs_mut().append_pair(key, value);
    url
}

enum SyncError {
    Db(rusqlite::Error),
    Remote(GoogleError),
}
impl From<rusqlite::Error> for SyncError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e)
    }
}
impl From<GoogleError> for SyncError {
    fn from(e: GoogleError) -> Self {
        Self::Remote(e)
    }
}

async fn reconcile(
    db: &db::Db,
    http: &reqwest::Client,
    root: &str,
    row: &Value,
    owner: &str,
    token: &str,
) -> Result<(), SyncError> {
    let id = text(row, "id");
    let status = text(row, "status");
    let deleting = status == "deleting";
    let operation = text(row, "operation");
    if !operation.is_empty() {
        // All requests go to Google's fixed HTTPS origin, even after restart.
        let result = google(http.get(format!("{root}/{operation}")), token).await;
        match result {
            Ok(op) if op["done"] != true => return Ok(()),
            Ok(op) if op["error"].is_object() && !(deleting && row["op_kind"] == "create") => {
                state(
                    db,
                    row,
                    "failed",
                    op["error"]["message"]
                        .as_str()
                        .unwrap_or("Operasi Cloud Run gagal."),
                    "",
                )?;
                db.exec(
                    "UPDATE cloud_models SET operation='',op_kind='' WHERE id=? AND operation=?",
                    params![id, operation],
                )?;
                return Ok(());
            }
            Ok(_) if deleting && row["op_kind"] == "delete" => {
                forget(db, id)?;
                return Ok(());
            }
            Ok(_) => {}
            Err(e) if e.code == 404 => {}
            Err(e) => return Err(e.into()),
        }
        db.exec(
            "UPDATE cloud_models SET operation='',op_kind='' WHERE id=? AND operation=?",
            params![id, operation],
        )?;
    }

    let base = format!(
        "{root}/projects/{}/locations/{}/services",
        text(row, "project"),
        text(row, "region")
    );
    let name = text(row, "service");
    let url = format!("{base}/{name}");
    let result = google(http.get(&url), token).await;
    let service = match result {
        Err(e) if e.code == 404 && deleting => {
            forget(db, id)?;
            return Ok(());
        }
        Err(e) if e.code == 404 && (status == "ready" || !text(row, "uid").is_empty()) => {
            state(
                db,
                row,
                "failed",
                "Layanan sudah dihapus dari Google Cloud.",
                "",
            )?;
            return Ok(());
        }
        Err(e) if e.code == 404 => {
            let op = google(
                http.post(query_url(&base, "serviceId", name))
                    .json(&service_body(text(row, "model"), owner, id)),
                token,
            )
            .await?;
            remember_op(db, row, &op, "create")?;
            return Ok(());
        }
        Err(e) => return Err(e.into()),
        Ok(v) => v,
    };
    if !owned(row, &service, owner) {
        if deleting {
            forget(db, id)?;
        } else {
            state(
                db,
                row,
                "failed",
                "Nama ini dimiliki layanan lain di Google Cloud. Pilih nama layanan lain.",
                "",
            )?;
        }
        return Ok(());
    }
    db.exec(
        "UPDATE cloud_models SET uid=? WHERE id=? AND uid=''",
        params![text(&service, "uid"), id],
    )?;
    if deleting {
        if !text(&service, "deleteTime").is_empty() {
            return Ok(());
        }
        let etag = text(&service, "etag");
        if etag.is_empty() {
            state(
                db,
                row,
                "failed",
                "Identitas versi layanan belum tersedia untuk penghapusan.",
                "",
            )?;
            return Ok(());
        }
        let op = google(http.delete(query_url(&url, "etag", etag)), token).await?;
        remember_op(db, row, &op, "delete")?;
        return Ok(());
    }
    if !text(&service, "deleteTime").is_empty() || service["invokerIamDisabled"] == true {
        state(
            db,
            row,
            "failed",
            "Layanan telah dihapus atau pemeriksaan akses IAM dinonaktifkan.",
            "",
        )?;
        return Ok(());
    }
    let condition = &service["terminalCondition"];
    match text(condition, "state") {
        "CONDITION_SUCCEEDED"
            if service["reconciling"] != true && valid_origin(text(&service, "uri")) =>
        {
            state(
                db,
                row,
                "ready",
                "Model tersedia di Cloud Run.",
                text(&service, "uri").trim_end_matches('/'),
            )?;
        }
        "CONDITION_FAILED" => state(
            db,
            row,
            "failed",
            condition["message"]
                .as_str()
                .unwrap_or("Cloud Run gagal menyiapkan layanan."),
            "",
        )?,
        _ => state(
            db,
            row,
            "creating",
            "Google Cloud sedang menyiapkan model.",
            "",
        )?,
    }
    Ok(())
}

fn record_remote_error(db: &db::Db, row: &Value, err: &GoogleError) -> rusqlite::Result<()> {
    // Service Usage can report ENABLED before the Cloud Run endpoint sees it.
    if err.awaiting_activation(row) {
        return state(db, row, "creating", "Menunggu aktivasi Cloud Run API. Dashboard akan mencoba lagi otomatis.", "");
    }
    let status = if err.retry_on_next_check(row) {
        text(row, "status")
    } else {
        "failed"
    };
    let uri = if status == "ready" {
        text(row, "uri")
    } else {
        ""
    };
    state(db, row, status, &err.message, uri)
}

async fn sync_and_schedule(
    st: &Shared,
    owner: &str,
    access: &Result<String, String>,
    row: Value,
) -> rusqlite::Result<()> {
    let result = match access {
        Ok(token) => reconcile(&st.db, &st.http, RUN, &row, owner, token).await,
        Err(message) => Err(SyncError::Remote(GoogleError {
            code: 0,
            service_disabled: false,
            message: message.clone(),
        })),
    };
    let mut delay = if row["status"] == "ready" { 90.0 } else { 6.0 };
    match result {
        Err(SyncError::Remote(err)) => {
            if err.awaiting_activation(&row) {
                delay = 10.0;
            } else if matches!(err.code, 0 | 401 | 403 | 429) {
                delay = 90.0;
            }
            record_remote_error(&st.db, &row, &err)?;
        }
        Err(SyncError::Db(err)) => return Err(err),
        Ok(()) => {}
    }
    st.db.exec(
        "UPDATE cloud_models SET next_check=? WHERE id=? AND status=?",
        params![db::now() + delay, text(&row, "id"), text(&row, "status")],
    )?;
    Ok(())
}

async fn worker(st: Shared) {
    let Some(owner) = st
        .db
        .get_setting("cloud_owner")
        .and_then(|v| v.as_str().map(str::to_owned))
    else {
        tracing::error!("Identitas provisioning Cloud Run tidak tersedia");
        return;
    };
    loop {
        let due = st.db.query(
            "SELECT * FROM cloud_models WHERE status IN ('creating','ready','deleting')
            AND next_check<=? ORDER BY next_check",
            [db::now()],
        );
        match due {
            Ok(rows) if !rows.is_empty() => {
                let access = cloud_auth::access_token(&st).await;
                stream::iter(rows)
                    .for_each_concurrent(4, |row| {
                        let (st, owner, access) = (&st, owner.as_str(), &access);
                        async move {
                            if let Err(err) = sync_and_schedule(st, owner, access, row).await {
                                tracing::warn!("Sinkronisasi deployment: {err}");
                            }
                        }
                    })
                    .await;
            }
            Err(e) => tracing::warn!("Gagal membaca antrean deployment: {e}"),
            _ => {}
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, extract::Request, routing::any};
    use std::{
        collections::VecDeque,
        path::Path,
        sync::{Arc, Mutex},
    };

    const SERVICES: &str = "/projects/sandbox-project/locations/us-central1/services";
    const SERVICE: &str = "/projects/sandbox-project/locations/us-central1/services/test-model";
    const OP: &str = "projects/sandbox-project/locations/us-central1/operations/operation-1";

    type Step = (reqwest::Method, String, u16, Value);
    fn step(method: reqwest::Method, path: &str, status: u16, body: Value) -> Step {
        (method, path.to_owned(), status, body)
    }
    // A real loopback HTTP transport verifies method, path, auth header and service spec.
    async fn control(
        steps: Vec<Step>,
    ) -> (
        String,
        Arc<Mutex<VecDeque<Step>>>,
        tokio::task::JoinHandle<()>,
    ) {
        let steps = Arc::new(Mutex::new(VecDeque::from(steps)));
        let router = Router::new()
            .fallback(any(
                |State(plan): State<Arc<Mutex<VecDeque<Step>>>>, req: Request| async move {
                    let (method, path, code, body) = plan
                        .lock()
                        .unwrap()
                        .pop_front()
                        .expect("unexpected control-plane request");
                    assert_eq!(req.method(), method);
                    assert_eq!(req.uri().path_and_query().unwrap().as_str(), path);
                    assert_eq!(req.headers()["authorization"], "Bearer fake-test-token");
                    if method == reqwest::Method::POST {
                        let payload = axum::body::to_bytes(req.into_body(), 65536).await.unwrap();
                        let spec: Value = serde_json::from_slice(&payload).unwrap();
                        assert_eq!(spec["invokerIamDisabled"], false);
                        assert_eq!(spec["labels"]["llmd-owner"], "testowner");
                        assert_eq!(spec["template"]["scaling"]["maxInstanceCount"], 1);
                        let c = &spec["template"]["containers"][0];
                        assert_eq!(c["env"][0]["value"], "qwen2.5:0.5b");
                        assert_eq!(c["startupProbe"]["tcpSocket"]["port"], 8080);
                        let script = c["args"][1].as_str().unwrap();
                        assert!(
                            script.find("ollama pull").unwrap() < script.find("0.0.0.0:").unwrap()
                        );
                    }
                    (StatusCode::from_u16(code).unwrap(), Json(body))
                },
            ))
            .with_state(steps.clone());
        let socket = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let url = format!("http://{}", socket.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(socket, router).await.unwrap() });
        (url, steps, task)
    }

    fn fixture() -> (db::Db, Value) {
        let db = db::Db::open(Path::new(":memory:")).unwrap();
        init_schema(&db).unwrap();
        let input = CreateInput {
            project: "sandbox-project".into(),
            region: "us-central1".into(),
            service: "test-model".into(),
            model: "qwen2.5:0.5b".into(),
            confirm: true,
        };
        valid(&input).unwrap();
        let row = enqueue(&db, &input).unwrap();
        assert_eq!(enqueue(&db, &input).unwrap()["id"], row["id"]);
        (db, row)
    }
    fn lookup(db: &db::Db, id: &str) -> Option<Value> {
        db.query_one("SELECT * FROM cloud_models WHERE id=?", [id])
            .unwrap()
    }
    #[test]
    fn new_deployment_waits_briefly_for_api_propagation() {
        let (db, row) = fixture();
        let id = text(&row, "id");
        let disabled = GoogleError {
            code: 403,
            service_disabled: true,
            message: "API belum aktif".into(),
        };
        let mut pending = lookup(&db, id).unwrap();
        record_remote_error(&db, &pending, &disabled).unwrap();
        assert_eq!(lookup(&db, id).unwrap()["status"], "creating");
        pending["created_at"] = json!(db::now() - 121.0);
        record_remote_error(&db, &pending, &disabled).unwrap();
        assert_eq!(lookup(&db, id).unwrap()["status"], "failed");
    }
    #[test]
    fn iam_errors_allow_setup_retry_and_preserve_existing_services() {
        let (db, row) = fixture();
        let id = text(&row, "id");
        let denied = GoogleError {
            code: 403,
            service_disabled: false,
            message: "Periksa IAM".into(),
        };
        record_remote_error(&db, &lookup(&db, id).unwrap(), &denied).unwrap();
        assert_eq!(lookup(&db, id).unwrap()["status"], "failed");
        let input = CreateInput {
            project: text(&row, "project").into(),
            region: text(&row, "region").into(),
            service: text(&row, "service").into(),
            model: text(&row, "model").into(),
            confirm: true,
        };
        let retried = enqueue(&db, &input).unwrap();
        assert_eq!(retried["id"], id);
        assert_eq!(retried["status"], "creating");
        db.exec("UPDATE cloud_models SET status='ready',uid='original',uri='https://model.run.app' WHERE id=?", [id]).unwrap();
        record_remote_error(&db, &lookup(&db, id).unwrap(), &denied).unwrap();
        let row = lookup(&db, id).unwrap();
        assert_eq!(row["status"], "ready");
        assert_eq!(row["uid"], "original");
        assert_eq!(row["message"], "Periksa IAM");
        assert_eq!(
            db.query_one("SELECT enabled FROM providers", [])
                .unwrap()
                .unwrap()["enabled"],
            1
        );
        queue_remove(&db, id).unwrap();
        record_remote_error(&db, &lookup(&db, id).unwrap(), &denied).unwrap();
        assert_eq!(lookup(&db, id).unwrap()["status"], "deleting");
        assert!(enqueue(&db, &input).is_err());
    }
    async fn sync_one(db: &db::Db, client: &reqwest::Client, root: &str, id: &str) {
        let row = lookup(db, id).unwrap();
        if let Err(e) = reconcile(db, client, root, &row, "testowner", "fake-test-token").await {
            match e {
                SyncError::Db(e) => panic!("{e}"),
                SyncError::Remote(e) => panic!("{}", e.message),
            }
        }
    }
    #[tokio::test]
    async fn create_readiness_and_delete_are_reconciled_from_sqlite() {
        use reqwest::Method;
        let (db, row) = fixture();
        let id = text(&row, "id");
        let ready = json!({"uid":"real-uid","etag":"revision1","labels":{"llmd-owner":"testowner","llmd-deployment":id},
            "terminalCondition":{"state":"CONDITION_SUCCEEDED"},"uri":"https://test-model-123.us-central1.run.app"});
        let op_path = format!("/{OP}");
        let (root, steps, task) = control(vec![
            step(Method::GET, SERVICE, 404, json!({})),
            step(
                Method::POST,
                &format!("{SERVICES}?serviceId=test-model"),
                200,
                json!({"name":OP}),
            ),
            step(Method::GET, &op_path, 200, json!({"done":false})),
            step(Method::GET, &op_path, 200, json!({"done":true})),
            step(Method::GET, SERVICE, 200, ready.clone()),
            step(Method::GET, SERVICE, 200, ready),
            step(
                Method::DELETE,
                &format!("{SERVICE}?etag=revision1"),
                200,
                json!({"name":OP}),
            ),
            step(Method::GET, &op_path, 200, json!({"done":true})),
        ])
        .await;
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        sync_one(&db, &client, &root, id).await;
        assert_eq!(lookup(&db, id).unwrap()["operation"], OP);
        sync_one(&db, &client, &root, id).await;
        assert!(db.query("SELECT id FROM providers", []).unwrap().is_empty());
        sync_one(&db, &client, &root, id).await;
        let provider = db
            .query_one("SELECT * FROM providers", [])
            .unwrap()
            .unwrap();
        assert_eq!(lookup(&db, id).unwrap()["status"], "ready");
        assert_eq!(
            provider["base_url"],
            "https://test-model-123.us-central1.run.app/v1"
        );
        assert_eq!(provider["models"], "qwen2.5:0.5b");
        assert_eq!(provider["builtin"], 1);
        queue_remove(&db, id).unwrap();
        assert_eq!(
            db.query_one("SELECT enabled FROM providers", [])
                .unwrap()
                .unwrap()["enabled"],
            0
        );
        sync_one(&db, &client, &root, id).await;
        sync_one(&db, &client, &root, id).await;
        assert!(lookup(&db, id).is_none());
        assert!(db.query("SELECT id FROM providers", []).unwrap().is_empty());
        assert!(steps.lock().unwrap().is_empty());
        task.abort();
    }

    #[tokio::test]
    async fn colliding_service_is_never_adopted_or_deleted() {
        let (db, row) = fixture();
        let id = text(&row, "id");
        let foreign = json!({"uid":"foreign-uid","etag":"other","labels":{"llmd-owner":"another-dashboard","llmd-deployment":id}});
        let (root, steps, task) = control(vec![
            step(reqwest::Method::GET, SERVICE, 200, foreign.clone()),
            step(reqwest::Method::GET, SERVICE, 200, foreign),
        ])
        .await;
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        sync_one(&db, &client, &root, id).await;
        assert_eq!(lookup(&db, id).unwrap()["status"], "failed");
        queue_remove(&db, id).unwrap();
        sync_one(&db, &client, &root, id).await;
        assert!(lookup(&db, id).is_none());
        assert!(steps.lock().unwrap().is_empty());
        task.abort();
    }

    #[tokio::test]
    async fn failed_create_clears_its_operation_and_keeps_provider_unpublished() {
        use reqwest::Method;
        let (db, row) = fixture();
        let id = text(&row, "id");
        remember_op(&db, &row, &json!({"name":OP}), "create").unwrap();
        let failed = json!({"done":true,"error":{"code":3,"message":"Startup probe failed"}});
        let (root, steps, task) = control(vec![
            step(Method::GET, &format!("/{OP}"), 200, failed),
            step(Method::GET, SERVICE, 404, json!({})),
        ])
        .await;
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        sync_one(&db, &client, &root, id).await;
        let record = lookup(&db, id).unwrap();
        assert_eq!(record["status"], "failed");
        assert_eq!(record["message"], "Startup probe failed");
        assert_eq!(record["operation"], "");
        assert!(db.query("SELECT id FROM providers", []).unwrap().is_empty());
        queue_remove(&db, id).unwrap();
        sync_one(&db, &client, &root, id).await;
        assert!(lookup(&db, id).is_none());
        assert!(steps.lock().unwrap().is_empty());
        task.abort();
    }

    #[tokio::test]
    async fn delete_while_create_is_pending_waits_and_cleans_up_owned_service() {
        use reqwest::Method;
        let (db, row) = fixture();
        let id = text(&row, "id");
        remember_op(&db, &row, &json!({"name":OP}), "create").unwrap();
        queue_remove(&db, id).unwrap();
        let service = json!({"uid":"owned-uid","etag":"current","labels":{"llmd-owner":"testowner","llmd-deployment":id}});
        let op = format!("/{OP}");
        let (root, steps, task) = control(vec![
            step(Method::GET, &op, 200, json!({"done":false})),
            step(Method::GET, &op, 200, json!({"done":true})),
            step(Method::GET, SERVICE, 200, service),
            step(
                Method::DELETE,
                &format!("{SERVICE}?etag=current"),
                200,
                json!({"name":OP}),
            ),
            step(Method::GET, &op, 200, json!({"done":true})),
        ])
        .await;
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        sync_one(&db, &client, &root, id).await;
        assert_eq!(lookup(&db, id).unwrap()["status"], "deleting");
        sync_one(&db, &client, &root, id).await;
        assert_eq!(lookup(&db, id).unwrap()["op_kind"], "delete");
        sync_one(&db, &client, &root, id).await;
        assert!(lookup(&db, id).is_none());
        assert!(db.query("SELECT id FROM providers", []).unwrap().is_empty());
        assert!(steps.lock().unwrap().is_empty());
        task.abort();
    }

    #[test]
    fn service_inputs_are_validated_before_accessing_google() {
        for name in [
            "",
            "-cloud",
            "test-",
            "escape/path",
            "alias.example",
            "UPPERCASE",
        ] {
            assert!(!valid_name(name, 1, 49));
        }
        for uri in [
            "http://service.run.app",
            "https://service.run.app.evil.org",
            "https://service.run.app/path",
            "https://user@a.run.app",
            "https://a.run.app:9999",
        ] {
            assert!(!valid_origin(uri));
        }
    }
}
