//! Provider LLM berbasis API OpenAI-compatible.
//!
//! Satu adapter untuk semua backend yang memakai format `/v1/chat/completions`:
//! Hugging Face Inference Providers (router.huggingface.co/v1), vLLM, SGLang, TGI,
//! llama.cpp server, LM Studio, Ollama (`:11434/v1`), OpenAI, Groq, OpenRouter, dll.

use crate::{Shared, db};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::{collections::HashMap, time::Instant};
use tokio::sync::mpsc;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Provider {
    pub id: String,
    pub name: String,
    pub base_url: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub api_key_env: String,
    #[serde(default)]
    pub models: Vec<String>,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default = "yes")]
    pub use_stream_usage: bool,
    #[serde(default)]
    pub extra_headers: HashMap<String, String>,
    #[serde(default)]
    pub builtin: bool,
}

fn yes() -> bool {
    true
}

fn from_row(r: &Value) -> Provider {
    let s = |k: &str| r.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let i = |k: &str| r.get(k).and_then(|v| v.as_i64()).unwrap_or(0) != 0;
    Provider {
        id: s("id"),
        name: s("name"),
        base_url: s("base_url"),
        api_key: s("api_key"),
        api_key_env: s("api_key_env"),
        models: s("models")
            .split(',')
            .map(|m| m.trim().to_string())
            .filter(|m| !m.is_empty())
            .collect(),
        enabled: i("enabled"),
        use_stream_usage: i("use_stream_usage"),
        extra_headers: serde_json::from_str(&s("extra_headers")).unwrap_or_default(),
        builtin: i("builtin"),
    }
}

impl Provider {
    pub fn is_managed(&self) -> bool {
        self.builtin && (self.id.starts_with("gcp-run-") || self.id.starts_with("gcp-vm-"))
    }

    pub fn check_model(&self, model: &str) -> crate::ApiResult<()> {
        if !self.enabled {
            return Err(crate::bad("Provider dinonaktifkan"));
        }
        if self.is_managed() && !self.models.iter().any(|m| m == model) {
            return Err(crate::bad("Pilih model yang telah di-deploy pada layanan ini."));
        }
        Ok(())
    }

    pub fn resolve_key(&self) -> String {
        if !self.api_key.is_empty() {
            return self.api_key.clone();
        }
        if !self.api_key_env.is_empty() {
            return std::env::var(&self.api_key_env).unwrap_or_default();
        }
        String::new()
    }

    /// Versi aman untuk browser — API key tidak pernah dikirim.
    pub fn public(&self) -> Value {
        let key = self.resolve_key();
        let hint = if key.chars().count() > 10 {
            let c: Vec<char> = key.chars().collect();
            format!(
                "{}…{}",
                c[..4].iter().collect::<String>(),
                c[c.len() - 3..].iter().collect::<String>()
            )
        } else if key.is_empty() {
            String::new()
        } else {
            "•••".into()
        };
        let mut v = serde_json::to_value(self).unwrap_or(json!({}));
        if let Some(o) = v.as_object_mut() {
            o.remove("api_key");
            o.remove("extra_headers");
            o.insert("managed".into(), json!(self.is_managed()));
            o.insert("has_key".into(), json!(!key.is_empty()));
            o.insert("key_hint".into(), json!(hint));
        }
        v
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base_url.trim_end_matches('/'), path)
    }

    async fn request(
        &self,
        st: &Shared,
        method: reqwest::Method,
        path: &str,
    ) -> Result<reqwest::RequestBuilder, String> {
        if self.is_managed() {
            if !crate::auth::cloud_access_enabled(st) {
                return Err("Aktifkan login dashboard sebelum memakai model Cloud Run dari jaringan.".into());
            }
            if let Some(id) = self.id.strip_prefix("gcp-vm-") {
                return crate::compute::request(st, id, method, path).await;
            }
            let origin = crate::cloud_run::managed_provider(st, &self.id)
                .map_err(|e| e.1)?
                .ok_or("Deployment Cloud Run belum siap.")?;
            let token = crate::cloud_auth::identity_token(st, &origin).await?;
            return Ok(st.http.request(method, format!("{origin}/v1{path}")).bearer_auth(token));
        }
        let mut rb = st.http.request(method, self.url(path));
        let key = self.resolve_key();
        if !key.is_empty() {
            rb = rb.bearer_auth(key);
        }
        for (k, v) in &self.extra_headers {
            rb = rb.header(k.as_str(), v.as_str());
        }
        Ok(rb)
    }
}

