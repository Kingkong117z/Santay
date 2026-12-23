use super::{MediaItem, PixivOptions, SearchResult, SiteProvider, TagSuggestion};
use crate::net::HttpEngine;
use async_trait::async_trait;
use serde_json::Value;

pub struct PixivProvider;

#[derive(Debug, Clone)]
pub struct PixivArtworkDetail {
    pub pages: Vec<(String, String)>, // (regular, original)
    pub meta_line: String,
}

fn format_num(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (idx, ch) in s.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            out.push('.');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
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
        let s_mode = match opts.s_mode.as_str() {
            "s_tag_full" => "s_tag_full",
            "s_tc" => "s_tc",
            _ => "s_tag",
        };
        let ai_param = if opts.hide_ai { "&ai_type=1" } else { "" };

        // Pixiv API mengembalikan ~60 karya per halaman server -> petakan ke 20 item per halaman UI
        let ui_page = page.max(1);
        let api_page = (ui_page - 1) / 3 + 1;
        let offset = ((ui_page - 1) % 3) * 20;

        let url = format!(
            "https://www.pixiv.net/ajax/search/artworks/{}?word={}&order={}&mode={}&p={}&s_mode={}&type={}{}&lang=en",
            encoded, encoded, order, mode, api_page, s_mode, work_type, ai_param
        );

        let raw = http.get_text("pixiv", &url, "https://www.pixiv.net/").await?;
        let parsed: Value = serde_json::from_str(&raw)
            .map_err(|e| format!("Gagal baca JSON Pixiv: {}", e))?;

        if parsed["error"].as_bool() == Some(true) {
            let msg = parsed["message"].as_str().unwrap_or("Permintaan Pixiv ditolak.");
            return Err(format!("Pixiv error: {}", msg));
        }

        let section = &parsed["body"]["illustManga"];
        let total = section["total"].as_u64();
        let data_arr = section["data"].as_array().cloned().unwrap_or_default();

        let items: Vec<MediaItem> = data_arr
            .into_iter()
            .filter(|it| {
                if it["isAdContainer"].as_bool() == Some(true) {
                    return false;
                }
                if opts.hide_ai && it["aiType"].as_u64() == Some(2) {
                    return false;
                }
                let id_ok = it["id"]
                    .as_str()
                    .map(|s| !s.is_empty())
                    .or_else(|| it["id"].as_u64().map(|_| true))
                    .unwrap_or(false);
                id_ok
            })
            .skip(offset)
            .take(20)
            .map(|it| {
                let id = it["id"]
                    .as_str()
                    .map(|s| s.to_string())
                    .or_else(|| it["id"].as_u64().map(|n| n.to_string()))
                    .unwrap_or_default();
                let title = it["title"].as_str().unwrap_or("Pixiv Artwork").to_string();
                let artist = it["userName"].as_str().unwrap_or("Artist").to_string();
                let page_count = it["pageCount"].as_u64().unwrap_or(1).max(1) as u32;
                let ai_type = it["aiType"].as_u64().unwrap_or(0);
                let thumb = it["url"].as_str().unwrap_or("").to_string();
                let tags = it["tags"]
                    .as_array()
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|x| x.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default();

                let mut meta_parts = vec![artist];
                if page_count > 1 {
                    meta_parts.push(format!("{} hal", page_count));
                }
                if ai_type == 2 {
                    meta_parts.push("AI".to_string());
                }

                MediaItem {
                    source_url: format!("https://www.pixiv.net/artworks/{}", id),
                    thumb_url: thumb.clone(),
                    view_url: thumb.clone(),
                    download_url: thumb,
                    id,
                    title,
                    meta: meta_parts.join(" • "),
                    site: "pixiv".to_string(),
                    tags,
                    is_video: false,
                    page_count,
                }
            })
            .collect();

        let order_lbl = if order == "date_d" { "terbaru" } else { "terlama" };
        let ai_lbl = if opts.hide_ai { "/no-ai" } else { "" };
        let mode_note = format!("{}/{}/{}{}", mode, work_type, order_lbl, ai_lbl);

        Ok(SearchResult {
            items,
            total,
            mode_note,
        })
    }
}

