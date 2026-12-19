//! Suggest a conversion of the selected model, never a similarly named fine-tune.
use super::*;
use futures_util::{StreamExt, stream};
use std::time::Duration;

const NONE: &str = "Belum ditemukan GGUF satu file yang cocok untuk CPU. Anda bisa menempelkan link file GGUF secara langsung.";

fn conversion(base: &str, row: &Value) -> bool {
    if row["private"] == true || row["disabled"] == true {
        return false;
    }
    let relation = format!("base_model:quantized:{base}");
    row["tags"].as_array().is_some_and(|tags| {
        tags.iter().any(|tag| tag == "gguf")
            && tags
                .iter()
                .filter_map(Value::as_str)
                .any(|t| t.eq_ignore_ascii_case(&relation))
    })
}

// Some fine-tunes retain their parent's quantization tag. Restrict automatic
// suggestions to the original variant (including parameter count and Instruct/IT).
fn candidates(base: &str, rows: &[Value]) -> Vec<String> {
    let Some((owner, name)) = base.split_once('/') else {
        return vec![];
    };
    let expected = format!("{}-gguf", name.to_ascii_lowercase());
    let mut ids = rows
        .iter()
        .filter(|row| conversion(base, row))
        .filter_map(|row| row["id"].as_str())
        .filter(|id| {
            if !parse(id).is_ok_and(|(repo, _)| repo == *id) {
                return false;
            }
            let slug = id.split_once('/').unwrap().1.to_ascii_lowercase();
            slug == expected || slug.strip_prefix("meta-") == Some(&expected)
        })
        .collect::<Vec<_>>();
    // Prefer the original publisher, retaining Hub's download ordering otherwise.
    ids.sort_by_key(|id| !id.split_once('/').unwrap().0.eq_ignore_ascii_case(owner));
    ids.dedup();
    ids.truncate(5);
    ids.into_iter().map(str::to_owned).collect()
}

fn cpu_file(base: &str, repo: &str, data: &Value) -> Option<Plan> {
    if !conversion(base, data) || !data["id"].as_str()?.eq_ignore_ascii_case(repo) {
        return None;
    }
    let plan = from_hub(repo, None, data).ok()?;
    if plan.format != "GGUF" || !plan.options.iter().any(|m| m.gpu.is_empty()) {
        return None;
    }
    Some(plan)
}

pub async fn alternative(
    State(st): State<Shared>,
    Json(req): Json<Lookup>,
) -> ApiResult<Json<Plan>> {
    let source = resolve(&st, &req.model).await?;
    if let Some(access) = &source.access
        && !access.allowed
    {
        return Err(bad(access.message.clone()));
    }
    if source.format == "GGUF" {
        return if source.options.iter().any(|m| m.gpu.is_empty()) {
            Ok(Json(source))
        } else {
            Err(bad(NONE))
        };
    }
    if !matches!(source.task, "chat" | "vision") {
        return Err(bad(
            "Alternatif GGUF di CPU tersedia untuk model chat teks dan multimodal.",
        ));
    }

    let rows = hf_hub::quantizations(&st.http, &source.repo).await?;
    let ids = candidates(&source.repo, &rows);
    let mut lookups = stream::iter(ids)
        .map(|repo: String| {
            let st = st.clone();
            async move {
                let data = tokio::time::timeout(
                    Duration::from_secs(7),
                    hf_hub::metadata(&st, &repo, None),
                )
                .await;
                (repo, data)
            }
        })
        .buffered(3);
    let mut fallback = None;
    let mut failed = false;
    while let Some((repo, result)) = lookups.next().await {
        let Ok(Ok(data)) = result else {
            failed = true;
            continue;
        };
        let Some(plan) = cpu_file(&source.repo, &repo, &data) else {
            continue;
        };
        let plan = with_access(&st, plan, &data).await;
        let allowed = plan.access.as_ref().is_none_or(|a| a.allowed);
        let preserves_task = source.task == plan.task;
        if allowed && preserves_task {
            return Ok(Json(plan));
        }
        // For vision sources, look past text-only conversions even when a more
        // popular one is listed first. Keep an accessible fallback if needed.
        let rank = (allowed, preserves_task);
        if fallback.as_ref().is_none_or(|(best, _)| rank > *best) {
            fallback = Some((rank, plan));
        }
    }
    if let Some((_, plan)) = fallback {
        return Ok(Json(plan));
    }
    Err(bad(if failed {
        "Metadata GGUF belum dapat dibaca. Periksa koneksi lalu coba lagi."
    } else {
        NONE
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn model(id: &str) -> Value {
        json!({"id":id,"tags":["gguf","base_model:quantized:org/chat-4B-it"],"sha":"a".repeat(40),
            "siblings":[{"rfilename":"mtp-Q4_K_M.gguf","size":2000},
                        {"rfilename":"mmproj-Q4_K_M.gguf","size":3000},
                        {"rfilename":"chat-4B-it-Q8_0.gguf","size":8000000000u64},
                        {"rfilename":"chat-4B-it-Q4_K_M.gguf","size":4977171584u64}]})
    }
    #[test]
    fn strict_origin_and_variant_before_download_rank() {
        let mut rows = vec![
            model("third/chat-4B-it-GGUF"),
            model("org/chat-4B-it-GGUF"),
            model("x/chat-4B-GGUF"),
            model("other/chat-4B-it-merged-GGUF"),
            model("x/chat-4B-it-GGUF"),
            model("../chat-4B-it-GGUF"),
            model("private/chat-4B-it-GGUF"),
        ];
        rows[4]["tags"][1] = json!("base_model:quantized:other/chat-4B-it");
        rows[6]["private"] = json!(true);
        assert_eq!(
            candidates("org/chat-4B-it", &rows),
            vec!["org/chat-4B-it-GGUF", "third/chat-4B-it-GGUF"]
        );
        assert!(candidates("org/chat-12B-it", &rows).is_empty());
    }
    #[test]
    fn suggestion_roundtrips_as_a_specific_cpu_deployment() {
        let base = "org/chat-4B-it";
        let repo = "org/chat-4B-it-GGUF";
        let mut data = model(repo);
        let plan = cpu_file(base, repo, &data).unwrap();
        assert_eq!(plan.file, "chat-4B-it-Q4_K_M.gguf");
        let url = format!("https://huggingface.co/{repo}/blob/main/{}", plan.file);
        let (id, file) = parse(&url).unwrap();
        let actual = from_hub(&id, file.as_deref(), &data).unwrap();
        assert_eq!(actual.model, plan.model);
        assert_eq!(actual.revision, plan.revision);
        assert!(
            actual
                .options
                .iter()
                .any(|m| m.machine == "e2-standard-8" && m.ram >= plan.ram && m.disk >= 30)
        );
        data["siblings"] = json!([{"rfilename":"chat-00001-of-00004.gguf","size":12000}]);
        assert!(cpu_file(base, repo, &data).is_none());
        data["siblings"] = json!([{"rfilename":"chat.gguf","size":60000000000u64}]);
        assert!(cpu_file(base, repo, &data).is_none());
    }
}
