use super::*;
use crate::evals;
use rusqlite::params;
use std::collections::HashSet;

fn unpack_suite(mut row: Value) -> Value {
    db::parse_json_fields(&mut row, &["cases"]);
    row
}

fn load_suite(st: &Shared, id: &str) -> ApiResult<Value> {
    st.db
        .query_one("SELECT * FROM suites WHERE id=?1", [id])?
        .map(unpack_suite)
        .ok_or_else(|| not_found("Suite tidak ditemukan"))
}

pub(super) async fn suites(State(st): State<Shared>) -> Reply {
    let rows = st
        .db
        .query("SELECT * FROM suites ORDER BY updated_at DESC", [])?;
    Ok(Json(Value::Array(
        rows.into_iter().map(unpack_suite).collect(),
    )))
}

pub(super) async fn suite(State(st): State<Shared>, Path(id): Path<String>) -> Reply {
    Ok(Json(load_suite(&st, &id)?))
}

#[derive(Deserialize)]
pub(super) struct SuiteInput {
    name: Option<String>,
    description: Option<String>,
    cases: Option<Vec<Value>>,
}

impl SuiteInput {
    fn validate(&self) -> ApiResult<()> {
        if self.name.as_ref().is_some_and(|s| s.trim().is_empty()) {
            return Err(bad("Nama suite wajib diisi"));
        }
        for case in self.cases.iter().flatten() {
            if case["prompt"].as_str().is_none_or(|s| s.trim().is_empty()) {
                return Err(bad("Setiap kasus memerlukan prompt"));
            }
            let kind = case["check"].as_str().unwrap_or("none");
            if !matches!(
                kind,
                "none"
                    | "contains"
                    | "contains_any"
                    | "not_contains"
                    | "exact"
                    | "regex"
                    | "json_valid"
            ) {
                return Err(bad("Jenis pemeriksaan tidak dikenal"));
            }
            let expected = case["expected"].as_str().unwrap_or("");
            if matches!(kind, "contains" | "contains_any" | "not_contains" | "regex")
                && expected.trim().is_empty()
            {
                return Err(bad("Isi expected untuk pemeriksaan ini"));
            }
            if kind == "regex" && regex::Regex::new(expected).is_err() {
                return Err(bad("Pola regex tidak valid"));
            }
        }
        Ok(())
    }
}

pub(super) async fn create_suite(State(st): State<Shared>, Json(body): Json<SuiteInput>) -> Reply {
    body.validate()?;
    let name = body.name.ok_or_else(|| bad("Nama suite wajib diisi"))?;
    let row = st.db.query_one(
        "INSERT INTO suites(id,name,description,cases,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?5) RETURNING *",
        params![db::new_id(), name, body.description.unwrap_or_default(), json!(body.cases.unwrap_or_default()).to_string(), db::now()])?
        .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
    Ok(Json(unpack_suite(row)))
}

pub(super) async fn update_suite(
    State(st): State<Shared>,
    Path(id): Path<String>,
    Json(body): Json<SuiteInput>,
) -> Reply {
    body.validate()?;
    let row = st
        .db
        .query_one(
            "UPDATE suites SET name=COALESCE(?2,name),description=COALESCE(?3,description),
         cases=COALESCE(?4,cases),updated_at=?5 WHERE id=?1 RETURNING *",
            params![
                id,
                body.name,
                body.description,
                body.cases.map(|c| json!(c).to_string()),
                db::now()
            ],
        )?
        .ok_or_else(|| not_found("Suite tidak ditemukan"))?;
    Ok(Json(unpack_suite(row)))
}

pub(super) async fn delete_suite(State(st): State<Shared>, Path(id): Path<String>) -> Reply {
    deleted(
        st.db.exec("DELETE FROM suites WHERE id=?1", [&id])?,
        "Suite",
    )
}

fn unpack_batch(mut row: Value) -> Value {
    db::parse_json_fields(&mut row, &["targets", "params"]);
    row
}

fn load_batch(st: &Shared, id: &str) -> ApiResult<Value> {
    st.db
        .query_one("SELECT * FROM batch_runs WHERE id=?1", [id])?
        .map(unpack_batch)
        .ok_or_else(|| not_found("Batch tidak ditemukan"))
}

pub(super) async fn batches(State(st): State<Shared>) -> Reply {
    let rows = st
        .db
        .query("SELECT * FROM batch_runs ORDER BY created_at DESC", [])?;
    Ok(Json(Value::Array(
        rows.into_iter().map(unpack_batch).collect(),
    )))
}

fn unpack_result(mut row: Value) -> Value {
    if let Some(n) = row["passed"].as_i64() {
        row["passed"] = json!(n != 0);
    }
    row
}

fn results(st: &Shared, id: &str) -> ApiResult<Vec<Value>> {
    let rows = st.db.query(
        "SELECT * FROM batch_results WHERE batch_id=?1 ORDER BY case_index,provider_id,model",
        [id],
    )?;
    Ok(rows.into_iter().map(unpack_result).collect())
}

pub(super) async fn batch(State(st): State<Shared>, Path(id): Path<String>) -> Reply {
    let mut row = load_batch(&st, &id)?;
    row["results"] = Value::Array(results(&st, &id)?);
    Ok(Json(row))
}

