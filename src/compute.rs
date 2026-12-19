//! Cloud Shell managed Compute Engine hosts. Only the dashboard worker changes resources.
use crate::{
    ApiResult, AppError, Shared, bad, cloud_auth::HostIdentity, cloud_projects, db, instances,
    not_found,
};
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use rusqlite::params;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::HashMap, process::Stdio, time::Duration};
use tokio::{
    process::{Child, Command},
    sync::Mutex,
    time::{sleep, timeout},
};

const BASE: &str = "https://compute.googleapis.com/compute/v1/projects";
const PUBLIC: &str = "SELECT id,project,name,zone,machine,disk,model,task,status,message,created_at,
    uid!='' AS provisioned, CASE WHEN status='ready' AND task!='speech' THEN 'gcp-vm-'||id END AS provider_id FROM vm_models";
use crate::vm_plan::{self, CPUS, PRESETS as MODELS, REGIONS};
type Reply = ApiResult<Json<Value>>;
pub type Tunnels = Mutex<HashMap<String, (Child, u16)>>;

fn schema(db: &db::Db) -> rusqlite::Result<()> {
    db.exec(
        "CREATE TABLE IF NOT EXISTS vm_models (
        id TEXT PRIMARY KEY, project TEXT NOT NULL, account TEXT NOT NULL, name TEXT NOT NULL,
        zone TEXT NOT NULL, machine TEXT NOT NULL, disk INTEGER NOT NULL, model TEXT NOT NULL,
        secret TEXT NOT NULL, uid TEXT NOT NULL DEFAULT '', status TEXT NOT NULL DEFAULT 'creating',
        action TEXT NOT NULL DEFAULT 'create', message TEXT NOT NULL DEFAULT '',
        touched INTEGER NOT NULL DEFAULT 0, stage_since REAL NOT NULL DEFAULT 0,
        rev INTEGER NOT NULL DEFAULT 0, next REAL NOT NULL DEFAULT 0, created_at REAL NOT NULL,
        UNIQUE(project,zone,name))",
        [],
    )?;
    if db
        .query_one(
            "SELECT 1 FROM pragma_table_info('vm_models') WHERE name='revision'",
            [],
        )?
        .is_none()
    {
        db.exec(
            "ALTER TABLE vm_models ADD COLUMN revision TEXT NOT NULL DEFAULT ''",
            [],
        )?;
    }
    if db
        .query_one(
            "SELECT 1 FROM pragma_table_info('vm_models') WHERE name='gated'",
            [],
        )?
        .is_none()
    {
        db.exec(
            "ALTER TABLE vm_models ADD COLUMN gated INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }
    if db
        .query_one(
            "SELECT 1 FROM pragma_table_info('vm_models') WHERE name='task'",
            [],
        )?
        .is_none()
    {
        db.exec(
            "ALTER TABLE vm_models ADD COLUMN task TEXT NOT NULL DEFAULT 'chat'",
            [],
        )?;
    }
    if db
        .query_one(
            "SELECT 1 FROM pragma_table_info('vm_models') WHERE name='projector'",
            [],
        )?
        .is_none()
    {
        db.exec("ALTER TABLE vm_models ADD COLUMN projector TEXT", [])?;
    }
    // Older databases registered every ready VM as a chat provider.
    db.exec("DROP TRIGGER IF EXISTS vm_provider", [])?;
    db.exec("CREATE TRIGGER IF NOT EXISTS vm_chat_provider AFTER UPDATE OF status ON vm_models
        WHEN NEW.status='ready' AND NEW.task!='speech' BEGIN
        INSERT INTO providers(id,name,base_url,models,enabled,builtin,created_at)
        VALUES('gcp-vm-'||NEW.id,'VM · '||NEW.name,'iap://'||NEW.name||'/v1',NEW.model,1,1,NEW.created_at)
        ON CONFLICT(id) DO UPDATE SET enabled=1 WHERE providers.builtin=1; END", [])?;
    db.exec(
        "CREATE TRIGGER IF NOT EXISTS vm_pause AFTER UPDATE OF status ON vm_models
        WHEN NEW.status!='ready' BEGIN UPDATE providers SET enabled=0
        WHERE id='gcp-vm-'||NEW.id AND builtin=1; END",
        [],
    )?;
    db.exec(
        "CREATE TRIGGER IF NOT EXISTS vm_remove AFTER DELETE ON vm_models
        BEGIN DELETE FROM providers WHERE id='gcp-vm-'||OLD.id AND builtin=1; END",
        [],
    )?;
    Ok(())
}

fn s<'a>(r: &'a Value, key: &str) -> &'a str {
    r[key].as_str().unwrap_or_default()
}
fn host_error() -> AppError {
    bad("Jalankan dashboard dengan login di Cloud Shell pada project dan akun pembuat VM.")
}
pub(crate) async fn identity(st: &Shared) -> ApiResult<(String, String)> {
    let project = instances::shell_project()
        .filter(|_| st.cfg.auth_enabled())
        .ok_or_else(host_error)?;
    let Some(HostIdentity::Gcloud(account)) = st.cloud_auth.host().await else {
        return Err(host_error());
    };
    Ok((project, account))
}
async fn authorize(st: &Shared, row: &Value) -> ApiResult<()> {
    let (project, account) = identity(st).await?;
    if row["project"] != project || row["account"] != account {
        return Err(host_error());
    }
    Ok(())
}

