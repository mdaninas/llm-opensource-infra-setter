//! The Google connection belongs to the dashboard workspace. Only server-side
//! handlers exchange codes, retain the refresh token, and mint access tokens.
use crate::{ApiResult, AppError, Shared, auth, bad};
use aws_lc_rs::{aead, hmac};
use axum::{
    Json,
    extract::{Query, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Redirect, Response},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    env,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;

const CALLBACK: &str = "/oauth/google/callback";
const FLOW_COOKIE: &str = "llmd_google_flow";
const CONFIG: &str = "google_oauth_client";
const GRANT: &str = "google_oauth_grant";
const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const SCOPE: &str = "https://www.googleapis.com/auth/cloud-platform";
const STORAGE_ERROR: &str =
    "Gagal membaca kredensial Google. Periksa database dan SECRET_KEY dashboard.";

pub struct OAuthState {
    exchange: Mutex<Exchange>,
}

#[derive(Default)]
struct Exchange {
    flow: Option<Flow>,
    access: Option<(Instant, String)>,
}

struct Flow {
    state: String,
    cookie: String,
    verifier: String,
    expires: Instant,
    redirect: String,
    client_id: String,
}

impl OAuthState {
    pub fn new() -> Self {
        Self {
            exchange: Mutex::new(Exchange::default()),
        }
    }
}

#[derive(Serialize, Deserialize)]
pub struct Configure {
    client_id: String,
    client_secret: String,
    redirect_uri: String,
}

#[derive(Deserialize)]
pub struct Confirm {
    confirm: bool,
}

#[derive(Deserialize)]
pub struct Callback {
    code: Option<String>,
    error: Option<String>,
    state: Option<String>,
}

fn internal(msg: &str) -> AppError {
    AppError(StatusCode::INTERNAL_SERVER_ERROR, msg.to_owned())
}

fn key(secret: &str) -> aead::LessSafeKey {
    let master = hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes());
    let derived = hmac::sign(&master, b"llm-dashboard/google-oauth-storage/v1");
    aead::LessSafeKey::new(
        aead::UnboundKey::new(&aead::AES_256_GCM, derived.as_ref()).expect("32 byte key"),
    )
}

fn seal(secret: &str, purpose: &str, mut bytes: Vec<u8>) -> ApiResult<String> {
    let nonce = rand::random::<[u8; 12]>();
    key(secret)
        .seal_in_place_append_tag(
            aead::Nonce::assume_unique_for_key(nonce),
            aead::Aad::from(purpose.as_bytes()),
            &mut bytes,
        )
        .map_err(|_| internal("Gagal mengenkripsi kredensial Google."))?;
    let mut result = nonce.to_vec();
    result.extend(bytes);
    Ok(URL_SAFE_NO_PAD.encode(result))
}

fn unseal(secret: &str, purpose: &str, encoded: &str) -> ApiResult<Vec<u8>> {
    let mut bytes = URL_SAFE_NO_PAD
        .decode(encoded)
        .map_err(|_| internal(STORAGE_ERROR))?;
    if bytes.len() < 28 {
        return Err(internal(STORAGE_ERROR));
    }
    let (nonce, ciphertext) = bytes.split_at_mut(12);
    let nonce =
        aead::Nonce::try_assume_unique_for_key(nonce).map_err(|_| internal(STORAGE_ERROR))?;
    let plain = key(secret)
        .open_in_place(nonce, aead::Aad::from(purpose.as_bytes()), ciphertext)
        .map_err(|_| internal(STORAGE_ERROR))?;
    Ok(plain.to_vec())
}

pub(crate) fn read_secret(st: &Shared, name: &str) -> ApiResult<Option<Vec<u8>>> {
    let row = st
        .db
        .query_one("SELECT value FROM settings WHERE key=?", [name])?;
    row.map(|r| {
        let encrypted: String = serde_json::from_str(r["value"].as_str().unwrap_or_default())
            .map_err(|_| internal(STORAGE_ERROR))?;
        unseal(&st.cfg.secret_key, name, &encrypted)
    })
    .transpose()
}

pub(crate) fn save_secret(st: &Shared, name: &str, bytes: Vec<u8>) -> ApiResult<()> {
    let encrypted = seal(&st.cfg.secret_key, name, bytes)?;
    st.db.set_setting(name, &json!(encrypted))?;
    Ok(())
}

