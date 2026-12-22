use super::{MediaItem, SiteProvider};
use crate::net::HttpEngine;
use async_trait::async_trait;
use serde::Deserialize;

pub struct PixivProvider;

#[derive(Debug, Deserialize)]
struct PixivResponse {
    body: Option<PixivBody>,
}

#[derive(Debug, Deserialize)]
struct PixivBody {
    #[serde(rename = "illustManga")]
    illust_manga: Option<PixivIllustManga>,
}

#[derive(Debug, Deserialize)]
struct PixivIllustManga {
    data: Option<Vec<PixivItem>>,
}

#[derive(Debug, Deserialize)]
struct PixivItem {
    id: Option<String>,
    title: Option<String>,
    tags: Option<Vec<String>>,
    url: Option<String>,
}

#[async_trait]
impl SiteProvider for PixivProvider {
    fn key(&self) -> &'static str { "pixiv" }
    fn display_name(&self) -> &'static str { "Pixiv" }

    async fn search(&self, http: &HttpEngine, query: &str, page: usize) -> Result<Vec<MediaItem>, String> {
        let q = if query.trim().is_empty() { "original" } else { query.trim() };
        let encoded = urlencoding::encode(q);
        let url = format!(
            "https://www.pixiv.net/ajax/search/artworks/{}?word={}&order=date_d&mode=all&p={}&type=all",
            encoded, encoded, page.max(1)
        );
        let raw = http.get_text("pixiv", &url, "https://www.pixiv.net/").await?;
        let parsed: PixivResponse = serde_json::from_str(&raw)
            .map_err(|e| format!("Gagal parse JSON Pixiv (cek cookie PHPSESSID jika perlu): {}", e))?;

        let items = parsed
            .body
            .and_then(|b| b.illust_manga)
            .and_then(|m| m.data)
            .unwrap_or_default();

        Ok(items
            .into_iter()
            .take(20)
            .map(|it| {
                let id = it.id.unwrap_or_default();
                MediaItem {
                    source_url: format!("https://www.pixiv.net/artworks/{}", id),
                    thumb_url: it.url.unwrap_or_default(),
                    id,
                    title: it.title.unwrap_or_else(|| "Pixiv Artwork".to_string()),
                    site: "pixiv".to_string(),
                    tags: it.tags.unwrap_or_default().join(", "),
                }
            })
            .collect())
    }
}
