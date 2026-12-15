//! Provider deterministik untuk menguji protokol dan UI tanpa GPU atau API key.

use axum::{
    Json, Router,
    http::StatusCode,
    response::{
        IntoResponse, Response,
        sse::{Event, Sse},
    },
    routing::{get, post},
};
use futures_util::{StreamExt, stream};
use serde_json::{Value, json};
use std::{convert::Infallible, time::Duration};

const MODELS: [&str; 2] = ["mock-chat", "mock-reasoner"];

async fn models() -> Json<Value> {
    Json(json!({"object": "list", "data": MODELS.map(|id| json!({"id": id, "object": "model"}))}))
}

fn response_text(prompt: &str) -> String {
    let lower = prompt.to_lowercase();
    let answer = if lower.contains("17 × 23") {
        "391"
    } else if lower.contains("ibu kota") && lower.contains("riau") {
        "Pekanbaru"
    } else if lower.contains("tom hewan") {
        "Ya"
    } else if lower.contains("objek json") {
        r#"{"nama":"Rani","umur":27}"#
    } else if lower.contains("is_prime") {
        "```python\ndef is_prime(n):\n    return n >= 2 and all(n % i for i in range(2, int(n**0.5) + 1))\n```"
    } else if lower.contains("komputasi awan") {
        "I am learning cloud computing."
    } else if lower.contains("warna primer") {
        "1. Merah\n2. Kuning\n3. Biru"
    } else if lower.contains("fotosintesis") {
        "Tumbuhan memakai cahaya untuk mengubah air dan karbon dioksida menjadi glukosa dan oksigen."
    } else {
        return format!("Model simulasi menerima pesan Anda.\n\n{prompt}");
    };
    answer.into()
}

async fn chat(Json(body): Json<Value>) -> Response {
    let model = body["model"].as_str().unwrap_or("");
    if !MODELS.contains(&model) {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({"error":{"message":"Model simulasi tidak ditemukan"}})),
        )
            .into_response();
    }
    if body.get("stream_options").is_some()
        && std::env::var("MOCK_REJECT_STREAM_OPTIONS").as_deref() == Ok("1")
    {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"error":{"message":"stream_options tidak didukung"}})),
        )
            .into_response();
    }
    let Some(msg) = body["messages"]
        .as_array()
        .and_then(|messages| messages.iter().rev().find(|m| m["role"] == "user"))
    else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":{"message":"Pesan user diperlukan"}})),
        )
            .into_response();
    };
    let prompt = match &msg["content"] {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|part| match part["type"].as_str() {
                Some("text") => part["text"].as_str(),
                Some("image_url") => Some("[gambar]"),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(" "),
        _ => String::new(),
    };
    let output = response_text(&prompt);
    let reasoning = if model == "mock-reasoner" {
        "Mencocokkan pesan dengan contoh simulasi. "
    } else {
        ""
    };
    let completion_tokens =
        output.split_whitespace().count() + reasoning.split_whitespace().count();
    let prompt_tokens = prompt.split_whitespace().count();
    let usage = json!({"prompt_tokens":prompt_tokens, "completion_tokens":completion_tokens, "total_tokens":prompt_tokens + completion_tokens});
    if body["stream"] != true {
        return Json(json!({"model":model, "choices":[{"message":{"role":"assistant","content":output,"reasoning_content":reasoning},"finish_reason":"stop"}],"usage":usage})).into_response();
    }
    let mut events = Vec::new();
    for (field, text) in [
        ("reasoning_content", reasoning),
        ("content", output.as_str()),
    ] {
        for part in text.split_inclusive(char::is_whitespace) {
            events.push(json!({"choices":[{"index":0, "delta":{(field):part}}]}).to_string());
        }
    }
    events.push(json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}).to_string());
    if body["stream_options"]["include_usage"] == true {
        events.push(json!({"choices":[], "usage":usage}).to_string());
    }
    events.push("[DONE]".into());
    let chunks = stream::iter(events).then(|data| async move {
        tokio::time::sleep(Duration::from_millis(35)).await;
        Ok::<_, Infallible>(Event::default().data(data))
    });
    Sse::new(chunks).into_response()
}

#[tokio::main]
async fn main() {
    let addr = std::env::var("MOCK_BIND").unwrap_or_else(|_| "127.0.0.1:8090".into());
    let app = Router::new()
        .route("/v1/models", get(models))
        .route("/v1/chat/completions", post(chat));
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .expect("gagal membuka port mock");
    println!("Mock LLM: http://{addr}/v1 (mock-chat, mock-reasoner)");
    axum::serve(listener, app).await.unwrap();
}
