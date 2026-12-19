//! Resolve model metadata and size a single-user inference VM.
use crate::hf_hub;
use crate::{ApiResult, Shared, bad};
use axum::{Json, extract::State};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub mod gguf;

const GIB: f64 = 1073741824.0;
pub const PRESETS: &[(&str, f64, u32)] = &[
    ("Qwen/Qwen2.5-0.5B-Instruct-GGUF", 0.50, 2),
    ("Qwen/Qwen2.5-1.5B-Instruct-GGUF", 1.55, 2),
    ("Qwen/Qwen2.5-3B-Instruct-GGUF", 3.1, 2),
    ("bartowski/Qwen2.5-7B-Instruct-GGUF", 7.62, 4),
];
// Offline preview only. USD/hour for Linux on demand. T4 uses a separate $0.35 GPU allowance.
pub const REGIONS: &[(&str, &str, f64)] = &[
    ("asia-southeast2", "Jakarta", 0.0901),
    ("asia-southeast1", "Singapura", 0.0827),
    ("us-central1", "Iowa", 0.0670),
];
pub const CPUS: &[u32] = &[2, 4, 8, 16];

#[derive(Serialize)]
pub struct Choice {
    pub machine: String,
    pub cpu: u32,
    pub ram: u32,
    gpu: &'static str,
    vram: u32,
    pub disk: u32,
    rate: f64,
    pub zones: Vec<String>,
}
#[derive(Serialize)]
pub struct Plan {
    pub repo: String,
    pub model: String,
    pub revision: String,
    pub access: Option<hf_hub::Access>,
    pub task: &'static str,
    pub projector: Option<String>,
    architecture: String,
    pipeline: String,
    format: &'static str,
    file: String,
    weights: f64,
    ram: u32,
    vram: u32,
    pub options: Vec<Choice>,
}
fn choices(weights: f64, ram: u32, vram: u32, gguf: bool) -> Vec<Choice> {
    let mut options = Vec::new();
    let base_disk = (weights * 1.25).ceil() as u32;
    // Use conservative memory headroom for drivers and runtime workspaces.
    for (i, (region, _, rate)) in REGIONS.iter().enumerate() {
        let mut add =
            |machine: String, cpu, mem, gpu: &'static str, capacity: u32, price, zones: &str| {
                let enough = if capacity == 0 {
                    gguf && mem >= ram && (cpu >= 4 || weights <= 3.0)
                } else {
                    capacity >= vram + 1 && mem >= ram && (gguf || capacity >= 24)
                };
                if !enough || zones.is_empty() {
                    return;
                }
                let base = if !gguf {
                    90
                } else if capacity > 0 {
                    50
                } else {
                    25
                };
                options.push(Choice {
                    machine,
                    cpu,
                    ram: mem,
                    gpu,
                    vram: capacity,
                    rate: price,
                    disk: ((base + base_disk).div_ceil(10) * 10).max(30),
                    zones: zones.chars().map(|z| format!("{region}-{z}")).collect(),
                });
            };
        for &cpu in CPUS {
            add(
                format!("e2-standard-{cpu}"),
                cpu,
                cpu * 4,
                "",
                0,
                rate * cpu as f64 / 2.0,
                "abc",
            );
        }
        let t4 = [0.2555, 0.2344, 0.19][i];
        for cpu in [4, 8] {
            add(
                format!("n1-standard-{cpu}"),
                cpu,
                cpu * 15 / 4,
                "NVIDIA T4",
                16,
                t4 * cpu as f64 / 4.0 + 0.35,
                ["ab", "abc", "abc"][i],
            );
        }
        if i > 0 {
            add(
                "g2-standard-4".into(),
                4,
                16,
                "NVIDIA L4",
                24,
                [0.0, 0.872, 0.7068][i],
                "abc",
            );
            add(
                "g2-standard-8".into(),
                8,
                32,
                "NVIDIA L4",
                24,
                [0.0, 1.053, 0.8536][i],
                "abc",
            );
            add(
                "a2-highgpu-1g".into(),
                12,
                85,
                "NVIDIA A100",
                40,
                [0.0, 4.014, 3.673][i],
                if i == 1 { "ac" } else { "abc" },
            );
        }
    }
    options
}

