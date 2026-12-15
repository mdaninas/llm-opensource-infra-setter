use super::*;
use rusqlite::params;

#[derive(Default, Deserialize)]
pub(super) struct Conversation {
    title: Option<String>,
    provider_id: Option<String>,
    model: Option<String>,
    params: Option<Value>,
    messages: Option<Vec<Value>>,
    pinned: Option<bool>,
}

impl Conversation {
    fn validate(&self) -> ApiResult<()> {
        if self.title.as_ref().is_some_and(|s| s.trim().is_empty()) {
            return Err(bad("Judul percakapan wajib diisi"));
        }
        if let Some(v) = &self.params {
            check_params(v)?;
        }
        if let Some(items) = &self.messages {
            if items.iter().any(|m| {
                !m["role"].is_string() || !(m["content"].is_string() || m["content"].is_array())
            }) {
                return Err(bad("Setiap pesan memerlukan role dan content"));
            }
        }
        Ok(())
    }
}

fn unpack(mut row: Value) -> Value {
    db::parse_json_fields(&mut row, &["params", "messages"]);
    row["pinned"] = json!(row["pinned"].as_i64().unwrap_or(0) != 0);
    row
}

pub(super) async fn list(State(st): State<Shared>) -> Reply {
    let rows = st.db.query(
        "SELECT id,title,provider_id,model,pinned,created_at,updated_at FROM conversations
         ORDER BY pinned DESC,updated_at DESC",
        [],
    )?;
    Ok(Json(Value::Array(rows.into_iter().map(unpack).collect())))
}

pub(super) async fn detail(State(st): State<Shared>, Path(id): Path<String>) -> Reply {
    let row = st
        .db
        .query_one("SELECT * FROM conversations WHERE id=?1", [&id])?
        .ok_or_else(|| not_found("Percakapan tidak ditemukan"))?;
    Ok(Json(unpack(row)))
}

pub(super) async fn create(State(st): State<Shared>, Json(body): Json<Conversation>) -> Reply {
    body.validate()?;
    let id = db::new_id();
    let row = st.db.query_one(
        "INSERT INTO conversations (id,title,provider_id,model,params,messages,pinned,created_at,updated_at)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?8) RETURNING *",
        params![id, body.title.as_deref().unwrap_or("Percakapan baru"), body.provider_id, body.model,
                body.params.unwrap_or_else(empty_object).to_string(),
                json!(body.messages.unwrap_or_default()).to_string(), body.pinned.unwrap_or(false), db::now()])?
        .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
    Ok(Json(unpack(row)))
}

pub(super) async fn update(
    State(st): State<Shared>,
    Path(id): Path<String>,
    Json(body): Json<Conversation>,
) -> Reply {
    body.validate()?;
    let row = st.db.query_one(
        "UPDATE conversations SET title=COALESCE(?2,title),provider_id=COALESCE(?3,provider_id),
         model=COALESCE(?4,model),params=COALESCE(?5,params),messages=COALESCE(?6,messages),
         pinned=COALESCE(?7,pinned),updated_at=?8 WHERE id=?1 RETURNING *",
        params![id,body.title,body.provider_id,body.model,body.params.map(|v| v.to_string()),
                body.messages.map(|v| json!(v).to_string()),body.pinned,db::now()])?
        .ok_or_else(|| not_found("Percakapan tidak ditemukan"))?;
    Ok(Json(unpack(row)))
}

pub(super) async fn delete(State(st): State<Shared>, Path(id): Path<String>) -> Reply {
    deleted(
        st.db.exec("DELETE FROM conversations WHERE id=?1", [&id])?,
        "Percakapan",
    )
}
