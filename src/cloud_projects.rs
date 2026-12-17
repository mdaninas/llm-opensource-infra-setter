//! Project discovery and explicit activation of the APIs used by the web deploy flow.

use crate::{ApiResult, AppError, Shared, bad, cloud_auth};
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use reqwest::{RequestBuilder, Url};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Duration};

const RESOURCE: &str = "https://cloudresourcemanager.googleapis.com";
const USAGE: &str = "https://serviceusage.googleapis.com/v1";
const RUN: &str = "run.googleapis.com";
const IAM: &str = "iamcredentials.googleapis.com";

type Reply = ApiResult<Json<Value>>;

pub fn valid_project(s: &str) -> bool {
    (6..=30).contains(&s.len())
        && s.as_bytes()[0].is_ascii_lowercase()
        && !s.ends_with('-')
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

pub fn valid_number(s: &str) -> bool {
    !s.is_empty() && s.len() <= 20 && s.bytes().all(|c| c.is_ascii_digit())
}

pub fn default_invoker(number: &str) -> String {
    format!("{number}-compute@developer.gserviceaccount.com")
}

pub fn configured_invoker() -> Result<Option<String>, String> {
    let Some(email) = std::env::var("CLOUD_RUN_INVOKER_SERVICE_ACCOUNT")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
    else {
        return Ok(None);
    };
    let Some((name, domain)) = email.split_once('@') else {
        return Err("Email service account invoker tidak valid.".into());
    };
    if name.is_empty()
        || email.len() > 254
        || !email.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'.' | b'@')
        })
        || domain.contains('@')
        || !(domain.ends_with(".gserviceaccount.com") || domain == "gserviceaccount.com")
    {
        return Err("Email service account invoker tidak valid.".into());
    }
    Ok(Some(email))
}

pub async fn google_json(request: RequestBuilder, access: &str) -> ApiResult<Value> {
    let response = request
        .bearer_auth(access)
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|_| {
            AppError(
                StatusCode::BAD_GATEWAY,
                "Gagal menghubungi Google Cloud.".into(),
            )
        })?;
    let status = response.status();
    let body: Value = response.json().await.unwrap_or(Value::Null);
    if status.is_success() && body.is_object() {
        return Ok(body);
    }
    let message = body["error"]["message"]
        .as_str()
        .unwrap_or("Respons Google Cloud tidak valid.");
    // A Google 401 is not an expired dashboard cookie.
    let code = if status == StatusCode::UNAUTHORIZED {
        StatusCode::FORBIDDEN
    } else if status.is_client_error() {
        status
    } else {
        StatusCode::BAD_GATEWAY
    };
    Err(AppError(
        code,
        format!(
            "Google Cloud ({}): {}",
            status.as_u16(),
            message.chars().take(500).collect::<String>()
        ),
    ))
}

async fn credentials(st: &Shared) -> ApiResult<(String, bool)> {
    cloud_auth::control_credentials(st)
        .await
        .map_err(|e| AppError(StatusCode::SERVICE_UNAVAILABLE, e))
}

fn check_project(project: &str) -> ApiResult<()> {
    if valid_project(project) {
        Ok(())
    } else {
        Err(bad("Project ID Google Cloud tidak valid."))
    }
}

pub async fn project_number(
    st: &Shared,
    project: &str,
    access: &str,
    metadata: bool,
) -> ApiResult<String> {
    check_project(project)?;
    if metadata
        && let Some(home) = st.cloud_auth.home_project().await
        && home.id == project
        && let Some(number) = home.number
    {
        return Ok(number);
    }
    let data = google_json(
        st.http.get(format!("{RESOURCE}/v1/projects/{project}")),
        access,
    )
    .await?;
    data["projectNumber"]
        .as_str()
        .filter(|s| valid_number(s))
        .map(str::to_owned)
        .ok_or_else(|| {
            AppError(
                StatusCode::BAD_GATEWAY,
                "Nomor project tidak ditemukan pada respons Google.".into(),
            )
        })
}

fn collect_projects(projects: &mut BTreeMap<String, Value>, data: &Value) {
    for p in data["projects"].as_array().into_iter().flatten() {
        let Some(id) = p["projectId"].as_str().filter(|s| valid_project(s)) else {
            continue;
        };
        let Some(number) = p["name"]
            .as_str()
            .and_then(|s| s.strip_prefix("projects/"))
            .filter(|s| valid_number(s))
        else {
            continue;
        };
        if p["state"] == "ACTIVE" {
            projects.insert(
                id.into(),
                json!({"id":id,"number":number,"name":p["displayName"].as_str().unwrap_or(id)}),
            );
        }
    }
}

