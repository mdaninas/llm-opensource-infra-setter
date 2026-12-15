use super::*;
use axum::extract::Query;
use rusqlite::params;

#[derive(Deserialize)]
pub(super) struct Vote {
    prompt: String,
    contenders: Vec<Value>,
    winner: Value,
}

pub(super) async fn vote(State(st): State<Shared>, Json(body): Json<Vote>) -> Reply {
    if body.prompt.trim().is_empty() || !(2..=4).contains(&body.contenders.len()) {
        return Err(bad("Vote memerlukan prompt dan 2 sampai 4 peserta"));
    }
    for contender in &body.contenders {
        if ["provider_id", "model"]
            .iter()
            .any(|key| contender[*key].as_str().is_none_or(|s| s.trim().is_empty()))
        {
            return Err(bad("Peserta arena memerlukan provider_id dan model"));
        }
    }
    let winner = match &body.winner {
        Value::String(s) if s == "tie" => s.clone(),
        w => w
            .as_u64()
            .filter(|n| *n < body.contenders.len() as u64)
            .ok_or_else(|| bad("Pemenang harus indeks peserta atau tie"))?
            .to_string(),
    };
    let id = db::new_id();
    st.db.exec(
        "INSERT INTO arena_votes(id,created_at,prompt,contenders,winner) VALUES(?1,?2,?3,?4,?5)",
        params![
            id,
            db::now(),
            body.prompt,
            json!(body.contenders).to_string(),
            winner
        ],
    )?;
    Ok(Json(json!({"id":id,"ok":true})))
}

#[derive(Default, Deserialize)]
pub(super) struct RunQuery {
    limit: Option<u32>,
    model: Option<String>,
}

pub(super) async fn runs(State(st): State<Shared>, Query(query): Query<RunQuery>) -> Reply {
    let limit = query.limit.unwrap_or(100).min(1000);
    let model = query.model.filter(|s| !s.is_empty());
    let mut rows = st.db.query(
        "SELECT * FROM runs WHERE (?1 IS NULL OR model=?1) ORDER BY created_at DESC LIMIT ?2",
        params![model, limit],
    )?;
    for row in &mut rows {
        db::parse_json_fields(row, &["params"]);
        row["usage_estimated"] = json!(row["usage_estimated"].as_i64() == Some(1));
    }
    Ok(Json(Value::Array(rows)))
}

pub(super) async fn clear_runs(State(st): State<Shared>) -> Reply {
    Ok(Json(
        json!({"ok":true,"deleted":st.db.exec("DELETE FROM runs", [])?}),
    ))
}

#[derive(Default, Deserialize)]
pub(super) struct StatsQuery {
    days: Option<u32>,
    tz_offset_min: Option<i32>,
}

// Percentiles use nearest rank among successful requests with latency. The
// count and error columns still include unsuccessful requests.
const MODEL_STATS: &str = "
    WITH recent AS (
        SELECT * FROM runs WHERE created_at>=?1
    ), ranks AS (
        SELECT provider_id,model,latency_ms,
            ROW_NUMBER() OVER (PARTITION BY provider_id,model ORDER BY latency_ms) AS rank,
            COUNT(*) OVER (PARTITION BY provider_id,model) AS n
        FROM recent WHERE status='ok' AND latency_ms IS NOT NULL
    ), percentiles AS (
        SELECT provider_id,model,
            MAX(CASE WHEN rank=(n+1)/2 THEN latency_ms END) AS p50_latency_ms,
            MAX(CASE WHEN rank=(95*n+99)/100 THEN latency_ms END) AS p95_latency_ms
        FROM ranks GROUP BY provider_id,model
    )
    SELECT r.provider_id,r.model,MAX(r.provider_name) AS provider_name,
        COUNT(*) AS runs,SUM(r.status='error') AS errors,SUM(r.status='aborted') AS aborted,
        AVG(CASE WHEN r.status='ok' THEN r.ttft_ms END) AS avg_ttft_ms,
        p.p50_latency_ms,p.p95_latency_ms,
        AVG(CASE WHEN r.status='ok' THEN r.tokens_per_sec END) AS avg_tokens_per_sec,
        SUM(COALESCE(r.prompt_tokens,0)+COALESCE(r.completion_tokens,0)) AS total_tokens
    FROM recent r LEFT JOIN percentiles p ON p.provider_id=r.provider_id AND p.model=r.model
    GROUP BY r.provider_id,r.model ORDER BY runs DESC,r.provider_id,r.model";

const ARENA_STATS: &str = "
    WITH matches AS (
        SELECT json_extract(c.value,'$.provider_id') AS provider_id,json_extract(c.value,'$.model') AS model,
               v.winner=CAST(c.key AS TEXT) AS won
        FROM arena_votes v,json_each(v.contenders) c WHERE v.created_at>=?1
    )
    SELECT provider_id,model,COUNT(*) AS matches,SUM(won) AS wins,100.0*SUM(won)/COUNT(*) AS win_rate
    FROM matches GROUP BY provider_id,model ORDER BY win_rate DESC,matches DESC,provider_id,model";

const DAILY_STATS: &str = "
    WITH RECURSIVE calendar(day) AS (
        VALUES(date(?1+?2,'unixepoch'))
        UNION ALL SELECT date(day,'+1 day') FROM calendar WHERE day<date(?3+?2,'unixepoch')
    ), counts AS (
        SELECT date(created_at+?2,'unixepoch') AS day,COUNT(*) AS runs FROM runs WHERE created_at>=?1 GROUP BY day
    )
    SELECT calendar.day AS date,COALESCE(counts.runs,0) AS runs
    FROM calendar LEFT JOIN counts USING(day) ORDER BY day";

pub(super) async fn stats(State(st): State<Shared>, Query(q): Query<StatsQuery>) -> Reply {
    let days = i64::from(q.days.unwrap_or(7));
    let offset = i64::from(q.tz_offset_min.unwrap_or(0));
    if !(1..=366).contains(&days) || !(-840..=840).contains(&offset) {
        return Err(bad("Rentang statistik atau zona waktu tidak valid"));
    }
    let offset = offset * 60;
    let now = db::now() as i64;
    let today = (now + offset).div_euclid(86400) * 86400 - offset;
    let start = today - (days - 1) * 86400;
    let models = st.db.query(MODEL_STATS, [start])?;
    let daily = st.db.query(DAILY_STATS, params![start, offset, now])?;
    let arena = st.db.query(ARENA_STATS, [start])?;
    Ok(Json(
        json!({"models":models,"daily":daily,"arena":arena,"days":days}),
    ))
}