pub async fn list(State(st): State<Shared>) -> Reply {
    let host = identity(&st).await.ok();
    let rows = st.db.query(
        &format!("{PUBLIC} WHERE project=? AND account=? ORDER BY created_at DESC"),
        params![host.as_ref().map(|a| &a.0), host.as_ref().map(|a| &a.1)],
    )?;
    Ok(Json(json!({
        "project": host.as_ref().map(|a| &a.0), "account": host.as_ref().map(|a| &a.1),
        "deployments": rows, "cpus": CPUS,
        "models": MODELS.iter().map(|(id,params,min)| json!({"id":id,"params":params,"min":min})).collect::<Vec<_>>(),
        "regions": REGIONS.iter().map(|(id,name,rate)| json!({"id":id,"name":name,"rate":rate})).collect::<Vec<_>>()
    })))
}

#[derive(Deserialize)]
pub struct Create {
    project: String,
    name: String,
    zone: String,
    cpu: u32,
    disk: u32,
    model: String,
    #[serde(default)]
    machine: String,
    #[serde(default)]
    revision: String,
    task: Option<String>,
    confirm: bool,
}
fn validate(input: &Create, plan: &vm_plan::Plan) -> ApiResult<String> {
    if let Some(access) = &plan.access
        && !access.allowed
    {
        return Err(bad(access.message.clone()));
    }
    if !input.confirm {
        return Err(bad("Konfirmasikan pembuatan VM, aktivasi API, dan biaya."));
    }
    if !cloud_projects::valid_project(&input.project)
        || !regex::Regex::new(r"^[a-z]([a-z0-9-]{0,61}[a-z0-9])?$")
            .unwrap()
            .is_match(&input.name)
    {
        return Err(bad("Project atau nama VM tidak valid."));
    }
    if input.revision != plan.revision || input.task.as_deref().is_some_and(|t| t != plan.task) {
        return Err(bad(
            "Revisi atau dukungan model berubah. Baca ulang model untuk memperbarui estimasi.",
        ));
    }
    let machine = if input.machine.is_empty() {
        format!("e2-standard-{}", input.cpu)
    } else {
        input.machine.clone()
    };
    if !plan.options.iter().any(|c| {
        c.machine == machine
            && c.cpu == input.cpu
            && c.zones.contains(&input.zone)
            && (c.disk..=200).contains(&input.disk)
    }) {
        return Err(bad(
            "Mesin, zona atau disk tidak cocok dengan kebutuhan model.",
        ));
    }
    Ok(machine)
}

fn enqueue(db: &db::Db, input: &Create, account: &str, plan: &vm_plan::Plan) -> ApiResult<Value> {
    let machine = validate(input, plan)?;
    let id = db::new_id();
    let count = db.exec(
        "INSERT INTO vm_models(id,project,account,name,zone,machine,disk,model,secret,created_at,revision,gated,task,projector)
        VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT(project,zone,name) DO NOTHING",
        params![
            id,
            input.project,
            account,
            input.name,
            input.zone,
            machine,
            input.disk,
            plan.model,
            hex::encode(rand::random::<[u8; 32]>()),
            db::now(), plan.revision, plan.access.is_some(), plan.task, plan.projector
        ],
    )?;
    if count == 0 {
        return Err(bad("Nama VM sudah terdaftar di zona ini."));
    }
    db.query_one(&format!("{PUBLIC} WHERE id=?"), [&id])?
        .ok_or_else(|| not_found("VM tidak ditemukan."))
}
pub async fn create(State(st): State<Shared>, Json(input): Json<Create>) -> Reply {
    if !input.confirm {
        return Err(bad("Konfirmasikan pembuatan VM, aktivasi API, dan biaya."));
    }
    let (project, account) = identity(&st).await?;
    if input.project != project {
        return Err(host_error());
    }
    let plan = vm_plan::resolve(&st, &input.model).await?;
    let machine = validate(&input, &plan)?;
    crate::vm_check::require_gpu(&st, &project, &input.zone, &machine).await?;
    enqueue(&st.db, &input, &account, &plan).map(Json)
}

#[derive(Deserialize)]
pub struct EnableChecks {
    project: String,
    confirm: bool,
}

pub async fn enable_checks(State(st): State<Shared>, Json(input): Json<EnableChecks>) -> Reply {
    if !input.confirm {
        return Err(bad(
            "Konfirmasikan aktivasi Cloud Billing API dan Compute Engine API.",
        ));
    }
    enable_services(
        &st,
        &input.project,
        &[
            "services",
            "enable",
            "cloudbilling.googleapis.com",
            "compute.googleapis.com",
        ],
    )
    .await
}

pub async fn enable_quota_api(State(st): State<Shared>, Json(input): Json<EnableChecks>) -> Reply {
    if !input.confirm {
        return Err(bad("Konfirmasikan aktivasi Cloud Quotas API."));
    }
    enable_services(
        &st,
        &input.project,
        &["services", "enable", "cloudquotas.googleapis.com"],
    )
    .await
}

async fn enable_services(st: &Shared, requested: &str, args: &[&str]) -> Reply {
    let (project, account) = identity(st).await?;
    if requested != project {
        return Err(host_error());
    }
    run(&json!({"project":project, "account":account}), args).await?;
    Ok(Json(json!({"enabled":true})))
}

#[derive(Deserialize)]
pub struct Confirm {
    confirm: bool,
    name: String,
}
fn lookup(db: &db::Db, id: &str) -> ApiResult<Value> {
    db.query_one("SELECT * FROM vm_models WHERE id=?", [id])?
        .ok_or_else(|| not_found("VM tidak ditemukan."))
}

