//! Hub credentials stay on the dashboard. Only file-scoped download links and
//! small files from the selected revision may cross the private VM tunnel.
use crate::{ApiResult, Shared, bad, cloud_oauth, providers};
use axum::{Json, extract::State};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use reqwest::{Client, Response, StatusCode, Url, header::LOCATION};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::Duration;

const HUB: &str = "https://huggingface.co";
const SECRET: &str = "hf_hub_read_token_v1";
const DENIED: &str =
    "Akses unduh belum disetujui atau token tidak memiliki izin baca model gated ini.";
const INVALID: &str = "Token Hugging Face tidak valid atau sudah dicabut.";
const NETWORK: &str = "Hugging Face tidak dapat dihubungi. Coba lagi.";

#[derive(Deserialize)]
pub struct Login {
    token: String,
}

fn token(st: &Shared) -> ApiResult<(String, bool)> {
    if let Some(bytes) = cloud_oauth::read_secret(st, SECRET)
        .map_err(|_| bad("Ganti token Hub. Kunci dashboard berubah."))?
    {
        return Ok((String::from_utf8(bytes).map_err(|_| bad(INVALID))?, true));
    }
    let key = providers::get(st, "huggingface")?
        .filter(|p| {
            p.builtin
                && p.enabled
                && p.base_url.trim_end_matches('/') == "https://router.huggingface.co/v1"
        })
        .map(|p| p.resolve_key())
        .unwrap_or_default();
    Ok((key, false))
}

