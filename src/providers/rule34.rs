use super::{MediaItem, SiteProvider};
use crate::net::HttpEngine;
use async_trait::async_trait;
use serde::Deserialize;

pub struct Rule34Provider;

#[derive(Debug, Deserialize)]
struct R34Post {
    id: u64,
    tags: Option<String>,
    file_url: Option<String>,
}

#[async_trait]
impl SiteProvider for Rule34Provider {
    fn key(&self) -> &'static str { "rule34" }
    fn display_name(&self) -> &'static str { "Rule34" }

    async fn search(&self, http: &HttpEngine, query: &str, page: usize) -> Result<Vec<MediaItem>, String> {
        let encoded = urlencoding::encode(query.trim());
        let pid = page.saturating_sub(1);
        let url = format!(
            "https://api.rule34.xxx/index.php?page=dapi&s=post&q=index&json=1&limit=20&pid={}&tags={}",
            pid, encoded
        );
        let raw = http.get_text("rule34", &url, "https://rule34.xxx/").await?;
        if raw.trim().is_empty() || raw.trim() == "[]" {
            return Ok(vec![]);
        }
        let posts: Vec<R34Post> = serde_json::from_str(&raw)
            .map_err(|e| format!("Gagal parse JSON Rule34: {}", e))?;

        Ok(posts
            .into_iter()
            .map(|p| MediaItem {
                id: p.id.to_string(),
                title: format!("Rule34 #{}", p.id),
                site: "Rule34".to_string(),
                tags: p.tags.unwrap_or_default(),
                source_url: p.file_url.unwrap_or_default(),
            })
            .collect())
    }
}