// ------------------------------------------------------------------ registry
pub fn seed_builtin(st: &Shared) -> rusqlite::Result<()> {
    let c = &st.cfg;
    // Remove the old bundled/local demo targets without touching conversation or run history.
    st.db.exec(
        "DELETE FROM providers WHERE
            (id='ollama' AND builtin=1 AND (base_url LIKE 'http://ollama:%' OR base_url LIKE 'http://localhost:%' OR base_url LIKE 'http://127.0.0.1:%'))
            OR (id='demo-lokal' AND name='Model simulasi lokal' AND rtrim(base_url,'/') IN ('http://127.0.0.1:8090/v1','http://localhost:8090/v1'))",
        [],
    )?;
    let mut list: Vec<(String, String, String, String, String, bool)> = vec![(
        "huggingface".into(),
        "Hugging Face (Inference Providers)".into(),
        c.hf_base_url.clone(),
        "HF_TOKEN".into(),
        c.hf_default_models.clone(),
        c.hf_token_set,
    )];
    if !c.vllm_base_url.is_empty() {
        list.push((
            "vllm".into(),
            "vLLM (Compute Engine)".into(),
            c.vllm_base_url.clone(),
            "VLLM_API_KEY".into(),
            String::new(),
            true,
        ));
    }
    if c.openai_key_set {
        list.push((
            "openai".into(),
            "OpenAI".into(),
            c.openai_base_url.clone(),
            "OPENAI_API_KEY".into(),
            "gpt-4o-mini".into(),
            true,
        ));
    }
    for (id, name, base, env, models, enabled) in list {
        st.db.exec(
            "INSERT INTO providers (id,name,base_url,api_key_env,models,enabled,builtin,created_at)
             VALUES (?1,?2,?3,?4,?5,?6,1,?7)
             ON CONFLICT(id) DO UPDATE SET
                api_key=CASE WHEN base_url=excluded.base_url THEN api_key ELSE '' END,
                extra_headers=CASE WHEN base_url=excluded.base_url THEN extra_headers ELSE '{}' END,
                base_url=excluded.base_url, api_key_env=excluded.api_key_env
             WHERE providers.builtin=1",
            rusqlite::params![id, name, base, env, models, enabled as i64, db::now()],
        )?;
    }
    Ok(())
}

pub fn list(st: &Shared) -> rusqlite::Result<Vec<Provider>> {
    Ok(st
        .db
        .query(
            "SELECT * FROM providers ORDER BY builtin DESC, created_at ASC",
            [],
        )?
        .iter()
        .map(from_row)
        .collect())
}

pub fn get(st: &Shared, id: &str) -> rusqlite::Result<Option<Provider>> {
    Ok(st
        .db
        .query_one("SELECT * FROM providers WHERE id=?1", [id])?
        .as_ref()
        .map(from_row))
}

pub fn save(st: &Shared, p: &Provider, is_new: bool) -> rusqlite::Result<()> {
    let models = p.models.join(",");
    let headers = serde_json::to_string(&p.extra_headers).unwrap_or_else(|_| "{}".into());
    if is_new {
        st.db.exec(
            "INSERT INTO providers (id,name,base_url,api_key,api_key_env,models,enabled,use_stream_usage,extra_headers,builtin,created_at) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,0,?10)",
            rusqlite::params![p.id, p.name, p.base_url, p.api_key, p.api_key_env, models, p.enabled as i64,
                              p.use_stream_usage as i64, headers, db::now()],
        )?;
    } else {
        st.db.exec(
            "UPDATE providers SET name=?1, base_url=?2, api_key=?3, api_key_env=?4, models=?5, enabled=?6, \
             use_stream_usage=?7, extra_headers=?8 WHERE id=?9",
            rusqlite::params![p.name, p.base_url, p.api_key, p.api_key_env, models, p.enabled as i64,
                              p.use_stream_usage as i64, headers, p.id],
        )?;
    }
    Ok(())
}