async fn whoami(http: &Client, hub: &str, key: &str) -> ApiResult<String> {
    if !key.starts_with("hf_")
        || !(10..=256).contains(&key.len())
        || !key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
    {
        return Err(bad(INVALID));
    }
    let res = http
        .get(format!("{hub}/api/whoami-v2"))
        .bearer_auth(key)
        .timeout(Duration::from_secs(12))
        .send()
        .await
        .map_err(|_| bad(NETWORK))?;
    if !res.status().is_success() {
        return Err(bad(
            if matches!(
                res.status(),
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
            ) {
                INVALID
            } else {
                NETWORK
            },
        ));
    }
    let body: Value = res.json().await.map_err(|_| bad(NETWORK))?;
    body["name"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(String::from)
        .ok_or_else(|| bad(INVALID))
}

pub async fn connect(State(st): State<Shared>, Json(login): Json<Login>) -> ApiResult<Json<Value>> {
    let key = login.token.trim();
    let name = whoami(&st.http, HUB, key).await?;
    cloud_oauth::save_secret(&st, SECRET, key.as_bytes().to_vec())?;
    Ok(Json(json!({"account":name})))
}

pub async fn disconnect(State(st): State<Shared>) -> ApiResult<Json<Value>> {
    st.db.exec("DELETE FROM settings WHERE key=?", [SECRET])?;
    Ok(Json(json!({"removed":true})))
}

#[derive(Serialize, Default)]
pub struct Access {
    pub allowed: bool,
    pub message: String,
    account: String,
    saved: bool,
}

fn cdn(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url
            .host_str()
            .is_some_and(|h| h.ends_with(".hf.co") || h.ends_with(".huggingface.co"))
}

async fn resolve_file(
    http: &Client,
    hub: &str,
    key: &str,
    path: &str,
    probe: bool,
) -> ApiResult<Response> {
    let mut url = format!("{hub}/{path}");
    for _ in 0..3 {
        let req = if probe {
            http.head(&url)
        } else {
            http.get(&url)
        };
        let res = req
            .bearer_auth(key)
            .timeout(Duration::from_secs(30))
            .send()
            .await
            .map_err(|_| bad(NETWORK))?;
        match res.status() {
            StatusCode::OK => return Ok(res),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => return Err(bad(DENIED)),
            StatusCode::FOUND | StatusCode::TEMPORARY_REDIRECT | StatusCode::SEE_OTHER => {
                let location = res
                    .headers()
                    .get(LOCATION)
                    .and_then(|h| h.to_str().ok())
                    .unwrap_or_default();
                if location.starts_with("/api/resolve-cache/models/") {
                    url = format!("{hub}{location}");
                    continue;
                }
                if Url::parse(location).is_ok_and(|u| cdn(&u)) {
                    // Do not follow CDN redirects with a bearer credential.
                    return Ok(res);
                }
                return Err(bad("Tujuan unduhan Hugging Face tidak dikenal."));
            }
            _ => {
                return Err(bad(format!(
                    "Gagal membaca file model (HTTP {}).",
                    res.status().as_u16()
                )));
            }
        }
    }
    Err(bad("Terlalu banyak pengalihan unduhan model."))
}

pub async fn access(st: &Shared, repo: &str, revision: &str, weight: &str) -> Access {
    let mut info = Access::default();
    let result: ApiResult<()> = async {
        let (key, saved) = token(st)?;
        info.saved = saved;
        if key.is_empty() {
            return Err(bad(
                "Hubungkan akun Hugging Face yang sudah mendapat akses ke model ini.",
            ));
        }
        info.account = whoami(&st.http, HUB, &key).await?;
        resolve_file(
            &st.http,
            HUB,
            &key,
            &format!("{repo}/resolve/{revision}/{weight}"),
            true,
        )
        .await?;
        Ok(())
    }
    .await;
    match result {
        Ok(()) => {
            info.allowed = true;
            info.message = "Izin unduh terverifikasi.".into();
        }
        Err(e) => info.message = e.1,
    }
    info
}

/// Search public conversions of one Hub model without sending a user's token.
pub async fn quantizations(http: &Client, base: &str) -> ApiResult<Vec<Value>> {
    let mut url = Url::parse(&format!("{HUB}/api/models")).unwrap();
    url.query_pairs_mut()
        .append_pair("filter", &format!("base_model:quantized:{base}"))
        .append_pair("filter", "gguf")
        .append_pair("sort", "downloads")
        .append_pair("direction", "-1")
        .append_pair("limit", "40");
    let res = http
        .get(url)
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .map_err(|_| bad(NETWORK))?;
    if !res.status().is_success() {
        return Err(bad(format!(
            "Pencarian GGUF gagal (HTTP {}). Coba lagi.",
            res.status().as_u16()
        )));
    }
    let data = limited(res, 2_000_000).await?;
    serde_json::from_slice(&data).map_err(|_| bad("Hasil pencarian GGUF tidak valid."))
}

pub async fn metadata(st: &Shared, repo: &str, revision: Option<&str>) -> ApiResult<Value> {
    let suffix = revision
        .map(|r| format!("/revision/{r}"))
        .unwrap_or_default();
    let mut req = st
        .http
        .get(format!("{HUB}/api/models/{repo}{suffix}?blobs=true"));
    if let Ok((key, _)) = token(st)
        && !key.is_empty()
    {
        req = req.bearer_auth(key);
    }
    let mut res = req
        .timeout(Duration::from_secs(18))
        .send()
        .await
        .map_err(|_| bad(NETWORK))?;
    // An expired saved token must not break public models.
    if revision.is_none()
        && matches!(
            res.status(),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
        )
    {
        res = st
            .http
            .get(format!("{HUB}/api/models/{repo}?blobs=true"))
            .timeout(Duration::from_secs(18))
            .send()
            .await
            .map_err(|_| bad(NETWORK))?;
    }
    if !res.status().is_success() {
        return Err(bad(format!(
            "Hugging Face HTTP {}. Periksa link dan akses model.",
            res.status().as_u16()
        )));
    }
    let data = limited(res, 4_000_000).await?;
    serde_json::from_slice(&data).map_err(|_| bad("Metadata model tidak valid."))
}

async fn limited(mut res: Response, limit: usize) -> ApiResult<Vec<u8>> {
    let mut bytes = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(|_| bad(NETWORK))? {
        if bytes.len() + chunk.len() > limit {
            return Err(bad("Berkas Hub terlalu besar untuk ditransfer langsung."));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn selected(name: &str, gguf: Option<&str>, projector: Option<&str>) -> bool {
    if name.is_empty()
        || name.len() > 200
        || name.contains("..")
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    {
        return false;
    }
    match gguf {
        Some(file) => name == file || projector == Some(name),
        None => {
            (name.starts_with("model") && name.ends_with(".safetensors"))
                || [".json", ".model", ".txt", ".jinja", ".tiktoken"]
                    .iter()
                    .any(|ext| name.ends_with(ext))
        }
    }
}

// This value is sent exactly once to the VM, never returned by an API or persisted.
pub async fn manifest(
    st: &Shared,
    model: &str,
    revision: &str,
    projector: Option<&str>,
) -> ApiResult<Value> {
    let (repo, gguf) = match model.strip_prefix("hf.co/").and_then(|v| v.split_once(':')) {
        Some((repo, file)) => (repo, Some(file)),
        None => (model, None),
    };
    let (key, _) = token(st)?;
    if key.is_empty() {
        return Err(bad(DENIED));
    }
    let data = metadata(st, repo, Some(revision)).await?;
    build_manifest(
        &st.http,
        HUB,
        &key,
        repo,
        revision,
        (gguf, projector),
        &data,
    )
    .await
}

async fn build_manifest(
    http: &Client,
    hub: &str,
    key: &str,
    repo: &str,
    revision: &str,
    (gguf, projector): (Option<&str>, Option<&str>),
    data: &Value,
) -> ApiResult<Value> {
    if data["sha"] != revision || data["private"] == true {
        return Err(bad("Revisi model tidak tersedia."));
    }
    if gguf.is_some_and(|name| !crate::vm_plan::valid_gguf(name))
        || projector.is_some_and(|name| gguf.is_none() || !crate::vm_plan::valid_projector(name))
    {
        return Err(bad("Nama file GGUF atau proyektor gambar tidak valid."));
    }
    let siblings = data["siblings"]
        .as_array()
        .ok_or_else(|| bad("Daftar file model kosong."))?;
    // Verify the exact pair before obtaining any signed download links.
    for required in [gguf, projector].into_iter().flatten() {
        if siblings
            .iter()
            .filter(|item| item["rfilename"] == required)
            .count()
            != 1
        {
            return Err(bad(
                "Periksa revisi model. File GGUF atau proyektor gambar hilang atau tercantum lebih dari sekali.",
            ));
        }
    }
    let mut files = Vec::new();
    let mut remaining = 32 * 1024 * 1024usize;
    let mut has_weights = false;
    for item in siblings {
        let name = item["rfilename"].as_str().unwrap_or_default();
        if !selected(name, gguf, projector) {
            continue;
        }
        if files.len() >= 128 {
            return Err(bad("Terlalu banyak file model."));
        }
        let size = item["size"]
            .as_u64()
            .filter(|&size| gguf.is_none() || size > 0)
            .ok_or_else(|| bad("Ukuran file model tidak tersedia."))?;
        let weight = gguf.is_some() || name.ends_with(".safetensors");
        has_weights |= weight;
        let res = resolve_file(
            http,
            hub,
            key,
            &format!("{repo}/resolve/{revision}/{name}"),
            false,
        )
        .await?;
        let mut file = json!({"name":name,"size":size,"sha256":item["lfs"]["sha256"]});
        if res.status().is_redirection() {
            let link = res.headers()[LOCATION].to_str().map_err(|_| bad(NETWORK))?;
            if link.contains(key) {
                return Err(bad("Tautan unduh tidak valid."));
            }
            file["url"] = json!(link);
        } else {
            let bytes = limited(res, remaining).await?;
            remaining -= bytes.len();
            file["data"] = json!(STANDARD.encode(bytes));
        }
        files.push(file);
    }
    if !has_weights {
        return Err(bad("Bobot model tidak tersedia."));
    }
    Ok(json!({"revision":revision,"files":files}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, http::HeaderMap, response::Redirect, routing::get};
    const KEY: &str = "hf_only_for_testing";

    async fn test_hub() -> (Client, String, tokio::task::JoinHandle<()>) {
        let app = Router::new()
            .route(
                "/api/whoami-v2",
                get(|h: HeaderMap| async move {
                    assert_eq!(h["authorization"], format!("Bearer {KEY}"));
                    Json(json!({"name":"test-user","extra":KEY}))
                }),
            )
            .route(
                "/org/model/resolve/pin/{file}",
                get(|h: HeaderMap| async move {
                    assert_eq!(h["authorization"], format!("Bearer {KEY}"));
                    Redirect::temporary("https://us.aws.cdn.hf.co/test?signature=temporary")
                }),
            )
            .route(
                "/org/model/resolve/pin/config.json",
                get(|| async {
                    Redirect::temporary("/api/resolve-cache/models/org/model/pin/config.json")
                }),
            )
            .route(
                "/api/resolve-cache/models/org/model/pin/config.json",
                get(|h: HeaderMap| async move {
                    assert_eq!(h["authorization"], format!("Bearer {KEY}"));
                    "{}"
                }),
            )
            .route("/gated", get(|| async { (StatusCode::FORBIDDEN, KEY) }))
            .route(
                "/bad",
                get(|| async { Redirect::temporary("https://hf.co.invalid/model") }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let hub = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let http = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        (http, hub, task)
    }

    #[tokio::test]
    async fn gated_gguf_requires_the_exact_weight_and_optional_projector() {
        let (http, hub, task) = test_hub().await;
        let weight = "gemma-4-E4B-it-Q4_K_M.gguf";
        let projector = "mmproj-F16.gguf";
        let pair = (Some(weight), Some(projector));
        let mut data = json!({"sha":"pin","siblings":[
            {"rfilename":weight,"size":4977171584u64},
            {"rfilename":"mmproj-BF16.gguf","size":991552320},
            {"rfilename":projector,"size":990372672,"lfs":{"sha256":"digest"}},
            {"rfilename":"model-Q8.gguf","size":42},
            {"rfilename":"config.json","size":2},
            {"rfilename":"../mmproj-F16.gguf","size":1}
        ]});
        let files = build_manifest(&http, &hub, KEY, "org/model", "pin", pair, &data)
            .await
            .unwrap();
        assert_eq!(files["files"].as_array().unwrap().len(), 2);
        assert_eq!(files["files"][0]["name"], weight);
        assert_eq!(files["files"][1]["name"], projector);
        assert_eq!(files["files"][1]["sha256"], "digest");
        assert!(!files.to_string().contains(KEY));

        let text = build_manifest(
            &http,
            &hub,
            KEY,
            "org/model",
            "pin",
            (Some(weight), None),
            &data,
        )
        .await
        .unwrap();
        assert_eq!(text["files"].as_array().unwrap().len(), 1);
        assert_eq!(text["files"][0], files["files"][0]);
        for invalid in [
            (None, Some(projector)),
            (Some("missing.gguf"), Some(projector)),
            (Some(weight), Some("mmproj-F32.gguf")),
            (Some(weight), Some("../mmproj-F16.gguf")),
            (Some(weight), Some("model-Q8.gguf")),
        ] {
            assert!(
                build_manifest(&http, &hub, KEY, "org/model", "pin", invalid, &data)
                    .await
                    .is_err()
            );
        }
        data["siblings"][1]["rfilename"] = json!(projector);
        assert!(
            build_manifest(&http, &hub, KEY, "org/model", "pin", pair, &data)
                .await
                .is_err()
        );
        task.abort();
    }

    #[tokio::test]
    async fn gated_files_are_scoped_to_one_revision_without_bearer_forwarding() {
        let (http, hub, task) = test_hub().await;
        assert_eq!(whoami(&http, &hub, KEY).await.unwrap(), "test-user");
        assert!(whoami(&http, &hub, "bad").await.is_err());
        for path in ["gated", "bad"] {
            let e = resolve_file(&http, &hub, KEY, path, true)
                .await
                .unwrap_err();
            assert!(!e.1.contains(KEY));
        }
        assert!(
            resolve_file(
                &http,
                &hub,
                KEY,
                "org/model/resolve/pin/model.safetensors",
                true
            )
            .await
            .is_ok()
        );
        let data = json!({"sha":"pin","siblings":[
            {"rfilename":"model.safetensors","size":12000000000u64},
            {"rfilename":"config.json","size":2},{"rfilename":"bad.py","size":1},
            {"rfilename":"../other.json","size":1},{"rfilename":"original/params.json","size":1}]});
        let value = build_manifest(&http, &hub, KEY, "org/model", "pin", (None, None), &data)
            .await
            .unwrap();
        assert_eq!(value["files"].as_array().unwrap().len(), 2);
        assert_eq!(value["files"][1]["data"], "e30=");
        assert!(value["files"][0]["url"].is_string());
        assert!(!value.to_string().contains(KEY));
        assert!(
            build_manifest(&http, &hub, KEY, "org/model", "other", (None, None), &data)
                .await
                .is_err()
        );
        assert!(!selected("other.gguf", Some("model.gguf"), None));
        task.abort();
    }
}