pub async fn chat_target(st: &Shared, id: &str, sending: bool) -> ApiResult<(String, String)> {
    let row = lookup(&st.db, id)?;
    authorize(st, &row).await?;
    if row["task"] == "speech" {
        return Err(bad("VM ini khusus transkripsi suara."));
    }
    if sending && row["status"] != "ready" {
        return Err(bad("VM belum siap. Periksa status di Daftar VM."));
    }
    Ok((format!("gcp-vm-{id}"), s(&row, "model").to_owned()))
}
fn queue_action(db: &db::Db, row: &Value, action: &str, input: Confirm) -> ApiResult<()> {
    if !input.confirm || input.name != row["name"] {
        return Err(bad("Konfirmasikan nama VM."));
    }
    let status = s(row, "status");
    let (action, next) = match action {
        "delete" if status != "deleting" => ("delete", "deleting"),
        "start" if status == "stopped" => ("start", "starting"),
        "stop"
            if !s(row, "uid").is_empty()
                && !matches!(status, "stopped" | "stopping" | "deleting") =>
        {
            ("stop", "stopping")
        }
        "retry" if status == "failed" && row["action"] == "create" => ("create", "creating"),
        "retry" if status == "failed" => ("watch", "checking"),
        _ => return Err(bad("Aksi tidak tersedia untuk status ini.")),
    };
    if db.exec("UPDATE vm_models SET action=?,status=?,message='',rev=rev+1,next=0,stage_since=0 WHERE id=? AND rev=? AND status=?",
        params![action,next,s(row,"id"),row["rev"].as_i64(),status])? == 0 {
        return Err(bad("Status VM berubah. Segarkan halaman."));
    }
    Ok(())
}
pub async fn action(
    State(st): State<Shared>,
    Path((id, action)): Path<(String, String)>,
    Json(input): Json<Confirm>,
) -> Reply {
    let row = lookup(&st.db, &id)?;
    authorize(&st, &row).await?;
    queue_action(&st.db, &row, &action, input)?;
    Ok(Json(json!({"queued":true})))
}

