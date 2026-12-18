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

#[derive(Deserialize)]
pub(super) struct Scope {
    vm: Option<String>,
}

type Target = (String, String);

impl Scope {
    pub(super) async fn target(&self, st: &Shared, sending: bool) -> ApiResult<Option<Target>> {
        match &self.vm {
            Some(id) => crate::compute::chat_target(st, id, sending).await.map(Some),
            None => Ok(None),
        }
    }
}

pub(super) fn check_binding(
    target: Option<&Target>,
    provider: Option<&str>,
    model: Option<&str>,
) -> ApiResult<()> {
    let valid = match target {
        Some((p, m)) => provider.is_none_or(|v| v == p) && model.is_none_or(|v| v == m),
        None => !provider.is_some_and(|v| v.starts_with("gcp-vm-")),
    };
    if !valid {
        return Err(bad(
            "Percakapan dan model harus sesuai dengan VM yang dipilih.",
        ));
    }
    Ok(())
}

fn bind(body: &mut Conversation, target: Option<&Target>) -> ApiResult<()> {
    body.validate()?;
    check_binding(target, body.provider_id.as_deref(), body.model.as_deref())?;
    if let Some((p, m)) = target {
        body.provider_id = Some(p.clone());
        body.model = Some(m.clone());
    }
    Ok(())
}

// Managed provider IDs already contain the immutable deployment ID, including
// conversations created before per-VM history was introduced.
const FILTER: &str =
    "((?1 IS NULL AND COALESCE(provider_id,'') NOT GLOB 'gcp-vm-*') OR provider_id=?1)";

pub(super) async fn list(State(st): State<Shared>, Query(scope): Query<Scope>) -> Reply {
    let target = scope.target(&st, false).await?;
    let rows = st.db.query(
        &format!(
            "SELECT id,title,provider_id,model,pinned,created_at,updated_at FROM conversations
         WHERE {FILTER} ORDER BY pinned DESC,updated_at DESC"
        ),
        [target.map(|t| t.0)],
    )?;
    Ok(Json(Value::Array(rows.into_iter().map(unpack).collect())))
}

pub(super) async fn detail(
    State(st): State<Shared>,
    Query(scope): Query<Scope>,
    Path(id): Path<String>,
) -> Reply {
    let target = scope.target(&st, false).await?;
    let row = st
        .db
        .query_one(
            &format!("SELECT * FROM conversations WHERE {FILTER} AND id=?2"),
            params![target.map(|t| t.0), id],
        )?
        .ok_or_else(|| not_found("Percakapan tidak ditemukan"))?;
    Ok(Json(unpack(row)))
}

pub(super) async fn create(
    State(st): State<Shared>,
    Query(scope): Query<Scope>,
    Json(mut body): Json<Conversation>,
) -> Reply {
    let target = scope.target(&st, true).await?;
    bind(&mut body, target.as_ref())?;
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
    Query(scope): Query<Scope>,
    Path(id): Path<String>,
    Json(mut body): Json<Conversation>,
) -> Reply {
    let target = scope.target(&st, false).await?;
    bind(&mut body, target.as_ref())?;
    let row = st.db.query_one(
        &format!("UPDATE conversations SET title=COALESCE(?3,title),provider_id=COALESCE(?4,provider_id),
         model=COALESCE(?5,model),params=COALESCE(?6,params),messages=COALESCE(?7,messages),
         pinned=COALESCE(?8,pinned),updated_at=?9 WHERE {FILTER} AND id=?2 RETURNING *"),
        params![target.map(|t|t.0),id,body.title,body.provider_id,body.model,body.params.map(|v| v.to_string()),
                body.messages.map(|v| json!(v).to_string()),body.pinned,db::now()])?
        .ok_or_else(|| not_found("Percakapan tidak ditemukan"))?;
    Ok(Json(unpack(row)))
}

pub(super) async fn delete(
    State(st): State<Shared>,
    Query(scope): Query<Scope>,
    Path(id): Path<String>,
) -> Reply {
    let target = scope.target(&st, false).await?;
    deleted(
        st.db.exec(
            &format!("DELETE FROM conversations WHERE {FILTER} AND id=?2"),
            params![target.map(|t| t.0), id],
        )?,
        "Percakapan",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn same_model_on_two_vms_has_disjoint_histories() {
        let db = db::Db::open(std::path::Path::new(":memory:")).unwrap();
        for (id, p) in [("a", "gcp-vm-a"), ("b", "gcp-vm-b"), ("other", "provider")] {
            db.exec(
                "INSERT INTO conversations(id,title,model,provider_id) VALUES(?1,'test','same',?2)",
                [id, p],
            )
            .unwrap();
        }
        for (scope, id) in [
            (Some("gcp-vm-a"), "a"),
            (Some("gcp-vm-b"), "b"),
            (None, "other"),
        ] {
            let rows = db
                .query(
                    &format!("SELECT id FROM conversations WHERE {FILTER}"),
                    [scope],
                )
                .unwrap();
            assert_eq!(rows, vec![json!({"id":id})]);
        }
        assert_eq!(
            db.exec(
                &format!("DELETE FROM conversations WHERE {FILTER} AND id=?2"),
                ["gcp-vm-b", "a"]
            )
            .unwrap(),
            0
        );
        let target = ("gcp-vm-a".into(), "same".into());
        let mut body = Conversation::default();
        bind(&mut body, Some(&target)).unwrap();
        assert_eq!(body.model.as_deref(), Some("same"));
        assert!(bind(&mut body, None).is_err());
        assert!(check_binding(Some(&target), Some("gcp-vm-b"), None).is_err());
        assert!(check_binding(Some(&target), None, Some("other")).is_err());
    }
}
