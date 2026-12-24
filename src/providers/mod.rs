pub mod rule34;
pub mod pixiv;

use crate::net::HttpEngine;
use async_trait::async_trait;

#[derive(Debug, Clone)]
pub struct MediaItem {
    pub id: String,
    pub title: String,
    pub meta: String,
    pub site: String,
    pub tags: String,
    pub source_url: String,
    pub thumb_url: String,
    pub view_url: String,
    pub download_url: String,
    pub is_video: bool,
    pub is_animated: bool,
    pub page_count: u32,
    pub likes: u64,
    pub bookmarks: u64,
    pub views: u64,
}

#[derive(Debug, Clone)]
pub struct SearchResult {
    pub items: Vec<MediaItem>,
    pub total: Option<u64>,
    pub mode_note: String,
}

#[derive(Debug, Clone)]
pub struct TagSuggestion {
    pub value: String,
    pub label: String,
}

#[derive(Debug, Clone)]
pub struct PixivOptions {
    pub mode: String,      // all | safe | r18
    pub work_type: String, // all | illust | manga
    pub order: String,     // date_d | date | popular_d
    pub s_mode: String,    // s_tag | s_tag_full | s_tc
    pub hide_ai: bool,
    pub stats_sort: String, // none | likes | bookmarks | views
    pub min_stat: u64,
}

impl Default for PixivOptions {
    fn default() -> Self {
        Self {
            mode: "all".to_string(),
            work_type: "all".to_string(),
            order: "date_d".to_string(),
            s_mode: "s_tag".to_string(),
            hide_ai: false,
            stats_sort: "none".to_string(),
            min_stat: 0,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Rule34Options {
    pub sort: String,   // id_desc | score_desc | id_asc
    pub rating: String, // all | safe | questionable | explicit
    pub media: String,  // all | image | video | gif
    pub ai: String,     // all | hide | only
}

impl Default for Rule34Options {
    fn default() -> Self {
        Self {
            sort: "id_desc".to_string(),
            rating: "all".to_string(),
            media: "all".to_string(),
            ai: "all".to_string(),
        }
    }
}

#[async_trait]
#[allow(dead_code)]
pub trait SiteProvider: Send + Sync {
    fn key(&self) -> &'static str;
    fn display_name(&self) -> &'static str;
    async fn search(&self, http: &HttpEngine, query: &str, page: usize) -> Result<SearchResult, String>;
}