pub async fn fetch_artwork_detail(http: &HttpEngine, id: &str) -> Result<PixivArtworkDetail, String> {
    let url = format!("https://www.pixiv.net/ajax/illust/{}", id);
    let raw = http.get_text("pixiv", &url, "https://www.pixiv.net/").await?;
    let parsed: Value = serde_json::from_str(&raw)
        .map_err(|e| format!("Gagal baca detail Pixiv: {}", e))?;

    let body = &parsed["body"];
    let artist = body["userName"].as_str().unwrap_or("-");
    let likes = body["likeCount"].as_u64().unwrap_or(0);
    let bookmarks = body["bookmarkCount"].as_u64().unwrap_or(0);
    let views = body["viewCount"].as_u64().unwrap_or(0);
    let page_count = body["pageCount"].as_u64().unwrap_or(1).max(1);

    let fallback_reg = body["urls"]["regular"].as_str().unwrap_or("").to_string();
    let fallback_orig = body["urls"]["original"]
        .as_str()
        .unwrap_or(&fallback_reg)
        .to_string();

    let mut pages = Vec::new();
    if page_count > 1 {
        let pages_url = format!("https://www.pixiv.net/ajax/illust/{}/pages", id);
        if let Ok(praw) = http.get_text("pixiv", &pages_url, "https://www.pixiv.net/").await {
            if let Ok(pval) = serde_json::from_str::<Value>(&praw) {
                if let Some(arr) = pval["body"].as_array() {
                    for entry in arr {
                        let reg = entry["urls"]["regular"].as_str().unwrap_or("").to_string();
                        let orig = entry["urls"]["original"]
                            .as_str()
                            .unwrap_or(&reg)
                            .to_string();
                        if !reg.is_empty() || !orig.is_empty() {
                            pages.push((if reg.is_empty() { orig.clone() } else { reg }, orig));
                        }
                    }
                }
            }
        }
    }

    if pages.is_empty() && (!fallback_reg.is_empty() || !fallback_orig.is_empty()) {
        pages.push((
            if fallback_reg.is_empty() { fallback_orig.clone() } else { fallback_reg },
            fallback_orig,
        ));
    }

    if pages.is_empty() {
        return Err("URL gambar Pixiv tidak ditemukan.".to_string());
    }

    let meta_line = format!(
        "Artist: {}  •  Like {}  •  Bookmark {}  •  View {}",
        artist,
        format_num(likes),
        format_num(bookmarks),
        format_num(views)
    );

    Ok(PixivArtworkDetail { pages, meta_line })
}

pub async fn autocomplete(http: &HttpEngine, term: &str) -> Result<Vec<TagSuggestion>, String> {
    let q = term.trim();
    if q.is_empty() {
        return Ok(vec![]);
    }
    let url = format!(
        "https://www.pixiv.net/rpc/cps.php?keyword={}&lang=en",
        urlencoding::encode(q)
    );
    let raw = http.get_text("pixiv", &url, "https://www.pixiv.net/").await?;
    let parsed: Value = serde_json::from_str(&raw)
        .map_err(|e| format!("Gagal baca autocomplete Pixiv: {}", e))?;
    let Some(arr) = parsed["candidates"].as_array() else {
        return Ok(vec![]);
    };

    Ok(arr
        .iter()
        .take(12)
        .filter_map(|it| {
            let value = it["tag_name"].as_str()?.trim().to_string();
            if value.is_empty() {
                return None;
            }
            let trans = it["tag_translation"].as_str().unwrap_or("").trim();
            let label = if !trans.is_empty() {
                format!("{} ({})", value, trans)
            } else {
                value.clone()
            };
            Some(TagSuggestion { value, label })
        })
        .collect())
}

#[async_trait]
impl SiteProvider for PixivProvider {
    fn key(&self) -> &'static str { "pixiv" }
    fn display_name(&self) -> &'static str { "Pixiv" }

    async fn search(&self, http: &HttpEngine, query: &str, page: usize) -> Result<SearchResult, String> {
        self.search_with_opts(http, query, page, &PixivOptions::default()).await
    }
}
