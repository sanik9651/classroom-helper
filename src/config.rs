use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default = "default_open_browser")]
    pub open_browser: bool,
    #[serde(default)]
    pub google: GoogleConfig,
    #[serde(default)]
    pub ai: AiConfig,
    #[serde(default)]
    pub student: StudentConfig,
    #[serde(default)]
    pub textbooks: TextbooksConfig,
}

fn default_port() -> u16 {
    8080
}

fn default_open_browser() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GoogleConfig {
    pub client_id: String,
    pub client_secret: String,
    #[serde(default = "default_redirect_port")]
    pub redirect_port: u16,
    #[serde(default = "default_tokens_path")]
    pub tokens_path: String,
}

impl Default for GoogleConfig {
    fn default() -> Self {
        Self {
            client_id: String::new(),
            client_secret: String::new(),
            redirect_port: default_redirect_port(),
            tokens_path: default_tokens_path(),
        }
    }
}

fn default_redirect_port() -> u16 {
    8765
}

fn default_tokens_path() -> String {
    "data/google_tokens.json".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiConfig {
    /// "agy", "gemini", or "openai_compatible"
    #[serde(default = "default_provider")]
    pub provider: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default = "default_model")]
    pub model: String,
    #[serde(default = "default_openai_base_url")]
    pub openai_base_url: String,
    #[serde(default)]
    pub auto_solve: bool,
    /// Optional backup OpenAI-compatible provider (e.g. OpenRouter) used if primary fails (503 high demand)
    #[serde(default)]
    pub backup_api_key: String,
    #[serde(default = "default_backup_model")]
    pub backup_model: String,
    #[serde(default = "default_backup_base_url")]
    pub backup_base_url: String,
}

fn default_backup_model() -> String {
    "qwen/qwen2.5-vl-72b-instruct:free".to_string()
}

fn default_backup_base_url() -> String {
    "https://openrouter.ai/api/v1".to_string()
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            provider: default_provider(),
            api_key: String::new(),
            model: default_model(),
            openai_base_url: default_openai_base_url(),
            auto_solve: false,
            backup_api_key: String::new(),
            backup_model: default_backup_model(),
            backup_base_url: default_backup_base_url(),
        }
    }
}

fn default_provider() -> String {
    "agy".to_string()
}

fn default_model() -> String {
    "gemini-4-hydrogen-medium".to_string()
}

fn default_openai_base_url() -> String {
    "https://api.openai.com/v1".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StudentConfig {
    #[serde(default = "default_grade")]
    pub grade: u8,
    /// "uk" or "ru"
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(default = "default_style")]
    pub style_note: String,
}

impl Default for StudentConfig {
    fn default() -> Self {
        Self {
            grade: default_grade(),
            language: default_language(),
            style_note: default_style(),
        }
    }
}

fn default_grade() -> u8 {
    11
}

fn default_language() -> String {
    "uk".to_string()
}

fn default_style() -> String {
    "Пиши как старательный ученик 11 класса: понятно, без вузовских методов, без лишней воды и шаблонных ИИ-фраз.".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TextbooksConfig {
    #[serde(default = "default_textbooks_dir")]
    pub directory: String,
    /// Map of keyword in course name (lowercase) -> PDF filename in directory
    #[serde(default)]
    pub subject_map: HashMap<String, String>,
    /// Map of PDF filename -> paragraph offset (e.g. algebra_11.pdf -> 1 means 15.2 in school book = 16.2 in PDF)
    #[serde(default = "default_paragraph_offsets")]
    pub paragraph_offsets: HashMap<String, i32>,
}

fn default_paragraph_offsets() -> HashMap<String, i32> {
    HashMap::new()
}

impl Default for TextbooksConfig {
    fn default() -> Self {
        let mut map = HashMap::new();
        map.insert("алгебра".to_string(), "algebra_11.pdf".to_string());
        map.insert("геометрія".to_string(), "geometriya_11.pdf".to_string());
        map.insert("геометрия".to_string(), "geometriya_11.pdf".to_string());
        map.insert("фізика".to_string(), "fizika_11.pdf".to_string());
        map.insert("физика".to_string(), "fizika_11.pdf".to_string());
        Self {
            directory: default_textbooks_dir(),
            subject_map: map,
            paragraph_offsets: default_paragraph_offsets(),
        }
    }
}

fn default_textbooks_dir() -> String {
    "textbooks".to_string()
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            port: default_port(),
            open_browser: default_open_browser(),
            google: GoogleConfig::default(),
            ai: AiConfig::default(),
            student: StudentConfig::default(),
            textbooks: TextbooksConfig::default(),
        }
    }
}

impl AppConfig {
    pub fn load_or_create(path: &Path) -> Result<Self> {
        let mut cfg = if path.exists() {
            let raw = fs::read_to_string(path)
                .with_context(|| format!("Failed to read config file {}", path.display()))?;
            toml::from_str(&raw)
                .with_context(|| format!("Failed to parse TOML in {}", path.display()))?
        } else {
            let cfg = Self::default();
            cfg.save(path)?;
            cfg
        };
        cfg.apply_env_overrides();
        Ok(cfg)
    }

    pub fn apply_env_overrides(&mut self) {
        if let Ok(v) = std::env::var("AI_PROVIDER") {
            if !v.trim().is_empty() { self.ai.provider = v.trim().to_string(); }
        }
        if let Ok(v) = std::env::var("GEMINI_API_KEY") {
            if !v.trim().is_empty() {
                self.ai.api_key = v.trim().to_string();
                if self.ai.provider == "agy" {
                    self.ai.provider = "gemini".to_string();
                }
            }
        }
        if let Ok(v) = std::env::var("AI_MODEL") {
            if !v.trim().is_empty() { self.ai.model = v.trim().to_string(); }
        }
        if let Ok(v) = std::env::var("BACKUP_API_KEY") {
            if !v.trim().is_empty() { self.ai.backup_api_key = v.trim().to_string(); }
        }
        if let Ok(v) = std::env::var("BACKUP_MODEL") {
            if !v.trim().is_empty() { self.ai.backup_model = v.trim().to_string(); }
        }
        if let Ok(v) = std::env::var("GOOGLE_CLIENT_ID") {
            if !v.trim().is_empty() { self.google.client_id = v.trim().to_string(); }
        }
        if let Ok(v) = std::env::var("GOOGLE_CLIENT_SECRET") {
            if !v.trim().is_empty() { self.google.client_secret = v.trim().to_string(); }
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let content = toml::to_string_pretty(self)?;
        fs::write(path, content)?;
        Ok(())
    }

    pub fn ensure_dirs(&self) -> Result<()> {
        fs::create_dir_all("data")?;
        fs::create_dir_all("data/attachments")?;
        fs::create_dir_all(&self.textbooks.directory)?;
        if let Some(parent) = PathBuf::from(&self.google.tokens_path).parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        Ok(())
    }
}
