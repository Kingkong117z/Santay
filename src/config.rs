use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SiteCookie {
    pub user_agent: String,
    pub cookie_header: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub privacy_blur: bool,
    #[serde(default)]
    pub global_mute: bool,
    #[serde(default)]
    pub muted_sites: Vec<String>,
    #[serde(default = "default_collection_order")]
    pub collection_site_order: Vec<String>,
    pub items_per_page: usize,
    pub default_user_agent: String,
    pub rule34_user_id: String,
    pub rule34_api_key: String,
    pub site_cookies: HashMap<String, SiteCookie>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            privacy_blur: true,
            global_mute: true,
            muted_sites: Vec::new(),
            collection_site_order: default_collection_order(),
            items_per_page: 20,
            default_user_agent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36 Edg/131.0.0.0".to_string(),
            rule34_user_id: String::new(),
            rule34_api_key: String::new(),
            site_cookies: HashMap::new(),
        }
    }
}

pub fn app_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn data_dir() -> PathBuf {
    let dir = app_dir().join("data");
    let _ = fs::create_dir_all(&dir);
    dir
}

pub fn cache_dir() -> PathBuf {
    let dir = app_dir().join("cache").join("thumbs");
    let _ = fs::create_dir_all(&dir);
    dir
}

pub fn config_path() -> PathBuf {
    data_dir().join("config.json")
}

pub fn load_config() -> AppConfig {
    let path = config_path();
    if let Ok(raw) = fs::read_to_string(path) {
        if let Ok(cfg) = serde_json::from_str::<AppConfig>(&raw) {
            return cfg;
        }
    }
    let cfg = AppConfig::default();
    save_config(&cfg);
    cfg
}

pub fn save_config(cfg: &AppConfig) {
    let path = config_path();
    if let Ok(raw) = serde_json::to_string_pretty(cfg) {
        let _ = fs::write(path, raw);
    }
}


pub fn default_collection_order() -> Vec<String> {
    vec![
        "rule34".into(),
        "pixiv".into(),
        "nhentai".into(),
        "hitomi".into(),
        "rule34video".into(),
        "pawchive".into(),
    ]
}