fn env_value(name: &str) -> String {
    env::var(name).unwrap_or_default().trim().to_owned()
}
fn env_managed() -> bool {
    [
        "GOOGLE_OAUTH_CLIENT_ID",
        "GOOGLE_OAUTH_CLIENT_SECRET",
        "GOOGLE_OAUTH_REDIRECT_URI",
    ]
    .iter()
    .any(|key| !env_value(key).is_empty())
}

fn safe_redirect(uri: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(uri) else {
        return false;
    };
    let loopback = url.host_str().is_some_and(|host| {
        host == "localhost"
            || host
                .trim_matches(&['[', ']'][..])
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    });
    (url.scheme() == "https" || (url.scheme() == "http" && loopback))
        && url.host().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.path() == CALLBACK
        && url.query().is_none()
        && url.fragment().is_none()
        && uri == format!("{}{CALLBACK}", url.origin().ascii_serialization())
}

impl Configure {
    fn validate(&self) -> ApiResult<()> {
        if !safe_redirect(&self.redirect_uri) {
            return Err(bad(
                "Redirect URI harus memakai alamat HTTPS dashboard (HTTP untuk localhost) dan berakhir dengan /oauth/google/callback.",
            ));
        }
        if self.client_id.len() > 300
            || !self.client_id.ends_with(".apps.googleusercontent.com")
            || !self
                .client_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'))
            || self.client_secret.is_empty()
            || self.client_secret.len() > 1024
            || self.client_secret.bytes().any(|b| !b.is_ascii_graphic())
        {
            return Err(bad(
                "Masukkan Client ID dan Client secret Google untuk aplikasi Web.",
            ));
        }
        Ok(())
    }
    fn check_origin(&self, headers: &HeaderMap) -> ApiResult<()> {
        let expected = self.redirect_uri.strip_suffix(CALLBACK).unwrap_or("");
        if headers.get("origin").and_then(|v| v.to_str().ok()) != Some(expected) {
            return Err(bad(
                "Redirect URI harus menggunakan alamat web dashboard yang sedang dibuka.",
            ));
        }
        Ok(())
    }
}

fn client(st: &Shared) -> ApiResult<Option<Configure>> {
    let config = if env_managed() {
        Some(Configure {
            client_id: env_value("GOOGLE_OAUTH_CLIENT_ID"),
            client_secret: env_value("GOOGLE_OAUTH_CLIENT_SECRET"),
            redirect_uri: env_value("GOOGLE_OAUTH_REDIRECT_URI"),
        })
    } else {
        read_secret(st, CONFIG)?
            .map(|data| serde_json::from_slice(&data).map_err(|_| internal(STORAGE_ERROR)))
            .transpose()?
    };
    if let Some(c) = &config {
        c.validate()?;
    }
    Ok(config)
}

#[derive(Serialize, Deserialize)]
struct Grant {
    token: String,
    client_id: String,
    #[serde(default)]
    invalid: bool,
}
fn grant(st: &Shared) -> ApiResult<Option<Grant>> {
    read_secret(st, GRANT)?
        .map(|data| serde_json::from_slice(&data).map_err(|_| internal(STORAGE_ERROR)))
        .transpose()
}
fn save_grant(st: &Shared, value: &Grant) -> ApiResult<()> {
    save_secret(
        st,
        GRANT,
        serde_json::to_vec(value).map_err(|_| internal(STORAGE_ERROR))?,
    )
}

pub fn status(st: &Shared) -> Value {
    let c = client(st);
    let g = grant(st);
    let config = c.as_ref().ok().and_then(Option::as_ref);
    let saved = g.as_ref().ok().and_then(Option::as_ref);
    let reconnect =
        saved.is_some_and(|g| g.invalid || config.is_none_or(|c| c.client_id != g.client_id));
    let message = if c.is_err() || g.is_err() {
        "Konfigurasi OAuth tidak dapat digunakan. Periksa pengaturan aplikasi Google."
    } else if reconnect {
        "Hubungkan kembali akun Google untuk melanjutkan."
    } else if saved.is_some() {
        "Akun Google terhubung ke workspace ini."
    } else if config.is_some() {
        "Hubungkan akun Google untuk memilih project."
    } else {
        "Siapkan klien OAuth Web untuk dashboard ini."
    };
    json!({"configured":config.is_some(),"connected":saved.is_some() && !reconnect,"reconnect_required":reconnect,
        "redirect_uri":config.map(|c|&c.redirect_uri),"env_managed":env_managed(),"message":message})
}