// Reuse the server catalog without a minimum model size for price lookups.
pub fn machine(machine: &str, zone: &str) -> ApiResult<Choice> {
    choices(0.0, 0, 0, true)
        .into_iter()
        .find(|c| c.machine == machine && c.zones.iter().any(|z| z == zone))
        .ok_or_else(|| bad("Mesin atau zona tidak didukung."))
}

impl Plan {
    fn build(
        repo: &str,
        revision: &str,
        file: &str,
        weights: f64,
        gguf: bool,
        projector: Option<&str>,
    ) -> ApiResult<Self> {
        if !weights.is_finite() || weights <= 0.0 || weights > 64.0 {
            return Err(bad(
                "Bobot terlalu besar atau tidak diketahui. Coba versi GGUF yang lebih kecil.",
            ));
        }
        let vram = if projector.is_some() {
            // Budget for the image encoder workspace and the 4096-token context.
            weights * 1.15 + 3.5
        } else if gguf {
            weights * 1.15 + 1.5
        } else {
            weights * 1.12 + 3.0
        };
        let ram = (vram + 2.0).ceil() as u32;
        let vram = vram.ceil() as u32;
        let options = choices(weights, ram, vram, gguf);
        if options.is_empty() {
            return Err(bad(
                "Kebutuhan memori melampaui mesin yang didukung. Pilih GGUF terkuantisasi atau model yang lebih kecil.",
            ));
        }
        let model = if gguf {
            format!("hf.co/{repo}:{file}")
        } else {
            repo.to_owned()
        };
        Ok(Plan {
            repo: repo.into(),
            revision: revision.into(),
            access: None,
            task: if projector.is_some() {
                "vision"
            } else {
                "chat"
            },
            projector: projector.map(str::to_owned),
            architecture: String::new(),
            pipeline: String::new(),
            file: file.into(),
            format: if gguf { "GGUF" } else { "Safetensors" },
            model,
            weights,
            ram,
            vram,
            options,
        })
    }
}

#[derive(Deserialize)]
pub struct Lookup {
    model: String,
}
fn parse(source: &str) -> ApiResult<(String, Option<String>)> {
    let source = source.trim();
    let path = source
        .strip_prefix("https://huggingface.co/")
        .unwrap_or(source)
        .trim_end_matches('/');
    let parts: Vec<_> = path.split('/').collect();
    let (owner, name, file) = match parts.as_slice() {
        [a, b] | [a, b, "tree", "main"] => (*a, *b, None),
        [a, b, "blob" | "resolve", "main", file] if valid_gguf(file) => {
            (*a, *b, Some(file.to_string()))
        }
        _ => {
            return Err(bad(
                "Gunakan URL huggingface.co/pemilik/model atau link file GGUF di main.",
            ));
        }
    };
    let valid = regex::Regex::new(r"^[A-Za-z0-9_][A-Za-z0-9_.-]{0,95}$").unwrap();
    if [owner, name].iter().any(|x| {
        !valid.is_match(x) || x.ends_with(['.', '-']) || x.contains("..") || x.contains("--")
    }) {
        return Err(bad("ID model Hugging Face tidak valid."));
    }
    Ok((format!("{owner}/{name}"), file))
}

pub(crate) fn valid_gguf(file: &str) -> bool {
    safe_gguf(file) && !file.to_ascii_lowercase().contains("mmproj")
}

fn safe_gguf(file: &str) -> bool {
    let lower = file.to_ascii_lowercase();
    lower.ends_with(".gguf")
        && !lower.contains("-of-")
        && !lower.contains("imatrix")
        && !lower.split(['-', '_', '.']).any(|part| {
            matches!(
                part,
                "mtp"
                    | "draft"
                    | "projector"
                    | "adapter"
                    | "lora"
                    | "vocab"
                    | "tokenizer"
                    | "assistant"
            )
        })
        && !lower.contains("..")
        && file.len() <= 128
        && file.as_bytes()[0].is_ascii_alphanumeric()
        && file
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
}

