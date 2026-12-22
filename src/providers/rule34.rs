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
    preview_url: Option<String>,
    sample_url: Option<String>,
}

#[async_trait]
impl SiteProvider for Rule34Provider {
    fn key(&self) -> &'static str { "rule34" }
    fn display_name(&self) -> &'static str { "Rule34" }

    async fn search(&self, http: &HttpEngine, query: &str, page: usize) -> Result<Vec<MediaItem>, String> {
        let cfg = http.config();
        let encoded = urlencoding::encode(query.trim());
        let pid = page.saturating_sub(1);
        let mut url = format!(
            "https://api.rule34.xxx/index.php?page=dapi&s=post&q=index&json=1&limit=20&pid={}&tags={}",
            pid, encoded
        );
        if !cfg.rule34_user_id.trim().is_empty() && !cfg.rule34_api_key.trim().is_empty() {
            url.push_str(&format!(
                "&user_id={}&api_key={}",
                urlencoding::encode(cfg.rule34_user_id.trim()),
                urlencoding::encode(cfg.rule34_api_key.trim())
            ));
        }

        let raw = http.get_text("rule34", &url, "https://rule34.xxx/").await?;
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed == "[]" {
            return Ok(vec![]);
        }
        if trimmed.contains("Missing authentication") {
            return Err("Rule34 butuh User ID & API Key. Isi di menu Pengaturan lalu simpan.".to_string());
        }

        let posts: Vec<R34Post> = serde_json::from_str(trimmed)
            .map_err(|e| format!("Gagal parse JSON Rule34: {}", e))?;

        Ok(posts
            .into_iter()
            .map(|p| {
                let thumb = p.preview_url.or(p.sample_url).or_else(|| p.file_url.clone()).unwrap_or_default();
                MediaItem {
                    id: p.id.to_string(),
                    title: format!("#{}", p.id),
                    site: "rule34".to_string(),
                    tags: p.tags.unwrap_or_default(),
                    source_url: p.file_url.unwrap_or_default(),
                    thumb_url: thumb,
                }
            })
            .collect())
    }
}