pub async fn configure(
    State(st): State<Shared>,
    headers: HeaderMap,
    Json(c): Json<Configure>,
) -> ApiResult<Response> {
    if env_managed() {
        return Err(bad("Klien OAuth diatur melalui konfigurasi hosting."));
    }
    c.validate()?;
    c.check_origin(&headers)?;
    let mut exchange = st.oauth.exchange.lock().await;
    if grant(&st)?.is_some() {
        return Err(bad(
            "Putuskan koneksi Google sebelum mengganti klien OAuth.",
        ));
    }
    save_secret(
        &st,
        CONFIG,
        serde_json::to_vec(&c).map_err(|_| internal(STORAGE_ERROR))?,
    )?;
    exchange.flow = None;
    Ok(Json(status(&st)).into_response())
}

fn cookie(redirect: &str, value: &str, age: u64) -> String {
    let secure = if redirect.starts_with("https://") {
        "; Secure"
    } else {
        ""
    };
    format!("{FLOW_COOKIE}={value}; Path={CALLBACK}; Max-Age={age}; HttpOnly; SameSite=Lax{secure}")
}

pub async fn start(
    State(st): State<Shared>,
    headers: HeaderMap,
    Json(input): Json<Confirm>,
) -> ApiResult<Response> {
    if !input.confirm {
        return Err(bad("Konfirmasikan penggunaan akun untuk workspace ini."));
    }
    let mut exchange = st.oauth.exchange.lock().await;
    let c = client(&st)?.ok_or_else(|| bad("Siapkan klien OAuth Google dahulu."))?;
    c.check_origin(&headers)?;
    if grant(&st)?.is_some_and(|g| !g.invalid && g.client_id == c.client_id) {
        return Err(bad(
            "Workspace sudah terhubung. Putuskan koneksi sebelum mengganti akun.",
        ));
    }
    let flow = Flow {
        state: hex::encode(rand::random::<[u8; 32]>()),
        cookie: hex::encode(rand::random::<[u8; 32]>()),
        verifier: URL_SAFE_NO_PAD.encode(rand::random::<[u8; 48]>()),
        expires: Instant::now() + Duration::from_secs(600),
        redirect: c.redirect_uri,
        client_id: c.client_id,
    };
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(flow.verifier.as_bytes()));
    let mut url = reqwest::Url::parse("https://accounts.google.com/o/oauth2/v2/auth")
        .expect("Google authorization URL");
    url.query_pairs_mut().extend_pairs([
        ("client_id", flow.client_id.as_str()),
        ("redirect_uri", &flow.redirect),
        ("response_type", "code"),
        ("scope", SCOPE),
        ("access_type", "offline"),
        ("prompt", "consent select_account"),
        ("state", &flow.state),
        ("code_challenge", &challenge),
        ("code_challenge_method", "S256"),
    ]);
    let set_cookie = cookie(&flow.redirect, &flow.cookie, 600);
    exchange.flow = Some(flow);
    Ok((
        [
            (header::SET_COOKIE, set_cookie),
            (header::CACHE_CONTROL, "no-store".into()),
        ],
        Json(json!({"url":url.as_str()})),
    )
        .into_response())
}

enum TokenError {
    InvalidGrant,
    Other,
}
async fn exchange_google(st: &Shared, fields: &[(&str, &str)]) -> Result<Value, TokenError> {
    exchange_token(&st.http, TOKEN_URL, fields).await
}

async fn exchange_token(
    client: &reqwest::Client,
    endpoint: &str,
    fields: &[(&str, &str)],
) -> Result<Value, TokenError> {
    let mut url = reqwest::Url::parse(endpoint).expect("Google Token URL");
    url.query_pairs_mut().extend_pairs(fields.iter().copied());
    let body = url.query().unwrap_or_default().to_owned();
    let response = client
        .post(endpoint)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(body)
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|_| TokenError::Other)?;
    let ok = response.status().is_success();
    let info = response
        .json::<Value>()
        .await
        .map_err(|_| TokenError::Other)?;
    if !ok {
        return Err(if info["error"] == "invalid_grant" {
            TokenError::InvalidGrant
        } else {
            TokenError::Other
        });
    }
    if info["access_token"].as_str().is_none_or(str::is_empty) {
        return Err(TokenError::Other);
    }
    Ok(info)
}

