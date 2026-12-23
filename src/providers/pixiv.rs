use super::{MediaItem, PixivOptions, SearchResult, SiteProvider};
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
    total: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct PixivItem {
    id: Option<String>,
    title: Option<String>,
    tags: Option<Vec<String>>,
    url: Option<String>,
    #[serde(rename = "pageCount")]
    page_count: Option<u32>,
}

impl PixivProvider {
    pub async fn search_with_opts(
        &self,
        http: &HttpEngine,
        query: &str,
        page: usize,
        opts: &PixivOptions,
    ) -> Result<SearchResult, String> {
        let q = if query.trim().is_empty() { "original" } else { query.trim() };
        let encoded = urlencoding::encode(q);
        let mode = match opts.mode.as_str() {
            "safe" => "safe",
            "r18" => "r18",
            _ => "all",
        };
        let work_type = match opts.work_type.as_str() {
            "illust" => "illust",
            "manga" => "manga",
            _ => "all",
        };
        let order = match opts.order.as_str() {
            "date" => "date",
            _ => "date_d",
        };

        // Pixiv API mengembalikan ~60 karya per halaman (p=1 -> item 1..60).
        // Petakan halaman UI (20 item/hal) ke halaman API Pixiv + offset.
        let ui_page = page.max(1);
        let api_page = (ui_page - 1) / 3 + 1;
        let offset = ((ui_page - 1) % 3) * 20;

        let url = format!(
            "https://www.pixiv.net/ajax/search/artworks/{}?word={}&order={}&mode={}&p={}&type={}",
            encoded, encoded, order, mode, api_page, work_type
        );
        let raw = http.get_text("pixiv", &url, "https://www.pixiv.net/").await?;
        let parsed: PixivResponse = serde_json::from_str(&raw)
            .map_err(|e| format!("Gagal parse JSON Pixiv (cek cookie PHPSESSID untuk R-18): {}", e))?;

        let section = parsed.body.and_then(|b| b.illust_manga);
        let total = section.as_ref().and_then(|s| s.total);
        let items = section
            .and_then(|m| m.data)
            .unwrap_or_default()
            .into_iter()
            .skip(offset)
            .take(20)
            .map(|it| {
                let id = it.id.unwrap_or_default();
                let base_title = it.title.unwrap_or_else(|| "Pixiv Artwork".to_string());
                let pages = it.page_count.unwrap_or(1);
                let title = if pages > 1 {
                    format!("[{}p] {}", pages, base_title)
                } else {
                    base_title
                };
                MediaItem {
                    source_url: format!("https://www.pixiv.net/artworks/{}", id),
                    thumb_url: it.url.unwrap_or_default(),
                    id,
                    title,
                    site: "pixiv".to_string(),
                    tags: it.tags.unwrap_or_default().join(", "),
                }
            })
            .collect();

        Ok(SearchResult {
            items,
            total,
            mode_note: format!(
                "{}/{}/{}",
                mode,
                work_type,
                if order == "date_d" { "terbaru" } else { "terlama" }
            ),
        })
    }
}

#[async_trait]
impl SiteProvider for PixivProvider {
    fn key(&self) -> &'static str { "pixiv" }
    fn display_name(&self) -> &'static str { "Pixiv" }

    async fn search(&self, http: &HttpEngine, query: &str, page: usize) -> Result<SearchResult, String> {
        self.search_with_opts(http, query, page, &PixivOptions::default()).await
    }
}

#[derive(Debug, Deserialize)]
struct PixivIllustDetail {
    body: Option<PixivDetailBody>,
}

#[derive(Debug, Deserialize)]
struct PixivDetailBody {
    urls: Option<PixivDetailUrls>,
}

#[derive(Debug, Deserialize)]
struct PixivDetailUrls {
    regular: Option<String>,
    original: Option<String>,
}

pub async fn fetch_full_image_url(http: &HttpEngine, id: &str) -> Result<String, String> {
    let url = format!("https://www.pixiv.net/ajax/illust/{}", id);
    let raw = http.get_text("pixiv", &url, "https://www.pixiv.net/").await?;
    let parsed: PixivIllustDetail = serde_json::from_str(&raw)
        .map_err(|e| format!("Gagal baca detail Pixiv: {}", e))?;
    parsed
        .body
        .and_then(|b| b.urls)
        .and_then(|u| u.regular.or(u.original))
        .ok_or_else(|| "URL gambar besar Pixiv tidak ditemukan.".to_string())
}