pub(crate) fn valid_projector(file: &str) -> bool {
    let name = file.to_ascii_lowercase();
    name.starts_with("mmproj")
        && matches!(name.as_bytes().get(6), Some(b'-' | b'_' | b'.'))
        && file.len() <= 128
        && !name.contains("audio")
        && safe_gguf(file)
}

// Only consider projectors alongside the selected weight in the same snapshot.
// Avoid matching audio-only encoders or treating an unrelated GGUF as a projector.
fn vision_projector<'a>(data: &'a Value, weight: &str) -> Option<(&'a str, u64)> {
    let vision = detect_task(data).ok() == Some("vision")
        || data["tags"]
            .as_array()
            .is_some_and(|tags| tags.iter().any(|t| t == "image-text-to-text"));
    if !vision
        && data["pipeline_tag"]
            .as_str()
            .is_some_and(|t| !matches!(t, "" | "text-generation"))
    {
        return None;
    }
    let weight = weight.to_ascii_lowercase();
    data["siblings"]
        .as_array()?
        .iter()
        .filter_map(|v| Some((v["rfilename"].as_str()?, v["size"].as_u64()?)))
        .filter(|(name, size)| *size > 0 && valid_projector(name))
        .filter(|(name, _)| {
            // Some conversions (e.g. SmolVLM) omit pipeline_tag. In that case
            // require the projector to name the same model as the weight.
            let lower = name.to_ascii_lowercase();
            let stem = lower[6..lower.len() - 5].trim_matches(['-', '_', '.']);
            let precision = |s: &str| {
                matches!(s, "f16" | "bf16" | "f32" | "fp16" | "fp32")
                    || s.starts_with('q') && s.as_bytes().get(1).is_some_and(u8::is_ascii_digit)
            };
            let model = stem
                .rsplit_once(['-', '.'])
                .filter(|(_, p)| precision(p))
                .map_or(stem, |(id, _)| id);
            (vision && (stem.is_empty() || precision(stem)))
                || (!model.is_empty()
                    && weight
                        .strip_prefix(model)
                        .is_some_and(|rest| rest.starts_with(['-', '_', '.'])))
        })
        .min_by_key(|(name, size)| {
            let lower = name.to_ascii_lowercase();
            let precision = ["f16", "bf16", "f32", "q8", "q4"]
                .iter()
                .position(|p| lower.split(['-', '_', '.']).any(|part| part == *p))
                .unwrap_or(5);
            (precision, *size)
        })
}