fn cached(info: &Value) -> Option<(Instant, String)> {
    let expires = info["expires_in"].as_u64()?.min(3600).checked_sub(60)?;
    Some((
        Instant::now() + Duration::from_secs(expires),
        info["access_token"].as_str()?.to_owned(),
    ))
}

fn authorized_flow(flow: &Flow, state: Option<&str>, bound: Option<&str>) -> bool {
    flow.expires > Instant::now()
        && state.is_some_and(|s| auth::ct_eq(s.as_bytes(), flow.state.as_bytes()))
        && bound.is_some_and(|cookie| auth::ct_eq(cookie.as_bytes(), flow.cookie.as_bytes()))
}

async fn complete(st: &Shared, callback: Callback, headers: &HeaderMap) -> &'static str {
    let mut exchange = st.oauth.exchange.lock().await;
    if !exchange.flow.as_ref().is_some_and(|f| {
        authorized_flow(
            f,
            callback.state.as_deref(),
            auth::cookie_value(headers, FLOW_COOKIE).as_deref(),
        )
    }) {
        return "expired";
    }
    let flow = exchange.flow.take().expect("verified flow");
    if callback.error.is_some() {
        return "denied";
    }
    let Some(code) = callback.code.filter(|s| !s.is_empty() && s.len() < 8192) else {
        return "failed";
    };
    let Ok(Some(c)) = client(st) else {
        return "failed";
    };
    if c.redirect_uri != flow.redirect || c.client_id != flow.client_id {
        return "expired";
    }
    let info = match exchange_google(
        st,
        &[
            ("grant_type", "authorization_code"),
            ("client_id", &c.client_id),
            ("client_secret", &c.client_secret),
            ("redirect_uri", &c.redirect_uri),
            ("code", &code),
            ("code_verifier", &flow.verifier),
        ],
    )
    .await
    {
        Ok(v) => v,
        Err(_) => return "failed",
    };
    if info["scope"]
        .as_str()
        .is_some_and(|s| !s.split_whitespace().any(|scope| scope == SCOPE))
    {
        return "denied";
    }
    let Some(token) = info["refresh_token"].as_str().filter(|s| !s.is_empty()) else {
        return "failed";
    };
    if save_grant(
        st,
        &Grant {
            token: token.into(),
            client_id: c.client_id,
            invalid: false,
        },
    )
    .is_err()
    {
        return "failed";
    }
    exchange.access = cached(&info);
    "connected"
}

pub async fn callback(
    State(st): State<Shared>,
    Query(cb): Query<Callback>,
    headers: HeaderMap,
) -> Response {
    let outcome = complete(&st, cb, &headers).await;
    let mut response = Redirect::to(&format!("/?google_auth={outcome}#server")).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response.headers_mut().insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    if outcome != "expired" {
        let redirect = client(&st)
            .ok()
            .flatten()
            .map(|c| c.redirect_uri)
            .unwrap_or_default();
        if let Ok(v) = HeaderValue::from_str(&cookie(&redirect, "", 0)) {
            response.headers_mut().insert(header::SET_COOKIE, v);
        }
    }
    response
}

pub async fn disconnect(
    State(st): State<Shared>,
    Json(input): Json<Confirm>,
) -> ApiResult<Response> {
    if !input.confirm {
        return Err(bad("Konfirmasikan pemutusan koneksi Google."));
    }
    let mut exchange = st.oauth.exchange.lock().await;
    st.db.exec("DELETE FROM settings WHERE key=?", [GRANT])?;
    exchange.access = None;
    exchange.flow = None;
    Ok(Json(status(&st)).into_response())
}

