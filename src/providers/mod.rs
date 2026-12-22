pub mod rule34;
pub mod pixiv;

use crate::net::HttpEngine;
use async_trait::async_trait;

#[derive(Debug, Clone)]
pub struct MediaItem {
    pub id: String,
    pub title: String,
    pub site: String,
    pub tags: String,
    pub source_url: String,
    pub thumb_url: String,
}

#[derive(Debug, Clone)]
pub struct SearchResult {
    pub items: Vec<MediaItem>,
    pub total: Option<u64>,
    pub mode_note: String,
}

#[derive(Debug, Clone)]
pub struct PixivOptions {
    pub mode: String,      // all | safe | r18
    pub work_type: String, // all | illust | manga
    pub order: String,     // date_d | date
}

impl Default for PixivOptions {
    fn default() -> Self {
        Self {
            mode: "all".to_string(),
            work_type: "all".to_string(),
            order: "date_d".to_string(),
        }
    }
}

#[async_trait]
pub trait SiteProvider: Send + Sync {
    fn key(&self) -> &'static str;
    fn display_name(&self) -> &'static str;
    async fn search(&self, http: &HttpEngine, query: &str, page: usize) -> Result<SearchResult, String>;
}