/// GET /models dari server + gabungkan dengan daftar model manual.
pub async fn fetch_models(st: &Shared, p: &Provider) -> Value {
    let mut remote: Vec<String> = Vec::new();
    let mut error: Option<String> = None;
    let request = match p.request(st, reqwest::Method::GET, "/models").await {
        Ok(request) => request,
        Err(message) => return json!({"models":p.models,"remote_count":0,"error":message}),
    };
    let res = request
        .timeout(std::time::Duration::from_secs(if p.is_managed() { 300 } else { 20 }))
        .send()
        .await;
    match res {
        Ok(r) if r.status().is_success() => match r.json::<Value>().await {
            Ok(j) => {
                let items = j.get("data").cloned().unwrap_or(j);
                if let Some(arr) = items.as_array() {
                    for it in arr {
                        let id = it
                            .get("id")
                            .and_then(|x| x.as_str())
                            .map(String::from)
                            .or_else(|| it.as_str().map(String::from));
                        if let Some(id) = id {
                            remote.push(id);
                        }
                    }
                }
            }
            Err(e) => error = Some(format!("Respons /models tidak valid: {e}")),
        },
        Ok(r) => {
            let code = r.status().as_u16();
            let txt = r.text().await.unwrap_or_default();
            error = Some(err_text(code, &txt));
        }
        Err(e) => error = Some(describe_reqwest(&e, p)),
    }
    remote.sort();
    let mut merged: Vec<String> = Vec::new();
    for m in p.models.iter().chain(remote.iter()) {
        if !merged.contains(m) {
            merged.push(m.clone());
        }
    }
    json!({ "models": merged, "remote_count": remote.len(), "error": error })
}

fn describe_reqwest(e: &reqwest::Error, p: &Provider) -> String {
    if e.is_connect() {
        format!(
            "Tidak bisa terhubung ke {} — server model mati/belum siap?",
            p.base_url
        )
    } else if e.is_timeout() {
        format!("Timeout menunggu respons dari {}", p.base_url)
    } else {
        format!("{e}")
    }
}

fn err_text(code: u16, raw: &str) -> String {
    let msg = serde_json::from_str::<Value>(raw)
        .ok()
        .and_then(|j| {
            let e = j.get("error").cloned().unwrap_or(j);
            match e {
                Value::String(s) => Some(s),
                Value::Object(ref o) => o
                    .get("message")
                    .and_then(|m| m.as_str())
                    .map(String::from)
                    .or_else(|| Some(e.to_string())),
                other => Some(other.to_string()),
            }
        })
        .unwrap_or_else(|| raw.to_string());
    let short: String = msg.chars().take(600).collect();
    format!("HTTP {code}: {short}")
}

// ------------------------------------------------------------------ chat
const FLOAT_KEYS: [&str; 6] = [
    "temperature",
    "top_p",
    "presence_penalty",
    "frequency_penalty",
    "repetition_penalty",
    "min_p",
];
const INT_KEYS: [&str; 3] = ["max_tokens", "seed", "top_k"];

fn num(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) if !s.trim().is_empty() => s.trim().parse().ok(),
        _ => None,
    }
}

pub fn build_body(model: &str, messages: &Value, params: &Value, stream_usage: bool) -> Value {
    let mut body = Map::new();
    body.insert("model".into(), json!(model));
    body.insert("messages".into(), messages.clone());
    body.insert("stream".into(), json!(true));
    for k in FLOAT_KEYS {
        if let Some(x) = params.get(k).and_then(num) {
            body.insert(k.into(), json!(x));
        }
    }
    for k in INT_KEYS {
        if let Some(x) = params.get(k).and_then(num) {
            body.insert(k.into(), json!(x as i64));
        }
    }
    let stop: Vec<String> = match params.get("stop") {
        Some(Value::String(s)) => s
            .lines()
            .filter(|l| !l.is_empty())
            .map(String::from)
            .collect(),
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|x| x.as_str().map(String::from))
            .collect(),
        _ => vec![],
    };
    if !stop.is_empty() {
        body.insert(
            "stop".into(),
            json!(stop.into_iter().take(4).collect::<Vec<_>>()),
        );
    }
    // Parameter tambahan bebas, mis. {"chat_template_kwargs": {"enable_thinking": false}}
    let extra = match params.get("extra_body") {
        Some(Value::String(s)) if !s.trim().is_empty() => serde_json::from_str::<Value>(s).ok(),
        Some(v @ Value::Object(_)) => Some(v.clone()),
        _ => None,
    };
    if let Some(Value::Object(o)) = extra {
        for (k, v) in o {
            if !matches!(
                k.as_str(),
                "model" | "messages" | "stream" | "stream_options"
            ) {
                body.insert(k, v);
            }
        }
    }
    if stream_usage {
        body.insert("stream_options".into(), json!({ "include_usage": true }));
    }
    Value::Object(body)
}

pub struct ChatCtx<'a> {
    pub mode: &'a str,
    pub ref_id: Option<&'a str>,
    pub tx: Option<&'a mpsc::Sender<Value>>,
}

async fn emit(tx: Option<&mpsc::Sender<Value>>, ev: Value) -> bool {
    match tx {
        Some(t) => t.send(ev).await.is_ok(),
        None => true,
    }
}