#[derive(Deserialize)]
pub(super) struct BatchInput {
    suite_id: String,
    targets: Vec<Value>,
    #[serde(default = "empty_object")]
    params: Value,
    concurrency: Option<usize>,
    #[serde(default)]
    system: String,
}

pub(super) async fn start_batch(State(st): State<Shared>, Json(body): Json<BatchInput>) -> Reply {
    let suite = load_suite(&st, &body.suite_id)?;
    let cases = suite["cases"].as_array().map_or(0, Vec::len);
    if cases == 0 || body.targets.is_empty() {
        return Err(bad("Pilih minimal satu kasus dan satu model"));
    }
    if cases.saturating_mul(body.targets.len()) > 4096 {
        return Err(bad("Maksimal 4096 pasangan kasus dan model per batch"));
    }
    let concurrency = body.concurrency.unwrap_or(2);
    if !(1..=8).contains(&concurrency) {
        return Err(bad("Konkurensi harus 1 sampai 8"));
    }
    check_params(&body.params)?;
    let mut seen = HashSet::new();
    for target in &body.targets {
        let pid = target["provider_id"]
            .as_str()
            .ok_or_else(|| bad("Provider target wajib diisi"))?;
        let model = target["model"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| bad("Model target wajib diisi"))?;
        provider(&st, pid)?.check_model(model)?;
        if !seen.insert((pid, model)) {
            return Err(bad("Model target terduplikasi"));
        }
    }
    let spec = evals::BatchSpec {
        suite,
        targets: body.targets,
        params: body.params,
        concurrency,
        system: body.system,
    };
    st.gcp.touch();
    let id = evals::start_batch(&st, spec)?;
    Ok(Json(load_batch(&st, &id)?))
}

pub(super) async fn cancel_batch(State(st): State<Shared>, Path(id): Path<String>) -> Reply {
    load_batch(&st, &id)?;
    evals::cancel_batch(&st, &id);
    Ok(Json(load_batch(&st, &id)?))
}

pub(super) async fn delete_batch(State(st): State<Shared>, Path(id): Path<String>) -> Reply {
    let row = load_batch(&st, &id)?;
    if row["status"] == "running" {
        evals::cancel_batch(&st, &id);
    }
    // SQLite cleans up this batch's results in the same statement.
    deleted(
        st.db.exec("DELETE FROM batch_runs WHERE id=?1", [&id])?,
        "Batch",
    )
}

pub(super) async fn review(
    State(st): State<Shared>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Reply {
    let rating = body.get("rating");
    let passed = body.get("passed");
    if rating.is_none() && passed.is_none() {
        return Err(bad("Kirim rating atau passed"));
    }
    if rating.is_some_and(|v| !v.is_null() && !v.as_i64().is_some_and(|n| (1..=5).contains(&n))) {
        return Err(bad("Rating harus 1 sampai 5"));
    }
    if passed.is_some_and(|v| !v.is_null() && !v.is_boolean()) {
        return Err(bad("Passed harus boolean"));
    }
    let row = st
        .db
        .query_one(
            "UPDATE batch_results SET rating=CASE WHEN ?2 THEN ?3 ELSE rating END,
         passed=CASE WHEN ?4 THEN ?5 ELSE passed END WHERE id=?1 RETURNING *",
            params![
                id,
                rating.is_some(),
                rating.and_then(Value::as_i64),
                passed.is_some(),
                passed.and_then(Value::as_bool)
            ],
        )?
        .ok_or_else(|| not_found("Hasil tidak ditemukan"))?;
    Ok(Json(unpack_result(row)))
}

const CSV_COLUMNS: &[&str] = &[
    "id",
    "batch_id",
    "case_index",
    "provider_id",
    "provider_name",
    "model",
    "prompt",
    "expected",
    "check_type",
    "output",
    "reasoning",
    "passed",
    "rating",
    "run_id",
    "ttft_ms",
    "latency_ms",
    "completion_tokens",
    "tokens_per_sec",
    "status",
    "error",
];

fn csv_cell(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(s) => {
            // Spreadsheet programs may evaluate untrusted model text as a formula.
            let prefix = if s.trim_start().starts_with(['=', '+', '-', '@'])
                || s.starts_with(['\t', '\r', '\n'])
            {
                "'"
            } else {
                ""
            };
            format!("\"{prefix}{}\"", s.replace('"', "\"\""))
        }
        v => v.to_string(),
    }
}

pub(super) async fn csv(State(st): State<Shared>, Path(id): Path<String>) -> ApiResult<Response> {
    load_batch(&st, &id)?;
    let mut csv = format!("\u{feff}{}\r\n", CSV_COLUMNS.join(","));
    for row in results(&st, &id)? {
        let cells: Vec<_> = CSV_COLUMNS.iter().map(|key| csv_cell(&row[*key])).collect();
        csv.push_str(&cells.join(","));
        csv.push_str("\r\n");
    }
    Ok((
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8".to_owned()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"batch-{id}.csv\""),
            ),
        ],
        csv,
    )
        .into_response())
}
