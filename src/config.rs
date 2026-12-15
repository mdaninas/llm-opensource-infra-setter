//! Konfigurasi dari environment variable (file .env dibaca otomatis bila ada).

use std::{env, fs, path::PathBuf};

#[derive(Clone, Debug)]
pub struct Config {
    pub app_name: String,
    pub bind: String,
    pub data_dir: PathBuf,
    pub app_password: String,
    pub secret_key: String,
    pub session_hours: u64,
    pub cookie_secure: bool,
    pub trust_proxy: bool,
    pub request_timeout_s: u64,
    pub connect_timeout_s: u64,

    pub hf_base_url: String,
    pub hf_default_models: String,
    pub hf_token_set: bool,
    pub vllm_base_url: String,
    pub openai_base_url: String,
    pub openai_key_set: bool,

    pub gcp_enable_power: bool,
    pub gcp_fake: bool,
    pub starter_url: String,
    pub auto_stop_default_min: u64,
}

fn s(name: &str, default: &str) -> String {
    env::var(name)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| default.to_string())
}

fn b(name: &str, default: bool) -> bool {
    match env::var(name) {
        Ok(v) if !v.trim().is_empty() => {
            matches!(
                v.trim().to_lowercase().as_str(),
                "1" | "true" | "yes" | "on" | "y"
            )
        }
        _ => default,
    }
}

fn n(name: &str, default: u64) -> u64 {
    env::var(name)
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(default)
}

impl Config {
    pub fn from_env() -> Self {
        let _ = dotenvy::dotenv();
        let data_dir = PathBuf::from(s("DATA_DIR", "./data"));
        fs::create_dir_all(&data_dir).expect("tidak bisa membuat DATA_DIR");

        // Secret untuk tanda tangan cookie: dari env, atau dibuat sekali lalu disimpan.
        let mut secret_key = s("SECRET_KEY", "");
        if secret_key.is_empty() {
            let f = data_dir.join(".secret_key");
            secret_key = match fs::read_to_string(&f) {
                Ok(k) if !k.trim().is_empty() => k.trim().to_string(),
                _ => {
                    let k = hex::encode(rand::random::<[u8; 32]>());
                    let _ = fs::write(&f, &k);
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        let _ = fs::set_permissions(&f, fs::Permissions::from_mode(0o600));
                    }
                    k
                }
            };
        }

        Config {
            app_name: s("APP_NAME", "LLM Test Dashboard"),
            bind: s("BIND", "127.0.0.1:8080"),
            data_dir,
            app_password: s("APP_PASSWORD", ""),
            secret_key,
            session_hours: n("SESSION_HOURS", 168),
            cookie_secure: b("COOKIE_SECURE", false),
            trust_proxy: b("TRUST_PROXY", false),
            request_timeout_s: n("REQUEST_TIMEOUT", 600),
            connect_timeout_s: n("CONNECT_TIMEOUT", 15),

            hf_base_url: s("HF_BASE_URL", "https://router.huggingface.co/v1"),
            hf_default_models: s(
                "HF_DEFAULT_MODELS",
                "openai/gpt-oss-20b,Qwen/Qwen3-8B,meta-llama/Llama-3.1-8B-Instruct,deepseek-ai/DeepSeek-R1",
            ),
            hf_token_set: !s("HF_TOKEN", "").is_empty(),
            vllm_base_url: s("VLLM_BASE_URL", ""),
            openai_base_url: s("OPENAI_BASE_URL", "https://api.openai.com/v1"),
            openai_key_set: !s("OPENAI_API_KEY", "").is_empty(),

            gcp_enable_power: b("GCP_ENABLE_POWER", true),
            gcp_fake: b("GCP_FAKE", false),
            starter_url: s("STARTER_URL", ""),
            auto_stop_default_min: n("AUTO_STOP_DEFAULT_MIN", 60),
        }
    }

    pub fn auth_enabled(&self) -> bool {
        !self.app_password.is_empty()
    }
}