// Hub tags describe the advertised task. They can be absent or broader than
// the model's actual inputs, so prefer explicit architecture information.
fn detect_task(data: &Value) -> ApiResult<&'static str> {
    let config = &data["config"];
    let tag = data["pipeline_tag"].as_str().unwrap_or("");
    let arch = config["architectures"][0].as_str().unwrap_or("");
    let family = config["model_type"].as_str().unwrap_or("");
    if config["auto_map"]
        .as_object()
        .is_some_and(|m| !m.is_empty())
    {
        return Err(bad(
            "Model menyertakan kode kustom. Pilih versi Transformers standar atau GGUF tanpa kode Python tambahan.",
        ));
    }
    if arch == "WhisperForConditionalGeneration" || family == "whisper" {
        return Ok("speech");
    }
    if matches!(tag, "text-classification" | "sentiment-analysis")
        || arch.ends_with("ForSequenceClassification")
    {
        return Ok("classification");
    }
    if tag == "image-classification" || arch.ends_with("ForImageClassification") {
        return Ok("image-classification");
    }
    if matches!(tag, "feature-extraction" | "sentence-similarity") {
        return Ok("embedding");
    }
    if matches!(
        tag,
        "text2text-generation" | "translation" | "summarization"
    ) || matches!(
        family,
        "t5" | "mt5" | "bart" | "mbart" | "marian" | "pegasus"
    ) || matches!(
        arch,
        "T5ForConditionalGeneration"
            | "MT5ForConditionalGeneration"
            | "BartForConditionalGeneration"
    ) {
        return Ok("seq2seq");
    }
    if matches!(
        tag,
        "image-text-to-text"
            | "image-to-text"
            | "any-to-any"
            | "video-text-to-text"
            | "visual-question-answering"
    ) || config.get("vision_config").is_some_and(Value::is_object)
        || arch.ends_with("ForConditionalGeneration")
            && (arch.contains("VL")
                || arch.contains("Gemma")
                || arch.contains("Llava")
                || arch.contains("Vision"))
        || arch.ends_with("ForImageTextToText")
    {
        return Ok("vision");
    }
    if tag == "text-generation"
        || arch.ends_with("ForCausalLM")
        || arch.ends_with("LMHeadModel")
        || (tag.is_empty()
            && matches!(
                family,
                "llama" | "mistral" | "qwen2" | "qwen3" | "gemma" | "gemma2" | "phi3" | "gpt2"
            ))
    {
        return Ok("chat");
    }
    Err(bad(format!(
        "Belum ada runtime yang sesuai untuk tugas {} ({}). Pilih model percakapan, visi, Whisper, klasifikasi, embedding teks atau GGUF.",
        if tag.is_empty() { "tanpa label" } else { tag },
        if arch.is_empty() {
            "arsitektur tidak diketahui"
        } else {
            arch
        }
    )))
}
fn from_hub(repo: &str, file: Option<&str>, data: &Value) -> ApiResult<Plan> {
    if data["private"] == true {
        return Err(bad("Repo privat belum didukung."));
    }
    let rev = data["sha"]
        .as_str()
        .filter(|v| v.len() == 40 && v.bytes().all(|c| c.is_ascii_hexdigit()))
        .ok_or_else(|| bad("Revisi model tidak tersedia."))?;
    let files = data["siblings"]
        .as_array()
        .ok_or_else(|| bad("Daftar berkas model tidak tersedia."))?;
    let items = files
        .iter()
        .filter_map(|v| Some((v["rfilename"].as_str()?, v["size"].as_u64()?)));
    let best = items
        .clone()
        .filter(|(name, size)| valid_gguf(name) && *size > 0 && file.is_none_or(|f| f == *name))
        .min_by_key(|(name, size)| {
            let name = name.to_ascii_lowercase();
            (
                ["q4_k_m", "q4_k_s", "q4_0", "q5_k_m", "q8_0"]
                    .iter()
                    .position(|q| name.contains(q))
                    .unwrap_or(5),
                *size,
            )
        });
    if let Some((name, size)) = best {
        let (projector, extra) =
            vision_projector(data, name).map_or((None, 0), |(p, bytes)| (Some(p), bytes));
        return Plan::build(
            repo,
            rev,
            name,
            size.saturating_add(extra) as f64 / GIB,
            true,
            projector,
        );
    }
    if file.is_some() {
        return Err(bad("File GGUF tunggal tidak ditemukan di main."));
    }
    let task = detect_task(data)?;
    let mut total = 0u64;
    let mut first = "";
    for (name, size) in items {
        if !name.contains('/')
            && (name == "model.safetensors"
                || (name.starts_with("model-") && name.ends_with(".safetensors")))
        {
            if first.is_empty() {
                first = name;
            }
            total = total.saturating_add(size);
        }
    }
    if total == 0 {
        return Err(bad(
            "Tidak ada bobot Safetensors standar atau GGUF tunggal. File GGUF terpisah belum didukung.",
        ));
    }
    let mut plan = Plan::build(repo, rev, first, total as f64 / GIB, false, None)?;
    plan.task = task;
    plan.architecture = data["config"]["architectures"][0]
        .as_str()
        .unwrap_or("")
        .into();
    plan.pipeline = data["pipeline_tag"].as_str().unwrap_or("").into();
    Ok(plan)
}
pub fn preset(source: &str) -> Option<Plan> {
    let &(repo, params, _) = PRESETS.iter().find(|m| m.0 == source)?;
    Plan::build(repo, "", "Q4_K_M", params * 0.6e9 / GIB, true, None).ok()
}
pub async fn resolve(st: &Shared, source: &str) -> ApiResult<Plan> {
    if let Some(p) = preset(source) {
        return Ok(p);
    }
    let (repo, file) = parse(source)?;
    let data = hf_hub::metadata(st, &repo, None).await?;
    let plan = from_hub(&repo, file.as_deref(), &data)?;
    Ok(with_access(st, plan, &data).await)
}