/// Streaming chat. Mengirim event `start` / `delta` / `done` / `error` ke `tx`,
/// mencatat metrik (TTFT, latensi, token/detik) ke tabel `runs`, dan
/// mengembalikan event terakhir (done/error).
pub async fn stream_chat(
    st: &Shared,
    p: &Provider,
    model: &str,
    messages: &Value,
    params: &Value,
    ctx: ChatCtx<'_>,
) -> Value {
    let run_id = db::new_id();
    let _activity = st.gcp.chat_activity();
    let t0 = Instant::now();
    let mut t_first: Option<Instant> = None;
    let mut content = String::new();
    let mut reasoning = String::new();
    let mut chunk_count: i64 = 0;
    let mut usage = Value::Null;
    let mut finish_reason: Option<String> = None;
    let mut status = "ok";
    let mut error: Option<String> = None;
    let mut stream_usage = p.use_stream_usage;
    let mut t_last = None;

    emit(
        ctx.tx,
        json!({"type": "start", "run_id": run_id, "model": model, "provider": p.name}),
    )
    .await;

    let upstream = async {
        'attempts: for attempt in 0..2 {
            let body = build_body(model, messages, params, stream_usage);
            let request = match p.request(st, reqwest::Method::POST, "/chat/completions").await {
                Ok(request) => request,
                Err(message) => {
                    status = "error";
                    error = Some(message);
                    break;
                }
            };
            let resp = request
                .json(&body)
                .send()
                .await;
            let r = match resp {
                Ok(r) => r,
                Err(e) => {
                    status = "error";
                    error = Some(describe_reqwest(&e, p));
                    break;
                }
            };
            let code = r.status();
            if !code.is_success() {
                let txt = r.text().await.unwrap_or_default();
                if (code.as_u16() == 400 || code.as_u16() == 422)
                    && stream_usage
                    && attempt == 0
                    && (txt.contains("stream_options") || txt.contains("include_usage"))
                {
                    // server tidak mendukung stream_options → ulangi tanpa itu & ingat
                    stream_usage = false;
                    let _ = st.db.exec(
                        "UPDATE providers SET use_stream_usage=0 WHERE id=?1",
                        [&p.id],
                    );
                    continue;
                }
                status = "error";
                error = Some(err_text(code.as_u16(), &txt));
                break;
            }

            let ctype = r
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_string();
            if !ctype.contains("text/event-stream") {
                // server mengabaikan stream=true → JSON utuh
                match r.json::<Value>().await {
                    Ok(j) => {
                        let ch = &j["choices"][0];
                        if !ch["message"].is_object() {
                            status = "error";
                            error =
                                Some("Respons provider tidak memiliki choices[0].message".into());
                            break;
                        }
                        let txt = ch["message"]["content"].as_str().unwrap_or("").to_string();
                        let rsn = ch["message"]["reasoning_content"]
                            .as_str()
                            .or_else(|| ch["message"]["reasoning"].as_str())
                            .unwrap_or("")
                            .to_string();
                        t_first = Some(Instant::now());
                        finish_reason = ch["finish_reason"].as_str().map(String::from);
                        usage = j.get("usage").cloned().unwrap_or(Value::Null);
                        content.push_str(&txt);
                        reasoning.push_str(&rsn);
                        if !emit(
                            ctx.tx,
                            json!({"type": "delta", "content": txt, "reasoning": rsn}),
                        )
                        .await
                        {
                            status = "aborted";
                        }
                    }
                    Err(e) => {
                        status = "error";
                        error = Some(format!("Respons tidak valid: {e}"));
                    }
                }
                break;
            }

            let mut stream = r.bytes_stream();
            let mut buf: Vec<u8> = Vec::with_capacity(8192);
            while let Some(item) = stream.next().await {
                let bytes = match item {
                    Ok(b) => b,
                    Err(e) => {
                        status = "error";
                        error = Some(describe_reqwest(&e, p));
                        break 'attempts;
                    }
                };
                buf.extend_from_slice(&bytes);
                while let Some(pos) = buf.iter().position(|&c| c == b'\n') {
                    let line_bytes: Vec<u8> = buf.drain(..=pos).collect();
                    let line = String::from_utf8_lossy(&line_bytes);
                    let line = line.trim();
                    let Some(data) = line.strip_prefix("data:") else {
                        continue;
                    };
                    let data = data.trim();
                    if data == "[DONE]" {
                        break 'attempts;
                    }
                    let Ok(chunk) = serde_json::from_str::<Value>(data) else {
                        status = "error";
                        error = Some("Data JSON dalam aliran provider tidak valid".into());
                        break 'attempts;
                    };
                    if let Some(e) = chunk.get("error") {
                        status = "error";
                        error = Some(
                            e.get("message")
                                .and_then(|m| m.as_str())
                                .map(String::from)
                                .unwrap_or_else(|| e.to_string()),
                        );
                        break 'attempts;
                    }
                    if let Some(u) = chunk.get("usage").filter(|u| !u.is_null()) {
                        usage = u.clone();
                    }
                    if let Some(choices) = chunk.get("choices").and_then(|c| c.as_array()) {
                        for ch in choices {
                            if let Some(fr) = ch.get("finish_reason").and_then(|f| f.as_str()) {
                                finish_reason = Some(fr.to_string());
                            }
                            let d = &ch["delta"];
                            let txt = d["content"].as_str().unwrap_or("");
                            let rsn = d["reasoning_content"]
                                .as_str()
                                .or_else(|| d["reasoning"].as_str())
                                .unwrap_or("");
                            if txt.is_empty() && rsn.is_empty() {
                                continue;
                            }
                            if t_first.is_none() {
                                t_first = Some(Instant::now());
                            }
                            t_last = Some(Instant::now());
                            chunk_count += 1;
                            content.push_str(txt);
                            reasoning.push_str(rsn);
                            if !emit(
                                ctx.tx,
                                json!({"type": "delta", "content": txt, "reasoning": rsn}),
                            )
                            .await
                            {
                                status = "aborted"; // browser menutup koneksi / tombol Stop
                                break 'attempts;
                            }
                        }
                    }
                }
                if buf.len() > 8 * 1024 * 1024 {
                    status = "error";
                    error = Some("Ukuran event dari provider melebihi batas".into());
                    break 'attempts;
                }
            }
            if finish_reason.is_none() {
                status = "error";
                error = Some("Aliran provider terputus sebelum selesai".into());
            }
            break;
        }
    };
    if let Some(tx) = ctx.tx {
        tokio::select! {
            biased;
            _ = tx.closed() => status = "aborted",
            _ = upstream => {}
        }
    } else {
        upstream.await;
    }

    // ---- metrik
    let latency_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let ttft_ms = t_first.map(|t| (t - t0).as_secs_f64() * 1000.0);
    let mut completion_tokens = usage.get("completion_tokens").and_then(|v| v.as_i64());
    let prompt_tokens = usage.get("prompt_tokens").and_then(|v| v.as_i64());
    let mut estimated = false;
    if completion_tokens.is_none() && chunk_count > 0 {
        completion_tokens = Some(chunk_count); // ~1 chunk ≈ 1 token pada kebanyakan server
        estimated = true;
    }
    let gen_secs = t_first
        .zip(t_last)
        .map(|(first, last)| (last - first).as_secs_f64())
        .unwrap_or(0.0);
    let tps = match completion_tokens {
        Some(n) if n > 1 && chunk_count > 1 && gen_secs > 0.0 => Some((n - 1) as f64 / gen_secs),
        _ => None,
    };
    let r1 = |x: f64| (x * 10.0).round() / 10.0;
    let metrics = json!({
        "run_id": run_id,
        "ttft_ms": ttft_ms.map(r1),
        "latency_ms": r1(latency_ms),
        "prompt_tokens": prompt_tokens,
        "completion_tokens": completion_tokens,
        "tokens_per_sec": tps.map(|x| (x * 100.0).round() / 100.0),
        "usage_estimated": estimated,
        "finish_reason": finish_reason,
        "status": status,
    });
    let _ = st.db.exec(
        "INSERT INTO runs (id,created_at,provider_id,provider_name,model,mode,status,error,ttft_ms,latency_ms,\
         prompt_tokens,completion_tokens,tokens_per_sec,usage_estimated,finish_reason,params,ref_id) \
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)",
        rusqlite::params![
            run_id, db::now(), p.id, p.name, model, ctx.mode, status, error,
            metrics["ttft_ms"].as_f64(), metrics["latency_ms"].as_f64(), prompt_tokens, completion_tokens,
            metrics["tokens_per_sec"].as_f64(), estimated as i64, finish_reason, params.to_string(), ctx.ref_id
        ],
    );
    st.gcp.touch();

    let final_ev = if status == "error" {
        json!({"type": "error", "message": error, "metrics": metrics})
    } else {
        json!({"type": "done", "metrics": metrics, "content": content, "reasoning": reasoning})
    };
    emit(ctx.tx, final_ev.clone()).await;
    final_ev
}