pub async fn access_token(st: &Shared) -> Result<Option<String>, String> {
    let mut exchange = st.oauth.exchange.lock().await;
    let Some(mut g) = grant(st).map_err(|e| e.1)? else {
        return Ok(None);
    };
    let c = client(st)
        .map_err(|e| e.1)?
        .ok_or("Klien OAuth belum dikonfigurasi.")?;
    if g.invalid || g.client_id != c.client_id {
        return Err("Hubungkan kembali akun Google melalui dashboard.".into());
    }
    if let Some((until, t)) = &exchange.access
        && *until > Instant::now()
    {
        return Ok(Some(t.clone()));
    }
    let info = match exchange_google(
        st,
        &[
            ("grant_type", "refresh_token"),
            ("client_id", &c.client_id),
            ("client_secret", &c.client_secret),
            ("refresh_token", &g.token),
        ],
    )
    .await
    {
        Ok(v) => v,
        Err(TokenError::InvalidGrant) => {
            g.invalid = true;
            save_grant(st, &g).map_err(|e| e.1)?;
            return Err(
                "Izin Google telah kedaluwarsa. Hubungkan kembali akun melalui dashboard.".into(),
            );
        }
        Err(TokenError::Other) => {
            return Err(
                "Gagal memperbarui akses Google. Periksa koneksi dan konfigurasi OAuth dashboard."
                    .into(),
            );
        }
    };
    if let Some(t) = info["refresh_token"].as_str().filter(|s| !s.is_empty()) {
        g.token = t.into();
        save_grant(st, &g).map_err(|e| e.1)?;
    }
    exchange.access = cached(&info);
    Ok(info["access_token"].as_str().map(str::to_owned))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn token_exchange_posts_form_secrets_and_recognizes_revoked_grants() {
        use axum::{Router, routing::post};
        let app=Router::new().route("/token",post(|headers:HeaderMap,uri:axum::http::Uri,body:String| async move {
            assert!(uri.query().is_none());
            assert_eq!(headers[header::CONTENT_TYPE],"application/x-www-form-urlencoded");
            if body=="grant_type=refresh_token&refresh_token=revoked" {
                return (StatusCode::BAD_REQUEST, Json(json!({"error":"invalid_grant"})));
            }
            assert_eq!(body,"grant_type=authorization_code&code=a%2Bb%26c&client_secret=one%3Dtwo");
            (StatusCode::OK,Json(json!({"access_token":"opaque","expires_in":3600,"refresh_token":"saved"})))
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/token", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let info = exchange_token(
            &client,
            &url,
            &[
                ("grant_type", "authorization_code"),
                ("code", "a+b&c"),
                ("client_secret", "one=two"),
            ],
        )
        .await
        .ok()
        .unwrap();
        assert_eq!(cached(&info).unwrap().1, "opaque");
        assert!(matches!(
            exchange_token(
                &client,
                &url,
                &[
                    ("grant_type", "refresh_token"),
                    ("refresh_token", "revoked")
                ]
            )
            .await,
            Err(TokenError::InvalidGrant)
        ));
        server.abort();
    }
    #[test]
    fn token_storage_requires_the_right_secret_and_purpose() {
        let ciphertext = seal("secret", GRANT, b"refresh".to_vec()).unwrap();
        assert_eq!(unseal("secret", GRANT, &ciphertext).unwrap(), b"refresh");
        assert!(unseal("wrong", GRANT, &ciphertext).is_err());
        assert!(unseal("secret", CONFIG, &ciphertext).is_err());
    }
    #[test]
    fn redirect_requires_exact_web_origin_and_callback() {
        assert!(safe_redirect("http://127.0.0.1:8080/oauth/google/callback"));
        assert!(safe_redirect(
            "https://dashboard.example/oauth/google/callback"
        ));
        for uri in [
            "http://example.com/oauth/google/callback",
            "https://web.test/callback",
            "https://user@web.test/oauth/google/callback",
            "https://web.test/oauth/google/callback?next=a",
        ] {
            assert!(!safe_redirect(uri));
        }
    }
    #[test]
    fn callback_requires_state_cookie_and_unexpired_flow() {
        let mut flow = Flow {
            state: "state".into(),
            cookie: "bound".into(),
            verifier: String::new(),
            expires: Instant::now() + Duration::from_secs(20),
            redirect: String::new(),
            client_id: String::new(),
        };
        assert!(authorized_flow(&flow, Some("state"), Some("bound")));
        assert!(!authorized_flow(&flow, Some("state"), Some("unrelated")));
        assert!(!authorized_flow(&flow, None, Some("bound")));
        flow.expires = Instant::now();
        assert!(!authorized_flow(&flow, Some("state"), Some("bound")));
    }
}