async fn with_access(st: &Shared, mut plan: Plan, data: &Value) -> Plan {
    if !matches!(
        data.get("gated"),
        None | Some(Value::Null) | Some(Value::Bool(false))
    ) {
        plan.access = Some(hf_hub::access(st, &plan.repo, &plan.revision, &plan.file).await);
        if plan.format == "GGUF" && plan.projector.is_none() {
            // The original download and Ollama's imported copy coexist on disk.
            for choice in &mut plan.options {
                choice.disk += (plan.weights.ceil() as u32).div_ceil(10) * 10;
            }
        }
    }
    plan
}
pub async fn plan(State(st): State<Shared>, Json(req): Json<Lookup>) -> ApiResult<Json<Plan>> {
    resolve(&st, &req.model).await.map(Json)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_public_hub_paths_and_safe_file_names() {
        assert_eq!(
            parse("https://huggingface.co/demo/test/blob/main/M.Q4_K_M.gguf").unwrap(),
            ("demo/test".into(), Some("M.Q4_K_M.gguf".into()))
        );
        for bad in [
            "https://other.test/x/y",
            "x/../y",
            "x/';ls",
            "x/y?token=test",
            "x/y/blob/main/$(id).gguf",
            "x/y/resolve/main/part-00001-of-00002.gguf",
        ] {
            assert!(parse(bad).is_err());
        }
    }
    #[test]
    fn select_single_gguf_prefer_q4_or_explicit_and_filter_zones() {
        let mut data = json!({"sha":"a".repeat(40),"siblings":[
            {"rfilename":"model-Q8_0.gguf","size":8_000_000_000u64},
            {"rfilename":"mmproj-Q4_K_M.gguf","size":1024},
            {"rfilename":"mtp-gemma-Q4_K_M.gguf","size":55_000_000},
            {"rfilename":"model-Q4_K_M.gguf","size":4_000_000_000u64}]});
        let plan = from_hub("demo/test", None, &data).unwrap();
        assert_eq!(plan.model, "hf.co/demo/test:model-Q4_K_M.gguf");
        assert!(
            plan.options
                .iter()
                .any(|c| c.gpu == "NVIDIA T4" && c.zones.contains(&"asia-southeast2-a".to_owned()))
        );
        assert!(
            plan.options
                .iter()
                .all(|c| c.gpu.is_empty() || !c.zones.contains(&"asia-southeast2-c".to_owned()))
        );
        assert!(
            from_hub("demo/test", Some("model-Q8_0.gguf"), &data)
                .unwrap()
                .weights
                > plan.weights
        );
        data["private"] = json!(true);
        assert!(from_hub("demo/test", None, &data).is_err());
    }
    #[test]
    fn vision_gguf_pairs_the_weight_with_one_projector_and_budgets_both() {
        let mut data = json!({"sha":"a".repeat(40), "pipeline_tag":"image-text-to-text","siblings":[
            {"rfilename":"gemma-4-E4B-it-Q4_K_M.gguf","size":4977171584u64},
            {"rfilename":"mmproj-BF16.gguf","size":991552320},
            {"rfilename":"mmproj-F16.gguf","size":990372672},
            {"rfilename":"mmproj-F32.gguf","size":1912464192},
            {"rfilename":"mmproj-wrong-model-F16.gguf","size":6000}
        ]});
        let repo = "unsloth/gemma-4-E4B-it-GGUF";
        let plan = from_hub(repo, None, &data).unwrap();
        assert_eq!(plan.task, "vision");
        assert_eq!(plan.projector.as_deref(), Some("mmproj-F16.gguf"));
        assert_eq!(plan.weights * GIB, 5967544256.0);
        assert!(
            plan.options
                .iter()
                .any(|c| c.machine == "e2-standard-8" && c.disk == 40)
        );
        assert!(plan.options.iter().all(|c| c.ram >= plan.ram && c.ram > 8));
        let explicit = from_hub(repo, Some(&plan.file), &data).unwrap();
        assert_eq!(explicit.projector, plan.projector);
        data["siblings"].as_array_mut().unwrap().truncate(1);
        assert_eq!(from_hub(repo, None, &data).unwrap().task, "chat");
        for bad in [
            "mmproj-../x.gguf",
            "mmproj-00001-of-00002.gguf",
            "mmproj-audio.gguf",
            "mmproj-';.gguf",
            "mmproj/vision.gguf",
            "other.gguf",
        ] {
            assert!(!valid_projector(bad));
        }
    }

    #[test]
    fn untagged_gguf_requires_a_matching_named_projector() {
        let mut data = json!({"sha":"b".repeat(40),"siblings":[
            {"rfilename":"SmolVLM-256M-Instruct-Q8_0.gguf","size":175054528},
            {"rfilename":"mmproj-SmolVLM-256M-Instruct-f16.gguf","size":190031616},
            {"rfilename":"mmproj.gguf","size":1000}
        ]});
        let plan = from_hub("org/smol", None, &data).unwrap();
        assert_eq!(plan.task, "vision");
        assert_eq!(
            plan.projector.as_deref(),
            Some("mmproj-SmolVLM-256M-Instruct-f16.gguf")
        );
        data["siblings"][1]["rfilename"] = json!("mmproj-SmolVLM-500M-Instruct-f16.gguf");
        assert_eq!(from_hub("org/smol", None, &data).unwrap().task, "chat");
    }
    #[test]
    fn selects_runtime_from_architecture_and_task() {
        for (tag, arch, task) in [
            ("any-to-any", "Gemma4ForConditionalGeneration", "vision"),
            (
                "image-text-to-text",
                "Qwen2_5_VLForConditionalGeneration",
                "vision",
            ),
            ("", "MistralForCausalLM", "chat"),
            (
                "automatic-speech-recognition",
                "WhisperForConditionalGeneration",
                "speech",
            ),
            (
                "text-classification",
                "BertForSequenceClassification",
                "classification",
            ),
            (
                "image-classification",
                "ViTForImageClassification",
                "image-classification",
            ),
            ("sentence-similarity", "BertModel", "embedding"),
            ("", "T5ForConditionalGeneration", "seq2seq"),
        ] {
            let data = json!({"sha":"a".repeat(40),"pipeline_tag":tag,"config":{"architectures":[arch]},
                "siblings":[{"rfilename":"model.safetensors","size":15_992_595_884u64}]});
            let plan = from_hub("demo/test", None, &data).unwrap();
            assert_eq!(plan.task, task);
            assert_eq!(plan.architecture, arch);
            assert!(plan.options.iter().any(|o| o.gpu == "NVIDIA L4"));
        }
        assert!(detect_task(&json!({"pipeline_tag":"text-to-image"})).is_err());
        assert!(detect_task(&json!({"pipeline_tag":"text-generation","config":{"auto_map":{"AutoModel":"custom.Class"}}})).is_err());
    }
    #[test]
    fn safetensors_sum_shards_and_avoid_undersized_gpus() {
        let mut data = json!({"sha":"b".repeat(40),"pipeline_tag":"text-generation","siblings":[
            {"rfilename":"model-00001-of-00002.safetensors","size":12_000_000_000u64},
            {"rfilename":"model-00002-of-00002.safetensors","size":10_000_000_000u64},
            {"rfilename":"old/model.safetensors","size":99_000_000_000u64}]});
        let plan = from_hub("demo/test", None, &data).unwrap();
        assert!(plan.weights > 20.0 && plan.weights < 21.0);
        assert!(
            plan.options
                .iter()
                .all(|c| c.gpu == "NVIDIA A100" && c.disk >= 110)
        );
        data["siblings"][0]["size"] = json!(50_000_000_000u64);
        assert!(from_hub("demo/test", None, &data).is_err());
    }
}
