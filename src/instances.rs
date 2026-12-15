//! Read-only inventory, separate from power controls on the dashboard host.
use crate::{ApiResult, AppError, Shared, bad, cloud_auth, cloud_projects};
use axum::{
    Json,
    extract::{Query, State},
    http::StatusCode,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::HashSet, process::Stdio, time::Duration};

#[derive(Deserialize)]
pub struct Inventory {
    project: Option<String>,
}

/// Cloud Shell keeps its own gcloud login, which the dashboard uses instead of OAuth.
pub fn in_cloud_shell() -> bool {
    std::env::var("CLOUD_SHELL").as_deref() == Ok("true") || shell_project().is_some()
}

pub fn shell_project() -> Option<String> {
    // Older Cloud Shell launchers pass through Google's standard environment only.
    std::env::var("LLM_CLOUDSHELL_PROJECT")
        .ok()
        .filter(|p| cloud_projects::valid_project(p))
        .or_else(|| {
            if std::env::var("CLOUD_SHELL").as_deref() != Ok("true") {
                return None;
            }
            std::env::var("GOOGLE_CLOUD_PROJECT")
                .ok()
                .filter(|p| cloud_projects::valid_project(p))
        })
}

fn invalid() -> AppError {
    AppError(
        StatusCode::BAD_GATEWAY,
        "Respons daftar VM tidak lengkap. Coba segarkan.".into(),
    )
}

fn summarize(vm: &Value) -> ApiResult<Value> {
    let last = |key: &str| {
        vm[key]
            .as_str()
            .and_then(|s| s.rsplit('/').next())
            .filter(|s| !s.is_empty())
            .ok_or_else(invalid)
    };
    Ok(json!({
        "name": last("name")?, "zone": last("zone")?,
        "machine": last("machineType")?, "status": last("status")?,
        "created": vm["creationTimestamp"].as_str()
    }))
}

async fn from_shell(project: &str) -> ApiResult<Vec<Value>> {
    // Project selection comes from the Cloud Shell environment.
    let mut cmd = tokio::process::Command::new("gcloud");
    cmd.args([
        "compute",
        "instances",
        "list",
        "--quiet",
        "--project",
        project,
        "--format=json(name,zone,machineType,status,creationTimestamp)",
    ])
    .env("CLOUDSDK_CORE_DISABLE_PROMPTS", "1")
    .kill_on_drop(true)
    .stdin(Stdio::null());
    let output = tokio::time::timeout(Duration::from_secs(25), cmd.output())
        .await
        .map_err(|_| {
            AppError(
                StatusCode::GATEWAY_TIMEOUT,
                "Cloud Shell tidak merespons. Coba segarkan.".into(),
            )
        })?
        .map_err(|_| {
            AppError(
                StatusCode::SERVICE_UNAVAILABLE,
                "gcloud tidak tersedia di server.".into(),
            )
        })?;
    if !output.status.success() {
        return Err(AppError(
            StatusCode::FORBIDDEN,
            format!(
                "Tidak dapat membaca VM di {project}. Periksa otorisasi Cloud Shell, Compute Engine API, dan izin compute.instances.list."
            ),
        ));
    }
    let rows: Vec<Value> = serde_json::from_slice(&output.stdout).map_err(|_| invalid())?;
    rows.iter().map(summarize).collect()
}

async fn from_compute(st: &Shared, project: &str) -> ApiResult<Vec<Value>> {
    let access = cloud_auth::access_token(st)
        .await
        .map_err(|e| AppError(StatusCode::SERVICE_UNAVAILABLE, e))?;
    let mut url = reqwest::Url::parse(&format!(
        "https://compute.googleapis.com/compute/v1/projects/{project}/aggregated/instances"
    ))
    .map_err(|_| invalid())?;
    let mut seen = HashSet::new();
    let mut rows = Vec::new();
    let mut page = String::new();
    loop {
        url.query_pairs_mut().clear().append_pair(
            "fields",
            "nextPageToken,items/*/instances(name,zone,machineType,status,creationTimestamp)",
        );
        if !page.is_empty() {
            url.query_pairs_mut().append_pair("pageToken", &page);
        }
        let body = cloud_projects::google_json(st.http.get(url.clone()), &access).await?;
        if let Some(zones) = body["items"].as_object() {
            for zone in zones.values() {
                if let Some(instances) = zone["instances"].as_array() {
                    for vm in instances {
                        rows.push(summarize(vm)?);
                    }
                }
            }
        }
        page = body["nextPageToken"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        if page.is_empty() {
            return Ok(rows);
        }
        if !seen.insert(page.clone()) {
            return Err(invalid());
        }
    }
}

pub async fn list(
    State(st): State<Shared>,
    Query(query): Query<Inventory>,
) -> ApiResult<Json<Value>> {
    if let Some(ref p) = query.project {
        if !cloud_projects::valid_project(p) {
            return Err(bad("Project ID Google Cloud tidak valid."));
        }
    }
    let (project, source, mut instances) = if let Some(project) = shell_project() {
        if !st.cfg.auth_enabled() {
            return Err(bad(
                "Aktifkan login dashboard untuk membaca VM Cloud Shell.",
            ));
        }
        let rows = from_shell(&project).await?;
        (project, "shell", rows)
    } else {
        let project = match query.project {
            Some(p) => p,
            None => match st.cloud_auth.home_project().await {
                Some(home) => home.id,
                None => {
                    return Ok(Json(
                        json!({"source":"select","project":null,"instances":[]}),
                    ));
                }
            },
        };
        let rows = from_compute(&st, &project).await?;
        (project, "compute", rows)
    };
    instances.sort_by(|a, b| b["created"].as_str().cmp(&a["created"].as_str()));
    Ok(Json(
        json!({"project":project,"source":source,"instances":instances}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_returns_inventory_fields() {
        let vm = json!({"name":"demo","zone":"zones/asia-southeast2-a",
            "machineType":"machineTypes/e2-medium","status":"TERMINATED",
            "metadata":{"items":["private"]},"networkInterfaces":[{"networkIP":"private"}]});
        assert_eq!(
            summarize(&vm).unwrap(),
            json!({"name":"demo", "zone":"asia-southeast2-a",
            "machine":"e2-medium", "status":"TERMINATED", "created":null})
        );
        assert!(summarize(&json!({})).is_err());
    }
}