pub async fn list(State(st): State<Shared>) -> Reply {
    let (access, oauth) = credentials(&st).await?;
    let mut projects = BTreeMap::new();
    if !oauth && let Some(home) = st.cloud_auth.home_project().await {
        projects.insert(
            home.id.clone(),
            json!({"id":home.id,"name":home.id,"number":home.number}),
        );
    }
    let mut page = String::new();
    let mut seen = std::collections::HashSet::new();
    let mut message = String::new();
    loop {
        let mut url = Url::parse(&format!("{RESOURCE}/v3/projects:search")).unwrap();
        url.query_pairs_mut()
            .append_pair("query", "state:ACTIVE")
            .append_pair("pageSize", "500");
        if !page.is_empty() {
            url.query_pairs_mut().append_pair("pageToken", &page);
        }
        match google_json(st.http.get(url), &access).await {
            Ok(data) => {
                collect_projects(&mut projects, &data);
                page = data["nextPageToken"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
                if page.is_empty() {
                    break;
                }
                if !seen.insert(page.clone()) {
                    return Err(AppError(
                        StatusCode::BAD_GATEWAY,
                        "Paginasi project Google Cloud tidak valid.".into(),
                    ));
                }
            }
            Err(e) if !projects.is_empty() => {
                message = e.1;
                break;
            }
            Err(e) => return Err(e),
        }
    }
    Ok(Json(
        json!({"projects":projects.into_values().collect::<Vec<_>>(),"message":message}),
    ))
}

async fn service_enabled(
    st: &Shared,
    number: &str,
    service: &str,
    access: &str,
) -> ApiResult<bool> {
    let data = google_json(
        st.http
            .get(format!("{USAGE}/projects/{number}/services/{service}"))
            .header("x-goog-user-project", number),
        access,
    )
    .await?;
    match data["state"].as_str() {
        Some("ENABLED") => Ok(true),
        Some("DISABLED") => Ok(false),
        _ => Err(AppError(
            StatusCode::BAD_GATEWAY,
            "Status API Google Cloud tidak dikenali.".into(),
        )),
    }
}

async fn inspect(st: &Shared, project: &str, number: &str, access: &str, oauth: bool) -> Value {
    let mut notes = Vec::new();
    let billing = google_json(
        st.http.get(format!(
            "https://cloudbilling.googleapis.com/v1/projects/{project}/billingInfo"
        )),
        access,
    );
    let run = service_enabled(st, number, RUN, access);
    let iam = async {
        if oauth {
            service_enabled(st, number, IAM, access).await.map(Some)
        } else {
            Ok(None)
        }
    };
    let (billing, run, iam) = tokio::join!(billing, run, iam);
    let billing = billing.ok().and_then(|r| r["billingEnabled"].as_bool());
    let run = run.map_err(|e| notes.push(e.1)).ok();
    let iam = iam.map_err(|e| notes.push(e.1)).ok().flatten();
    if billing == Some(false) {
        notes.push("Hubungkan akun billing yang aktif ke project ini.".into());
    }
    let invoker = if oauth {
        match configured_invoker() {
            Ok(invoker) => Some(invoker.unwrap_or_else(|| default_invoker(number))),
            Err(e) => {
                notes.push(e);
                None
            }
        }
    } else {
        None
    };
    json!({"run_enabled":run,"iam_enabled":iam,"billing_enabled":billing,"invoker":invoker,
        "ready":run==Some(true) && (!oauth || iam==Some(true)) && billing!=Some(false),
        "message":notes.join(" ")})
}

pub async fn setup(State(st): State<Shared>, Path(project): Path<String>) -> Reply {
    check_project(&project)?;
    let (access, oauth) = credentials(&st).await?;
    let number = project_number(&st, &project, &access, !oauth).await?;
    Ok(Json(inspect(&st, &project, &number, &access, oauth).await))
}

#[derive(Deserialize)]
pub struct Enable {
    confirm: bool,
}

async fn activate_services(
    http: &reqwest::Client,
    root: &str,
    number: &str,
    access: &str,
    apis: &[&str],
) -> ApiResult<bool> {
    let base = format!("{root}/projects/{number}/services");
    let request = match apis {
        [] => return Ok(true),
        [service] => http.post(format!("{base}/{service}:enable")).body(""),
        _ => http.post(format!("{base}:batchEnable")).json(&json!({"serviceIds":apis})),
    };
    let mut op = google_json(request.header("x-goog-user-project", number), access)
        .await
        .map_err(|mut err| {
            if err.0 == StatusCode::FORBIDDEN {
                err.1.push_str(" Periksa izin serviceusage.services.enable pada project ini.");
            }
            err
        })?;
    // Google can accept the POST but report failure later. Check the operation
    // briefly, then let the dashboard keep checking service state without re-POSTing.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(error) = op.get("error").filter(|v| v.is_object()) {
            return Err(bad(error["message"].as_str().unwrap_or("Aktivasi API gagal.")));
        }
        if op["done"] == true {
            return Ok(true);
        }
        let Some(id) = op["name"]
            .as_str()
            .and_then(|s| s.strip_prefix("operations/"))
            .filter(|s| !matches!(*s, "" | "." | "..")
                && s.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.')))
        else {
            return Ok(false);
        };
        let poll = async {
            tokio::time::sleep(Duration::from_secs(1)).await;
            google_json(
                http.get(format!("{root}/operations/{id}"))
                    .header("x-goog-user-project", number),
                access,
            ).await
        };
        match tokio::time::timeout_at(deadline, poll).await {
            Ok(Ok(status)) => op = status,
            _ => return Ok(false),
        }
    }
}

