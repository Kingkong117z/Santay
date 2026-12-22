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

#[async_trait]
pub trait SiteProvider: Send + Sync {
    fn key(&self) -> &'static str;
    fn display_name(&self) -> &'static str;
    async fn search(&self, http: &HttpEngine, query: &str, page: usize) -> Result<Vec<MediaItem>, String>;
}
