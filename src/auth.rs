//! Login satu password + cookie sesi bertanda tangan HMAC-SHA256.

use crate::{AppError, Shared};
use axum::{
    extract::{Request, State},
    http::{HeaderMap, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use std::{net::SocketAddr, time::{Duration, Instant}};

pub const COOKIE_NAME: &str = "llmdash_session";
const FAIL_WINDOW: Duration = Duration::from_secs(600);
const MAX_FAILS: usize = 10;

fn sign(secret: &str, payload: &str) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("hmac key");
    mac.update(payload.as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

pub fn make_token(secret: &str, hours: u64) -> String {
    let exp = (crate::db::now() as u64).saturating_add(hours.saturating_mul(3600));
    let payload = format!("v1.{exp}");
    format!("{payload}.{}", sign(secret, &payload))
}

/// Perbandingan waktu-konstan agar tidak bocor lewat timing.
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub fn verify_token(secret: &str, token: &str) -> bool {
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 3 {
        return false;
    }
    let payload = format!("{}.{}", parts[0], parts[1]);
    if !ct_eq(sign(secret, &payload).as_bytes(), parts[2].as_bytes()) {
        return false;
    }
    parts[1]
        .parse::<u64>()
        .map(|exp| exp as f64 > crate::db::now())
        .unwrap_or(false)
}

pub fn cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all("cookie")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.to_string())
}

pub fn is_authenticated(st: &Shared, headers: &HeaderMap) -> bool {
    if !st.cfg.auth_enabled() {
        return true;
    }
    cookie_value(headers, COOKIE_NAME)
        .map(|t| verify_token(&st.cfg.secret_key, &t))
        .unwrap_or(false)
}

pub fn cloud_access_enabled(st: &Shared) -> bool {
    st.cfg.auth_enabled() || st.cfg.bind.parse::<SocketAddr>().is_ok_and(|addr| addr.ip().is_loopback())
}

fn local_host(host: &str) -> bool {
    host.parse::<axum::http::uri::Authority>().is_ok_and(|a| {
        let name = a.host().trim_start_matches('[').trim_end_matches(']');
        name.eq_ignore_ascii_case("localhost") || name.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
    })
}

fn cloud_origin_allowed(headers: &HeaderMap, host: &str, bind: &str) -> bool {
    // Web Preview can rewrite Host. Browsers set Fetch Metadata themselves.
    // Other previews can be same-site, so only trust same-origin.
    match headers.get("sec-fetch-site") {
        Some(site) if site == "same-origin" => return true,
        Some(site) if site != "none" => return false,
        _ => {}
    }
    let Some(origin) = headers.get("origin") else {
        return true;
    };
    let Ok(origin) = origin.to_str() else {
        return false;
    };
    // If the proxy strips Fetch Metadata, match only this session's preview URL.
    if crate::instances::in_cloud_shell()
        && let Ok(web_host) = std::env::var("WEB_HOST")
        && let Ok(addr) = bind.parse::<SocketAddr>()
        && origin.eq_ignore_ascii_case(&format!("https://{}-{web_host}", addr.port()))
    {
        return true;
    }
    origin.parse::<axum::http::Uri>().is_ok_and(|uri| {
        matches!(uri.scheme_str(), Some("http" | "https"))
            && uri.authority().is_some_and(|a| a.as_str().eq_ignore_ascii_case(host))
    })
}

/// Middleware: semua /api/* wajib login, kecuali /api/auth/* dan /api/health.
pub async fn require_auth(State(st): State<Shared>, req: Request, next: Next) -> Response {
    let path = req.uri().path();
    let open =
        !path.starts_with("/api/") || path.starts_with("/api/auth/") || path == "/api/health";
    if !open && !is_authenticated(&st, req.headers()) {
        return AppError(StatusCode::UNAUTHORIZED, "Silakan login dulu".into()).into_response();
    }
    let host = req.headers().get("host").and_then(|value| value.to_str().ok()).unwrap_or_default();
    if !open && !st.cfg.auth_enabled() && cloud_access_enabled(&st) && !local_host(host) {
        return AppError(StatusCode::FORBIDDEN, "Buka dashboard melalui alamat loopback atau aktifkan login.".into()).into_response();
    }
    // VM history and inference use the regular conversation routes with a query scope.
    let scoped_chat = req.uri().query().is_some()
        && (path == "/api/chat/stream" || path.starts_with("/api/conversations"));
    if path.starts_with("/api/cloud/") || scoped_chat {
        if !cloud_access_enabled(&st) {
            return AppError(StatusCode::FORBIDDEN, "Atur APP_PASSWORD untuk provisioning dari jaringan.".into()).into_response();
        }
        if !cloud_origin_allowed(req.headers(), host, &st.cfg.bind) {
            return AppError(StatusCode::FORBIDDEN, "Buka provisioning dari dashboard ini.".into()).into_response();
        }
    }
    let google_flow = scoped_chat || path.starts_with("/api/cloud/") || path == "/oauth/google/callback";
    let mut response = next.run(req).await;
    if google_flow {
        let headers = response.headers_mut();
        headers.insert("cache-control", axum::http::HeaderValue::from_static("no-store"));
        headers.insert("referrer-policy", axum::http::HeaderValue::from_static("no-referrer"));
    }
    response
}

pub fn check_login(st: &Shared, ip: String, password: &str) -> Result<(), AppError> {
    let valid = ct_eq(password.as_bytes(), st.cfg.app_password.as_bytes());
    let mut map = st.login_fails.lock().unwrap();
    // Drop inactive IPs as well as expired attempts on the current IP.
    map.retain(|_, q| q.back().is_some_and(|last| last.elapsed() < FAIL_WINDOW));
    let q = map.entry(ip.clone()).or_default();
    while q.front().is_some_and(|t| t.elapsed() >= FAIL_WINDOW) {
        q.pop_front();
    }
    if q.len() >= MAX_FAILS {
        return Err(AppError(
            StatusCode::TOO_MANY_REQUESTS,
            "Terlalu banyak percobaan. Coba lagi dalam 10 menit.".into(),
        ));
    }
    if valid {
        map.remove(&ip);
        return Ok(());
    }
    q.push_back(Instant::now());
    Err(AppError(StatusCode::UNAUTHORIZED, "Password salah".into()))
}