fn gcloud(row: &Value, args: &[&str]) -> Command {
    let mut cmd = Command::new("gcloud");
    cmd.args(args)
        .arg(format!("--project={}", s(row, "project")))
        .arg(format!("--account={}", s(row, "account")))
        .args(["--quiet", "--format=none"])
        .env("CLOUDSDK_CORE_DISABLE_PROMPTS", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .kill_on_drop(true);
    cmd
}
async fn run(row: &Value, args: &[&str]) -> ApiResult<()> {
    let output = timeout(Duration::from_secs(300), gcloud(row, args).output())
        .await
        .map_err(|_| bad("Google Cloud belum merespons. Periksa status VM sebelum mencoba lagi."))?
        .map_err(|_| bad("gcloud tidak tersedia."))?;
    if !output.status.success() {
        let mut message = String::from_utf8_lossy(&output.stderr).into_owned();
        if !s(row, "secret").is_empty() {
            message = message.replace(s(row, "secret"), "[redacted]");
        }
        return Err(bad(message.chars().take(800).collect::<String>()));
    }
    Ok(())
}
fn compute_url(row: &Value) -> String {
    format!(
        "{BASE}/{}/zones/{}/instances/{}",
        s(row, "project"),
        s(row, "zone"),
        s(row, "name")
    )
}
async fn read(st: &Shared, url: String) -> ApiResult<Option<Value>> {
    let token = st.cloud_auth.token(None).await.map_err(bad)?;
    match cloud_projects::google_json(st.http.get(url), &token).await {
        Ok(body) => Ok(Some(body)),
        Err(e) if e.0 == StatusCode::NOT_FOUND => Ok(None),
        Err(e) => Err(e),
    }
}
fn owned(row: &Value, vm: &Value) -> bool {
    vm["labels"]["llmd-vm"] == row["id"]
        && !s(vm, "id").is_empty()
        && (s(row, "uid").is_empty() || vm["id"] == row["uid"])
}
async fn firewall(st: &Shared, row: &Value, remove: bool) -> ApiResult<()> {
    let tag = format!("llmd-{}", s(row, "id"));
    let rule = read(
        st,
        format!("{BASE}/{}/global/firewalls/{tag}", s(row, "project")),
    )
    .await?;
    if let Some(rule) = rule {
        if rule["targetTags"] != json!([tag]) || rule["description"] != tag {
            return Err(bad("Aturan firewall ini bukan milik deployment."));
        }
        if remove {
            run(row, &["compute", "firewall-rules", "delete", &tag]).await?;
        }
    } else if !remove {
        run(
            row,
            &[
                "compute",
                "firewall-rules",
                "create",
                &tag,
                "--network=default",
                "--direction=INGRESS",
                "--allow=tcp:11435",
                "--source-ranges=35.235.240.0/20",
                &format!("--target-tags={tag}"),
                &format!("--description={tag}"),
            ],
        )
        .await?;
    }
    Ok(())
}

fn gpu(row: &Value) -> bool {
    !s(row, "machine").starts_with("e2-")
}
fn startup(row: &Value) -> String {
    include_str!("vm-startup.sh")
        .replace("@PROJECTOR@", s(row, "projector"))
        .replace("@VISION_PROBE@", include_str!("vm-vision.py"))
        .replace("@TASK@", s(row, "task"))
        .replace("@TRANSFORMERS@", include_str!("vm-transformers.py"))
        .replace("@GATED@", if row["gated"] == 1 { "yes" } else { "no" })
        .replace(
            "@RECEIVER@",
            if row["gated"] == 1 {
                include_str!("vm-receive.py")
            } else {
                ""
            },
        )
        .replace("@MODEL@", s(row, "model"))
        .replace("@GPU@", if gpu(row) { "yes" } else { "no" })
        .replace("@REVISION@", s(row, "revision"))
        .replace("@KEY@", s(row, "secret"))
        .replace("@IMAGE@", crate::cloud_run::IMAGE)
}
async fn provision(st: &Shared, row: &Value) -> ApiResult<()> {
    let id = s(row, "id");
    let file = st
        .cfg
        .data_dir
        .join(format!("startup-{id}-{}.sh", db::new_id()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    use std::io::Write;
    options
        .open(&file)
        .and_then(|mut f| f.write_all(startup(row).as_bytes()))
        .map_err(|_| bad("Tidak dapat menyiapkan skrip VM."))?;
    let zone = format!("--zone={}", s(row, "zone"));
    let machine = format!("--machine-type={}", s(row, "machine"));
    let disk = format!("--boot-disk-size={}GB", row["disk"]);
    let label = format!("--labels=llmd-vm={id}");
    let tag = format!("--tags=llmd-{id}");
    let metadata = format!("--metadata-from-file=startup-script={}", file.display());
    let mut args = vec![
        "compute",
        "instances",
        "create",
        s(row, "name"),
        &zone,
        &machine,
        "--network=default",
        "--no-service-account",
        "--no-scopes",
        "--boot-disk-type=pd-balanced",
        "--boot-disk-auto-delete",
        &disk,
        &label,
        &tag,
        "--metadata=enable-guest-attributes=TRUE,block-project-ssh-keys=TRUE",
        &metadata,
    ];
    if gpu(row) {
        args.extend([
            "--image-project=ubuntu-os-cloud",
            "--image-family=ubuntu-2404-lts-amd64",
            "--maintenance-policy=TERMINATE",
        ]);
        // G2 and A2 machines include a fixed accelerator. N1 requires an attachment.
        if s(row, "machine").starts_with("n1-") {
            args.push("--accelerator=type=nvidia-tesla-t4,count=1");
        }
    } else {
        args.extend(["--image-project=debian-cloud", "--image-family=debian-12"]);
    }
    let result = run(row, &args).await;
    let _ = std::fs::remove_file(file);
    result
}

// Only gcloud can open the forward. Never accept a provider URL from a VM or browser.
async fn forward(st: &Shared, row: &Value) -> ApiResult<u16> {
    let id = s(row, "id");
    let mut tunnels = st.tunnels.lock().await;
    if let Some((child, port)) = tunnels.get_mut(id)
        && matches!(child.try_wait(), Ok(None))
    {
        return Ok(*port);
    }
    let listener =
        std::net::TcpListener::bind("127.0.0.1:0").map_err(|_| bad("Port IAP tidak tersedia."))?;
    let addr = listener
        .local_addr()
        .map_err(|_| bad("Port IAP tidak tersedia."))?;
    drop(listener);
    let mut child = gcloud(
        row,
        &[
            "compute",
            "start-iap-tunnel",
            s(row, "name"),
            "11435",
            &format!("--zone={}", s(row, "zone")),
            &format!("--local-host-port={addr}"),
        ],
    )
    .stderr(Stdio::null())
    .spawn()
    .map_err(|_| bad("Gagal menjalankan tunnel IAP."))?;
    for _ in 0..80 {
        if !matches!(child.try_wait(), Ok(None)) {
            break;
        }
        if tokio::net::TcpStream::connect(addr).await.is_ok() {
            tunnels.insert(id.into(), (child, addr.port()));
            return Ok(addr.port());
        }
        sleep(Duration::from_millis(250)).await;
    }
    Err(bad(
        "Tunnel IAP gagal. Periksa izin IAP-secured Tunnel User dan akses firewall IAP ke port 11435.",
    ))
}
fn local_request(
    port: u16,
    row: &Value,
    method: reqwest::Method,
    path: &str,
) -> ApiResult<reqwest::RequestBuilder> {
    let http = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(600))
        .build()
        .map_err(|_| bad("Klien IAP gagal."))?;
    Ok(http
        .request(method, format!("http://127.0.0.1:{port}/v1{path}"))
        .bearer_auth(s(row, "secret")))
}
fn whisper_body(model: &str, audio: &[u8], boundary: &str) -> ApiResult<Vec<u8>> {
    if !(46..=4_000_000).contains(&audio.len())
        || !audio.starts_with(b"RIFF")
        || &audio[8..16] != b"WAVEfmt "
        || &audio[36..40] != b"data"
        || audio[20..28] != [1, 0, 1, 0, 128, 62, 0, 0]
        || audio[34..36] != [16, 0]
        || u32::from_le_bytes(audio[40..44].try_into().unwrap()) as usize != audio.len() - 44
    {
        return Err(bad("Gunakan rekaman WAV mono 16 kHz hingga dua menit."));
    }
    let mut body=format!("--{boundary}\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\n{model}\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"voice.wav\"\r\nContent-Type: audio/wav\r\n\r\n").into_bytes();
    body.extend_from_slice(audio);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    Ok(body)
}

pub async fn transcribe(
    State(st): State<Shared>,
    Path(id): Path<String>,
    audio: axum::body::Bytes,
) -> Reply {
    let row = lookup(&st.db, &id)?;
    authorize(&st, &row).await?;
    if row["task"] != "speech" || row["status"] != "ready" {
        return Err(bad("VM transkripsi belum siap."));
    }
    let boundary = format!("llmd-{}", db::new_id());
    let body = whisper_body(s(&row, "model"), &audio, &boundary)?;
    let port = forward(&st, &row).await?;
    let response = local_request(port, &row, reqwest::Method::POST, "/audio/transcriptions")?
        .header(
            "Content-Type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(body)
        .send()
        .await
        .map_err(|_| bad("VM transkripsi tidak dapat dihubungi."))?;
    if !response.status().is_success() {
        return Err(bad("Model gagal memproses rekaman."));
    }
    let result: Value = response
        .json()
        .await
        .map_err(|_| bad("Respons transkripsi tidak valid."))?;
    let text = result["text"]
        .as_str()
        .filter(|t| !t.trim().is_empty())
        .ok_or_else(|| bad("Suara belum terdeteksi."))?;
    Ok(Json(json!({"text":text})))
}

pub async fn request(
    st: &Shared,
    id: &str,
    method: reqwest::Method,
    path: &str,
) -> Result<reqwest::RequestBuilder, String> {
    let row = lookup(&st.db, id).map_err(|e| e.1)?;
    authorize(st, &row).await.map_err(|e| e.1)?;
    if row["status"] != "ready" || !matches!(path, "/models" | "/chat/completions") {
        return Err("VM belum siap.".into());
    }
    let port = forward(st, &row).await.map_err(|e| e.1)?;
    local_request(port, &row, method, path).map_err(|e| e.1)
}

fn progress(
    db: &db::Db,
    row: &Value,
    action: &str,
    status: &str,
    message: &str,
    delay: f64,
) -> ApiResult<()> {
    db.exec(
        "UPDATE vm_models SET action=?, status=?,message=?,next=?,
         stage_since=CASE WHEN stage_since=0 OR status!=? THEN ? ELSE stage_since END
         WHERE id=? AND rev=?",
        params![
            action,
            status,
            message,
            db::now() + delay,
            status,
            db::now(),
            s(row, "id"),
            row["rev"].as_i64()
        ],
    )?;
    Ok(())
}

async fn check_deployment_quota(st: &Shared, row: &Value) -> ApiResult<()> {
    crate::vm_check::require_gpu(st, s(row, "project"), s(row, "zone"), s(row, "machine")).await
}

async fn step(st: &Shared, row: &Value) -> ApiResult<()> {
    authorize(st, row).await?;
    let db = &st.db;
    let id = s(row, "id");
    let name = s(row, "name");
    let zone = format!("--zone={}", s(row, "zone"));
    let action = s(row, "action");
    let url = compute_url(row);
    // No infrastructure was requested if validation or API activation failed.
    if action == "delete" && row["touched"] == 0 && s(row, "uid").is_empty() {
        db.exec(
            "DELETE FROM vm_models WHERE id=? AND action='delete' AND touched=0",
            [id],
        )?;
        return Ok(());
    }
    if action == "create" {
        progress(
            db,
            row,
            "create",
            "creating",
            "Memeriksa Compute Engine API dan IAP API…",
            0.0,
        )?;
        run(
            row,
            &[
                "services",
                "enable",
                "compute.googleapis.com",
                "iap.googleapis.com",
            ],
        )
        .await?;
        if lookup(db, id)?["rev"] != row["rev"] {
            return Ok(());
        }
    }
    let inspect = || read(st, format!("{url}?fields=id,status,labels"));
    let mut result = inspect().await;
    if action == "create" {
        // Service enablement can take time to propagate to Compute.
        for seconds in [3, 6, 12] {
            if !matches!(&result,Err(e) if e.0 == StatusCode::FORBIDDEN) {
                break;
            }
            sleep(Duration::from_secs(seconds)).await;
            if lookup(db, id)?["rev"] != row["rev"] {
                return Ok(());
            }
            result = inspect().await;
        }
    }
    let vm = result?;
    if let Some(ref instance) = vm {
        if !owned(row, instance) {
            if action == "delete" && s(row, "uid").is_empty() {
                // A name collision must never let us remove somebody else's VM.
                firewall(st, row, true).await?;
                db.exec("DELETE FROM vm_models WHERE id=? AND action='delete'", [id])?;
                return Ok(());
            }
            return Err(bad(
                "Nama dipakai VM lain atau label/ID berubah. VM tersebut tidak disentuh.",
            ));
        }
        db.exec(
            "UPDATE vm_models SET uid=? WHERE id=? AND uid=''",
            params![s(instance, "id"), id],
        )?;
    }
    if action == "delete" {
        st.tunnels.lock().await.remove(id);
        if vm.is_some() {
            run(
                row,
                &[
                    "compute",
                    "instances",
                    "delete",
                    name,
                    &zone,
                    "--delete-disks=boot",
                ],
            )
            .await?;
        }
        firewall(st, row, true).await?;
        db.exec("DELETE FROM vm_models WHERE id=? AND action='delete'", [id])?;
        return Ok(());
    }
    if action == "create" && vm.is_none() && s(row, "uid").is_empty() {
        // Quota can change while queued. This also covers retries.
        check_deployment_quota(st, row).await?;
        if row["gated"] == 1 {
            // Verify the pinned files before incurring charges, including after a retry.
            // Generate fresh signed links only when the receiver is ready.
            crate::hf_hub::manifest(
                st,
                s(row, "model"),
                s(row, "revision"),
                row["projector"].as_str(),
            )
            .await?;
        }
        if db.exec(
            "UPDATE vm_models SET touched=1 WHERE id=? AND rev=?",
            params![id, row["rev"].as_i64()],
        )? == 0
        {
            return Ok(());
        }
        progress(
            db,
            row,
            "create",
            "creating",
            "Menyiapkan akses privat IAP…",
            0.0,
        )?;
        firewall(st, row, false).await?;
        if lookup(db, id)?["rev"] != row["rev"] {
            return Ok(());
        }
        progress(
            db,
            row,
            "create",
            "creating",
            "Membuat VM Compute Engine…",
            0.0,
        )?;
        provision(st, row).await?;
        return progress(db, row, "watch", "creating", "Menunggu VM menyala…", 2.0);
    }
    let vm =
        vm.ok_or_else(|| bad("VM tidak ditemukan. Hapus catatan untuk membersihkan aturan IAP."))?;
    let state = s(&vm, "status");
    if action == "stop" && !matches!(state, "TERMINATED" | "STOPPING") {
        st.tunnels.lock().await.remove(id);
        run(row, &["compute", "instances", "stop", name, &zone]).await?;
        return progress(
            db,
            row,
            "watch",
            "stopped",
            "Disk tetap tersimpan dan ditagih.",
            60.0,
        );
    }
    if action == "start" && state == "TERMINATED" {
        check_deployment_quota(st, row).await?;
        if lookup(db, id)?["rev"] != row["rev"] {
            return Ok(());
        }
        run(row, &["compute", "instances", "start", name, &zone]).await?;
        return progress(
            db,
            row,
            "watch",
            "starting",
            "Menunggu server inferensi…",
            5.0,
        );
    }
    if state != "RUNNING" {
        st.tunnels.lock().await.remove(id);
        return match state {
            "TERMINATED" => progress(
                db,
                row,
                "watch",
                "stopped",
                "Disk tetap tersimpan dan ditagih.",
                60.0,
            ),
            "STOPPING" => progress(db, row, "watch", "stopping", state, 5.0),
            _ => progress(db, row, "watch", "creating", state, 5.0),
        };
    }

    let attrs = read(
        st,
        format!("{url}/getGuestAttributes?queryPath=llmd%2Fstage"),
    )
    .await?;
    let stage = attrs
        .as_ref()
        .and_then(|a| a["queryValue"]["items"].as_array())
        .and_then(|arr| arr.iter().find(|item| item["key"] == "stage"))
        .and_then(|item| item["value"].as_str())
        .unwrap_or("");
    let since = row["stage_since"].as_f64().unwrap_or_default();
    if since > 0.0
        && (stage == row["status"] || (stage.is_empty() && row["status"] == "installing"))
        && matches!(
            stage,
            "" | "drivers" | "installing" | "starting" | "downloading"
        )
        && db::now() - since
            > if stage == "downloading" {
                2100.0
            } else {
                1200.0
            }
    {
        return Err(bad(
            "Tahap startup terlalu lama. Periksa guest attributes atau matikan dan nyalakan VM untuk mengulang instalasi.",
        ));
    }
    match stage {
        "authorizing" if row["gated"] == 1 => {
            if row["status"] == "authorizing" && since > 0.0 && db::now() - since > 600.0 {
                return Err(bad(
                    "Transfer izin model terlalu lama. Periksa koneksi IAP.",
                ));
            }
            progress(
                db,
                row,
                "watch",
                "authorizing",
                "Menyinkronkan file Hugging Face melalui IAP…",
                5.0,
            )?;
            let port = forward(st, row).await?;
            let manifest = crate::hf_hub::manifest(
                st,
                s(row, "model"),
                s(row, "revision"),
                row["projector"].as_str(),
            )
            .await?;
            if lookup(db, id)?["rev"] != row["rev"] {
                return Ok(());
            }
            let sent = local_request(port, row, reqwest::Method::POST, "/hub-files")?
                .timeout(Duration::from_secs(120))
                .json(&manifest)
                .send()
                .await;
            if !sent.is_ok_and(|r| r.status().is_success()) {
                st.tunnels.lock().await.remove(id);
                return progress(
                    db,
                    row,
                    "watch",
                    "authorizing",
                    "Menunggu koneksi unduhan melalui IAP…",
                    8.0,
                );
            }
            progress(
                db,
                row,
                "watch",
                "downloading",
                "Mengunduh model dari Hugging Face…",
                8.0,
            )
        }
        "failed-authorizing" => Err(bad(
            "Sinkronisasi Hugging Face belum selesai. Periksa token baca, lalu matikan dan nyalakan VM.",
        )),
        "ready" => {
            let port = forward(st, row).await?;
            let response = local_request(port, row, reqwest::Method::GET, "/models")?
                .timeout(Duration::from_secs(12))
                .send()
                .await;
            let mut found = false;
            if let Ok(response) = response
                && response.status().is_success()
                && let Ok(data) = response.json::<Value>().await
            {
                found = data["data"].as_array().is_some_and(|items| {
                    items
                        .iter()
                        .any(|m| s(m, "id").eq_ignore_ascii_case(s(row, "model")))
                });
            }
            if found {
                progress(db, row, "watch", "ready", "Terhubung melalui IAP.", 45.0)
            } else {
                st.tunnels.lock().await.remove(id);
                Err(bad(
                    "Model terpasang tetapi koneksi inferensi IAP belum siap. Coba lagi.",
                ))
            }
        }
        "drivers" | "installing" | "downloading" | "starting" => {
            progress(db, row, "watch", stage, "", 5.0)
        }
        "failed-drivers" => Err(bad(
            "Driver NVIDIA atau NVIDIA Container Toolkit gagal. Cek kuota dan kompatibilitas GPU.",
        )),
        "failed-installing" => Err(bad(
            "Instalasi Docker atau Ollama gagal. Periksa akses internet VM.",
        )),
        "failed-downloading" => Err(bad(
            "Unduhan model gagal. Periksa akses Hugging Face, jaringan, dan ruang disk.",
        )),
        "failed-starting" => Err(bad(
            "Model gagal dimuat. Periksa kompatibilitas runtime serta kapasitas RAM dan VRAM.",
        )),
        "failed-vision" => Err(bad(
            "Uji gambar gagal. Periksa kecocokan model GGUF dan proyektor mmproj serta kapasitas RAM VM.",
        )),
        _ => progress(
            db,
            row,
            "watch",
            "installing",
            "Menunggu skrip startup VM…",
            5.0,
        ),
    }
}
pub fn init(st: &Shared) -> rusqlite::Result<()> {
    schema(&st.db)?;
    st.db.exec(
        "UPDATE vm_models SET status='checking',next=0 WHERE status='ready'",
        [],
    )?;
    if instances::in_cloud_shell() && st.cfg.auth_enabled() {
        tokio::spawn(worker(st.clone()));
    }
    Ok(())
}
async fn worker(st: Shared) {
    let mut tasks = tokio::task::JoinSet::new();
    let mut busy = std::collections::HashSet::new();
    loop {
        while let Some(result) = tasks.try_join_next() {
            if let Ok(id) = result {
                busy.remove(&id);
            }
        }
        if let Ok((project, account)) = identity(&st).await {
            let rows = st.db.query("SELECT * FROM vm_models WHERE next<=? AND project=? AND account=? AND status!='failed' ORDER BY next",
                params![db::now(),project,account]);
            match rows {
                Ok(rows) => {
                    for row in rows {
                        if tasks.len() >= 4 {
                            break;
                        }
                        let id = s(&row, "id").to_owned();
                        if !busy.insert(id.clone()) {
                            continue;
                        }
                        let st = st.clone();
                        tasks.spawn(async move {
                            if let Err(e) = step(&st, &row).await {
                                st.tunnels.lock().await.remove(&id);
                                let _ =
                                    progress(&st.db, &row, s(&row, "action"), "failed", &e.1, 0.0);
                            }
                            id
                        });
                    }
                }
                Err(e) => tracing::warn!("VM queue: {e}"),
            }
        }
        sleep(Duration::from_secs(3)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn input() -> Create {
        Create {
            project: "sandbox-project".into(),
            name: "llm-test".into(),
            zone: "asia-southeast2-a".into(),
            cpu: 2,
            disk: 30,
            model: MODELS[0].0.into(),
            machine: String::new(),
            revision: String::new(),
            task: None,
            confirm: true,
        }
    }
    fn fixture() -> (db::Db, Value) {
        let db = db::Db::open(std::path::Path::new(":memory:")).unwrap();
        schema(&db).unwrap();
        let public = enqueue(
            &db,
            &input(),
            "dev@example.com",
            &vm_plan::preset(MODELS[0].0).unwrap(),
        )
        .unwrap();
        assert_eq!(public["status"], "creating");
        assert!(public.get("secret").is_none() && public.get("account").is_none());
        let row = lookup(&db, s(&public, "id")).unwrap();
        (db, row)
    }
    #[test]
    fn speech_deployments_accept_pcm_and_do_not_publish_chat_providers() {
        let (db, mut row) = fixture();
        db.exec("UPDATE vm_models SET task='speech',status='ready'", [])
            .unwrap();
        assert!(
            db.query_one("SELECT 1 FROM providers WHERE id LIKE 'gcp-vm-%'", [])
                .unwrap()
                .is_none()
        );
        row = lookup(&db, s(&row, "id")).unwrap();
        let script = startup(&row);
        assert!(script.contains("task='speech'") && !script.contains("@TRANSFORMERS@"));
        let mut audio=b"RIFF\x26\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\x3e\0\0\0\x7d\0\0\x02\0\x10\0data\x02\0\0\0\0\0".to_vec();
        let body = whisper_body("openai/whisper-small", &audio, "test").unwrap();
        assert!(body.ends_with(b"\r\n--test--\r\n"));
        audio[22] = 2;
        assert!(whisper_body("demo", &audio, "test").is_err());
        assert!(whisper_body("demo", b"", "test").is_err());
    }
    #[test]
    fn gated_vm_requires_access_and_embeds_only_the_receiver() {
        let (db, mut row) = fixture();
        let mut plan = vm_plan::preset(MODELS[0].0).unwrap();
        plan.access = Some(crate::hf_hub::Access::default());
        assert!(validate(&input(), &plan).is_err());
        plan.access.as_mut().unwrap().allowed = true;
        let mut create = input();
        create.name = "gated-model".to_owned();
        let public = enqueue(&db, &create, "dev@example.com", &plan).unwrap();
        assert!(!startup(&row).contains("class Receive"));
        row = lookup(&db, s(&public, "id")).unwrap();
        assert_eq!(row["gated"], 1);
        let script = startup(&row);
        assert!(script.contains("class Receive") && script.contains("gated='yes'"));
        assert!(!script.contains("HF_TOKEN") && !script.contains("@RECEIVER@"));
    }
    #[test]
    fn validate_before_provisioning() {
        assert!(validate(&input(), &vm_plan::preset(MODELS[0].0).unwrap()).is_ok());
        for invalid in [
            Create {
                confirm: false,
                ..input()
            },
            Create { disk: 0, ..input() },
            Create {
                name: "--flags".into(),
                ..input()
            },
            Create {
                zone: "other-a".into(),
                ..input()
            },
            Create {
                model: "model; command".into(),
                ..input()
            },
            Create {
                model: MODELS[3].0.into(),
                ..input()
            },
        ] {
            assert!(
                vm_plan::preset(&invalid.model)
                    .is_none_or(|plan| validate(&invalid, &plan).is_err())
            );
        }
    }
    #[test]
    fn vision_deployment_keeps_its_projector_and_checks_the_image_path() {
        let (db, old) = fixture();
        assert!(old["projector"].is_null());
        let mut plan = vm_plan::preset(MODELS[0].0).unwrap();
        plan.model = "hf.co/owner/example-GGUF:example-Q4_K_M.gguf".into();
        plan.revision = "b".repeat(40);
        plan.task = "vision";
        plan.projector = Some("mmproj-F16.gguf".into());
        let mut request = input();
        request.name = "vision-test".into();
        request.revision = plan.revision.clone();
        request.task = Some("chat".into());
        assert!(validate(&request, &plan).is_err());
        request.task = Some("vision".into());
        let public = enqueue(&db, &request, "dev@example.com", &plan).unwrap();
        assert_eq!(public["task"], "vision");
        let row = lookup(&db, s(&public, "id")).unwrap();
        let script = startup(&row);
        assert!(script.contains("projector='mmproj-F16.gguf'"));
        assert!(script.contains("model='hf.co/owner/example-GGUF:example-Q4_K_M.gguf'"));
        assert!(script.contains("gpu='no'") && script.contains("-ngl 0 --no-mmproj-offload"));
        assert!(script.contains("$repo/resolve/$revision/$name"));
        assert!(script.contains("--mmproj \"/weights/$projector\""));
        assert!(script.contains("--alias \"$model\" --host 127.0.0.1 --port 11434"));
        assert!(
            script.find("Image inference failed").unwrap() < script.find("report ready").unwrap()
        );
        assert!(!script.contains("@VISION_PROBE@") && !script.contains("@PROJECTOR@"));
    }
    #[test]
    fn startup_and_identity_are_scoped_to_the_deployment() {
        let (db, mut row) = fixture();
        assert!(
            enqueue(
                &db,
                &input(),
                "dev@example.com",
                &vm_plan::preset(MODELS[0].0).unwrap()
            )
            .is_err()
        );
        let script = startup(&row);
        assert!(script.contains("hf.co/Qwen/Qwen2.5-0.5B-Instruct-GGUF:Q4_K_M"));
        assert!(script.contains("127.0.0.1:11434") && script.contains("35.235.240.0/20"));
        assert!(script.contains(s(&row, "secret")) && !script.contains("@IMAGE@"));
        let vm = json!({"id":"123","labels":{"llmd-vm":row["id"]}});
        assert!(owned(&row, &vm));
        assert!(!owned(&row, &json!({"id":"123","labels":{}})));
        row["uid"] = json!("456");
        assert!(!owned(&row, &vm));
    }
    #[test]
    fn provider_tracks_lifecycle_and_stale_checks_cannot_override_actions() {
        let (db, row) = fixture();
        let id = s(&row, "id");
        db.exec("UPDATE vm_models SET uid='123'", []).unwrap();
        let confirm = || Confirm {
            name: "llm-test".into(),
            confirm: true,
        };
        let enabled = || {
            db.query_one(
                "SELECT enabled FROM providers WHERE id=?",
                [format!("gcp-vm-{id}")],
            )
            .unwrap()
            .map(|r| r["enabled"].clone())
        };
        assert_eq!(enabled(), None);
        progress(&db, &row, "watch", "ready", "", 0.0).unwrap();
        let ready = lookup(&db, id).unwrap();
        assert_eq!(enabled(), Some(json!(1)));
        assert!(
            queue_action(
                &db,
                &ready,
                "delete",
                Confirm {
                    name: "wrong".into(),
                    confirm: true
                }
            )
            .is_err()
        );
        queue_action(&db, &ready, "stop", confirm()).unwrap();
        progress(&db, &ready, "watch", "ready", "", 0.0).unwrap();
        assert_eq!(lookup(&db, id).unwrap()["status"], "stopping");
        assert_eq!(enabled(), Some(json!(0)));
        progress(&db, &lookup(&db, id).unwrap(), "watch", "stopped", "", 0.0).unwrap();
        queue_action(&db, &lookup(&db, id).unwrap(), "start", confirm()).unwrap();
        progress(&db, &lookup(&db, id).unwrap(), "watch", "ready", "", 0.0).unwrap();
        assert_eq!(enabled(), Some(json!(1)));
        queue_action(&db, &lookup(&db, id).unwrap(), "delete", confirm()).unwrap();
        assert_eq!(enabled(), Some(json!(0)));
        db.exec("DELETE FROM vm_models WHERE id=? AND action='delete'", [id])
            .unwrap();
        assert_eq!(enabled(), None);
    }
    #[tokio::test]
    async fn inference_uses_only_loopback_with_dedicated_authorization() {
        use axum::{Router, http::HeaderMap, routing::post};
        let (_, row) = fixture();
        let key = format!("Bearer {}", s(&row, "secret"));
        let app = Router::new().route(
            "/v1/chat/completions",
            post(move |headers: HeaderMap| async move {
                assert_eq!(headers["authorization"], key);
                "inference-ok"
            }),
        );
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = socket.local_addr().unwrap().port();
        let handle = tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
        let reply = local_request(port, &row, reqwest::Method::POST, "/chat/completions")
            .unwrap()
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert_eq!(reply, "inference-ok");
        handle.abort();
    }
}
