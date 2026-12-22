use super::{MediaItem, SearchResult, SiteProvider};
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

fn extract_attr(tag: &str, attr: &str) -> Option<String> {
    let needle = format!("{}=\"", attr);
    let start = tag.find(&needle)? + needle.len();
    let rest = &tag[start..];
    let end = rest.find('"')?;
    Some(rest[..end].replace("&amp;", "&"))
}

fn parse_rule34_html(html: &str) -> Vec<MediaItem> {
    let mut items = Vec::new();
    let mut cursor = html;

    while let Some(pos) = cursor.find("class=\"thumb\"") {
        let after = &cursor[pos..];
        let block_end = after.find("</span>").unwrap_or(after.len().min(1200));
        let block = &after[..block_end];

        let id = extract_attr(block, "id")
            .unwrap_or_default()
            .trim_start_matches('p')
            .to_string();

        if !id.is_empty() && items.len() < 20 {
            let mut thumb = extract_attr(block, "src").unwrap_or_default();
            if thumb.starts_with("//") {
                thumb = format!("https:{}", thumb);
            }
            let tags = extract_attr(block, "title").unwrap_or_default();
            items.push(MediaItem {
                title: format!("#{}", id),
                source_url: format!("https://rule34.xxx/index.php?page=post&s=view&id={}", id),
                id,
                site: "rule34".to_string(),
                tags,
                thumb_url: thumb,
            });
        }

        cursor = &after[block_end..];
    }

    items
}

#[async_trait]
impl SiteProvider for Rule34Provider {
    fn key(&self) -> &'static str { "rule34" }
    fn display_name(&self) -> &'static str { "Rule34" }

    async fn search(&self, http: &HttpEngine, query: &str, page: usize) -> Result<SearchResult, String> {
        let cfg = http.config();
        let encoded = urlencoding::encode(query.trim());
        let has_api = !cfg.rule34_user_id.trim().is_empty() && !cfg.rule34_api_key.trim().is_empty();

        if has_api {
            let pid = page.saturating_sub(1);
            let url = format!(
                "https://api.rule34.xxx/index.php?page=dapi&s=post&q=index&json=1&limit=20&pid={}&tags={}&user_id={}&api_key={}",
                pid,
                encoded,
                urlencoding::encode(cfg.rule34_user_id.trim()),
                urlencoding::encode(cfg.rule34_api_key.trim())
            );
            let raw = http.get_text("rule34", &url, "https://rule34.xxx/").await?;
            let trimmed = raw.trim();
            if trimmed.is_empty() || trimmed == "[]" {
                return Ok(SearchResult {
                    items: vec![],
                    total: Some(0),
                    mode_note: "Mode API".to_string(),
                });
            }
            let posts: Vec<R34Post> = serde_json::from_str(trimmed)
                .map_err(|e| format!("Gagal parse JSON Rule34: {}", e))?;

            let items = posts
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
                .collect();

            return Ok(SearchResult {
                items,
                total: None,
                mode_note: "Mode API".to_string(),
            });
        }

        // Mode Web HTML (tanpa API Key; opsional pakai cookie login di Pengaturan)
        let pid = page.saturating_sub(1) * 42;
        let url = format!(
            "https://rule34.xxx/index.php?page=post&s=list&tags={}&pid={}",
            encoded, pid
        );
        let html = http.get_text("rule34", &url, "https://rule34.xxx/").await?;
        let items = parse_rule34_html(&html);

        Ok(SearchResult {
            items,
            total: None,
            mode_note: "Mode Web (tanpa API)".to_string(),
        })
    }
}
