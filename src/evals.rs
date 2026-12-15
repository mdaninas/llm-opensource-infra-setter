//! Test suite & uji batch: jalankan sekumpulan prompt ke beberapa model + cek otomatis.

use crate::{Shared, db, providers};
use regex::RegexBuilder;
use serde_json::{Value, json};
use std::sync::{Arc, LazyLock};
use tokio::{sync::Semaphore, task::JoinSet};

static THINK_RE: LazyLock<regex::Regex> = LazyLock::new(|| {
    RegexBuilder::new(r"<think>.*?</think>")
        .dot_matches_new_line(true)
        .case_insensitive(true)
        .build()
        .unwrap()
});
static FENCE_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"(?i)^```(?:json)?\s*|\s*```$").unwrap());

fn keywords(expected: &str) -> Vec<String> {
    expected
        .split(['|', '\n'])
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

fn norm(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
        .trim_end_matches(['.', '!'])
        .to_string()
}

/// Cek otomatis. `None` = tidak dicek.
pub fn check(output: &str, expected: &str, check_type: &str) -> Option<bool> {
    let out = THINK_RE.replace_all(output, "").trim().to_string();
    let low = out.to_lowercase();
    let kws = keywords(expected);
    match check_type {
        "contains" if !kws.is_empty() => Some(kws.iter().all(|k| low.contains(k))),
        "contains_any" if !kws.is_empty() => Some(kws.iter().any(|k| low.contains(k))),
        "not_contains" if !kws.is_empty() => Some(!kws.iter().any(|k| low.contains(k))),
        "exact" => Some(norm(&out) == norm(expected)),
        "regex" => Some(
            RegexBuilder::new(expected)
                .case_insensitive(true)
                .dot_matches_new_line(true)
                .build()
                .map(|re| re.is_match(&out))
                .unwrap_or(false),
        ),
        "json_valid" => {
            Some(serde_json::from_str::<Value>(FENCE_RE.replace_all(&out, "").trim()).is_ok())
        }
        _ => None,
    }
}

pub fn seed_default_suite(st: &Shared) -> rusqlite::Result<()> {
    let n = st
        .db
        .query_one("SELECT COUNT(*) AS n FROM suites", [])?
        .and_then(|r| r["n"].as_i64())
        .unwrap_or(0);
    if n > 0 {
        return Ok(());
    }
    let cases = json!([
        {"prompt": "Berapa hasil 17 × 23? Jawab hanya dengan angka.", "expected": "391", "check": "contains", "tags": "matematika"},
        {"prompt": "Apa ibu kota provinsi Riau?", "expected": "Pekanbaru", "check": "contains", "tags": "pengetahuan"},
        {"prompt": "Jika semua kucing adalah hewan, dan Tom adalah kucing, apakah Tom hewan? Jawab 'Ya' atau 'Tidak' saja.", "expected": "ya", "check": "contains", "tags": "logika"},
        {"prompt": "Buat objek JSON berisi field nama (string) dan umur (angka) untuk orang fiktif. Keluarkan JSON saja tanpa penjelasan.", "expected": "", "check": "json_valid", "tags": "format"},
        {"prompt": "Tulis fungsi Python bernama is_prime(n) yang mengembalikan True jika n bilangan prima.", "expected": "def is_prime", "check": "contains", "tags": "kode"},
        {"prompt": "Terjemahkan ke bahasa Inggris: 'Saya sedang belajar komputasi awan.'", "expected": "cloud computing|learning|studying", "check": "contains_any", "tags": "terjemahan"},
        {"prompt": "Sebutkan 3 warna primer dalam bentuk daftar bernomor.", "expected": "1[.)].*2[.)].*3[.)]", "check": "regex", "tags": "format"},
        {"prompt": "Ringkas dalam satu kalimat: Fotosintesis adalah proses tumbuhan hijau mengubah energi cahaya menjadi energi kimia berupa glukosa, dengan bahan karbon dioksida dan air, serta menghasilkan oksigen.", "expected": "", "check": "none", "tags": "ringkasan"}
    ]);
    st.db.exec(
        "INSERT INTO suites (id,name,description,cases,created_at,updated_at) VALUES (?1,?2,?3,?4,?5,?5)",
        rusqlite::params![
            db::new_id(),
            "Uji Dasar (Bahasa Indonesia)",
            "Contoh: logika, matematika, pengetahuan, format JSON, kode, terjemahan.",
            cases.to_string(),
            db::now()
        ],
    )?;
    Ok(())
}

/// Batch yang masih 'running' saat server restart ditandai terputus.
pub fn mark_orphans(st: &Shared) {
    let _ = st.db.exec(
        "UPDATE batch_runs SET status='cancelled', finished_at=?1 WHERE status='running'",
        [db::now()],
    );
}

pub struct BatchSpec {
    pub suite: Value,
    pub targets: Vec<Value>, // [{provider_id, model}]
    pub params: Value,
    pub concurrency: usize,
    pub system: String,
}

pub fn start_batch(st: &Shared, spec: BatchSpec) -> rusqlite::Result<String> {
    let batch_id = db::new_id();
    let cases = spec.suite["cases"].as_array().cloned().unwrap_or_default();
    st.db.exec(
        "INSERT INTO batch_runs (id,created_at,suite_id,suite_name,targets,params,status,total,completed) \
         VALUES (?1,?2,?3,?4,?5,?6,'running',?7,0)",
        rusqlite::params![
            batch_id, db::now(), spec.suite["id"].as_str(), spec.suite["name"].as_str(),
            json!(spec.targets).to_string(), spec.params.to_string(), (cases.len() * spec.targets.len()) as i64
        ],
    )?;

    let st2 = st.clone();
    let bid = batch_id.clone();
    let mut batches = st.batches.lock().unwrap();
    let handle = tokio::spawn(async move {
        let sem = Arc::new(Semaphore::new(spec.concurrency.clamp(1, 8)));
        let mut set = JoinSet::new();
        for t in &spec.targets {
            for (idx, case) in cases.iter().enumerate() {
                let (st3, sem, bid, t, case, params, sys) = (
                    st2.clone(),
                    sem.clone(),
                    bid.clone(),
                    t.clone(),
                    case.clone(),
                    spec.params.clone(),
                    spec.system.clone(),
                );
                set.spawn(async move {
                    let _permit = sem.acquire().await;
                    run_case(&st3, &bid, idx, &t, &case, &params, &sys).await;
                });
            }
        }
        while set.join_next().await.is_some() {}
        let _ = st2.db.exec(
            "UPDATE batch_runs SET status='done', finished_at=?1 WHERE id=?2 AND status='running'",
            rusqlite::params![db::now(), bid],
        );
        st2.batches.lock().unwrap().remove(&bid);
    });
    batches.insert(batch_id.clone(), handle.abort_handle());
    Ok(batch_id)
}

async fn run_case(
    st: &Shared,
    batch_id: &str,
    idx: usize,
    t: &Value,
    case: &Value,
    params: &Value,
    global_sys: &str,
) {
    let pid = t["provider_id"].as_str().unwrap_or("");
    let model = t["model"].as_str().unwrap_or("");
    let prompt = case["prompt"].as_str().unwrap_or("");
    let expected = case["expected"].as_str().unwrap_or("");
    let check_type = case["check"].as_str().unwrap_or("none");
    let sys = case["system"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or(global_sys);

    let mut messages = vec![];
    if !sys.is_empty() {
        messages.push(json!({"role": "system", "content": sys}));
    }
    messages.push(json!({"role": "user", "content": prompt}));

    let provider = providers::get(st, pid).ok().flatten();
    let res = match &provider {
        Some(p) => {
            providers::stream_chat(
                st,
                p,
                model,
                &json!(messages),
                params,
                providers::ChatCtx {
                    mode: "batch",
                    ref_id: Some(batch_id),
                    tx: None,
                },
            )
            .await
        }
        None => json!({"type": "error", "message": "Provider tidak ditemukan", "metrics": {}}),
    };
    let ok = res["type"] == "done";
    let output = if ok {
        res["content"].as_str().unwrap_or("")
    } else {
        ""
    };
    let passed = if ok {
        check(output, expected, check_type)
    } else {
        Some(false)
    };
    let m = &res["metrics"];
    let _ = st.db.exec(
        "INSERT INTO batch_results (id,batch_id,case_index,provider_id,provider_name,model,prompt,expected,check_type,\
         output,reasoning,passed,rating,run_id,ttft_ms,latency_ms,completion_tokens,tokens_per_sec,status,error) \
         SELECT ?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,NULL,?13,?14,?15,?16,?17,?18,?19 \
         WHERE EXISTS (SELECT 1 FROM batch_runs WHERE id=?2 AND status='running')",
        rusqlite::params![
            db::new_id(), batch_id, idx as i64, pid, provider.as_ref().map(|p| p.name.clone()).unwrap_or("?".into()),
            model, prompt, expected, check_type, output, res["reasoning"].as_str().unwrap_or(""),
            passed.map(|b| b as i64), m["run_id"].as_str(), m["ttft_ms"].as_f64(), m["latency_ms"].as_f64(),
            m["completion_tokens"].as_i64(), m["tokens_per_sec"].as_f64(),
            if ok { "ok" } else { "error" }, res["message"].as_str()
        ],
    );
}

pub fn cancel_batch(st: &Shared, batch_id: &str) -> bool {
    let h = st.batches.lock().unwrap().remove(batch_id);
    let _ = st.db.exec(
        "UPDATE batch_runs SET status='cancelled', finished_at=?1 WHERE id=?2 AND status='running'",
        rusqlite::params![db::now(), batch_id],
    );
    if let Some(h) = h {
        h.abort(); // JoinSet di dalamnya ikut di-drop → semua job dibatalkan
        true
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::check;

    #[test]
    fn checks() {
        assert_eq!(check("Jawabannya 391.", "391", "contains"), Some(true));
        assert_eq!(
            check("<think>391?</think> 390", "391", "contains"),
            Some(false)
        );
        assert_eq!(
            check("Pekanbaru", "medan|pekanbaru", "contains_any"),
            Some(true)
        );
        assert_eq!(check("Ya.", "ya", "exact"), Some(true));
        assert_eq!(
            check("```json\n{\"a\":1}\n```", "", "json_valid"),
            Some(true)
        );
        assert_eq!(
            check(
                "1. merah\n2. kuning\n3. biru",
                r"1[.)].*2[.)].*3[.)]",
                "regex"
            ),
            Some(true)
        );
        assert_eq!(check("aman", "bom", "not_contains"), Some(true));
        assert_eq!(check("apa saja", "", "none"), None);
    }
}