pub async fn enable(
    State(st): State<Shared>,
    Path(project): Path<String>,
    Json(input): Json<Enable>,
) -> Reply {
    check_project(&project)?;
    if !input.confirm {
        return Err(bad("Konfirmasikan aktivasi API pada project yang dipilih."));
    }
    let (access, oauth) = credentials(&st).await?;
    let number = project_number(&st, &project, &access, !oauth).await?;
    let mut info = inspect(&st, &project, &number, &access, oauth).await;
    let mut apis = Vec::new();
    if info["run_enabled"] != true {
        apis.push(RUN);
    }
    if oauth && info["iam_enabled"] != true {
        apis.push(IAM);
    }
    if apis.is_empty() {
        info["pending"] = json!(false);
        return Ok(Json(info));
    }
    if activate_services(&st.http, USAGE, &number, &access, &apis).await? {
        info = inspect(&st, &project, &number, &access, oauth).await;
    }
    info["pending"] = json!(info["run_enabled"] != true || (oauth && info["iam_enabled"] != true));
    info["message"] = if info["pending"] == true {
        json!("Permintaan aktivasi API diterima Google Cloud.")
    } else {
        info["message"].clone()
    };
    Ok(Json(info))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn activation_uses_single_or_batch_and_reports_operation_failures() {
        use axum::{Router, http::HeaderMap, routing::{get, post}};
        let server = Router::new()
            .route("/projects/123/services/run.googleapis.com:enable", post(
                |headers: HeaderMap, body: String| async move {
                    assert!(body.is_empty());
                    assert_eq!(headers["authorization"], "Bearer mock");
                    assert_eq!(headers["x-goog-user-project"], "123");
                    Json(json!({"name":"operations/acf.p2-enable-1"}))
                },
            ))
            .route("/operations/acf.p2-enable-1", get(|| async {
                Json(json!({"done":true,"error":{"message":"Activation denied"}}))
            }))
            .route("/projects/123/services:batchEnable", post(
                |Json(body): Json<Value>| async move {
                    assert_eq!(body, json!({"serviceIds":[RUN,IAM]}));
                    Json(json!({"done":true}))
                },
            ));
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let root = format!("http://{}", socket.local_addr().unwrap());
        let handle = tokio::spawn(async move { axum::serve(socket, server).await.unwrap() });
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let err = activate_services(&http, &root, "123", "mock", &[RUN]).await.unwrap_err();
        assert_eq!(err.1, "Activation denied");
        assert!(activate_services(&http, &root, "123", "mock", &[RUN, IAM]).await.unwrap());
        handle.abort();
    }

    #[tokio::test]
    async fn google_auth_failure_preserves_dashboard_session() {
        use axum::{Router, routing::get};
        let server = Router::new().route(
            "/test",
            get(|| async {
                (
                    StatusCode::UNAUTHORIZED,
                    Json(json!({"error":{"message":"Invalid credentials"}})),
                )
            }),
        );
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = socket.local_addr().unwrap();
        let handle = tokio::spawn(async move { axum::serve(socket, server).await.unwrap() });
        let request = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .get(format!("http://{addr}/test"));
        let err = google_json(request, "test-access-token").await.unwrap_err();
        handle.abort();
        assert_eq!(err.0, StatusCode::FORBIDDEN);
        assert!(err.1.contains("401") && err.1.contains("Invalid credentials"));
        assert!(!err.1.contains("test-access-token"));
    }
    #[test]
    fn project_picker_uses_active_projects_with_google_ids() {
        let mut rows = BTreeMap::new();
        let data = json!({"projects":[{"projectId":"my-proj","name":"projects/123","displayName":"Contoh","state":"ACTIVE"},
            {"projectId":"old-proj","name":"projects/345","state":"DELETE_REQUESTED"},
            {"projectId":"../invalid","name":"projects/42","state":"ACTIVE"}]});
        collect_projects(&mut rows, &data);
        collect_projects(&mut rows, &data);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows["my-proj"]["number"], "123");
        assert!(!valid_project("123456"));
        assert!(!valid_number("1/other"));
    }
}
