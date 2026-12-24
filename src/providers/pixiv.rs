use super::{MediaItem, PixivOptions, SearchResult, SiteProvider, TagSuggestion};
use crate::net::HttpEngine;
use async_trait::async_trait;
use serde_json::Value;

pub struct PixivProvider;

#[derive(Debug, Clone)]
pub struct PixivArtworkDetail {
    pub pages: Vec<(String, String)>,
    pub meta_line: String,
    pub is_ugoira: bool,
    pub likes: u64,
    pub bookmarks: u64,
    pub views: u64,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct PixivStats {
    pub likes: u64,
    pub bookmarks: u64,
    pub views: u64,
    pub is_ugoira: bool,
}

pub fn format_num(n: u64) -> String {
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

pub async fn fetch_artwork_stats(http: &HttpEngine, id: &str) -> Result<PixivStats, String> {
    let url = format!("https://www.pixiv.net/ajax/illust/{}", id);
    let raw = http.get_text("pixiv", &url, "https://www.pixiv.net/").await?;
    let parsed: Value = serde_json::from_str(&raw)
        .map_err(|e| format!("Gagal baca statistik Pixiv: {}", e))?;
    let body = &parsed["body"];
    Ok(PixivStats {
        likes: body["likeCount"].as_u64().unwrap_or(0),
        bookmarks: body["bookmarkCount"].as_u64().unwrap_or(0),
        views: body["viewCount"].as_u64().unwrap_or(0),
        is_ugoira: body["illustType"].as_u64() == Some(2),
    })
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
            "popular_d" => "popular_d",
            _ => "date_d",
        };
        let s_mode = match opts.s_mode.as_str() {
            "s_tag_full" => "s_tag_full",
            "s_tc" => "s_tc",
            _ => "s_tag",
        };
        let ai_param = if opts.hide_ai { "&ai_type=1" } else { "" };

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

        let mut items: Vec<MediaItem> = data_arr
            .into_iter()
            .filter(|it| {
                if it["isAdContainer"].as_bool() == Some(true) {
                    return false;
                }
                if opts.hide_ai && it["aiType"].as_u64() == Some(2) {
                    return false;
                }
                it["id"]
                    .as_str()
                    .map(|s| !s.is_empty())
                    .or_else(|| it["id"].as_u64().map(|_| true))
                    .unwrap_or(false)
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
                let is_ugoira = it["illustType"].as_u64() == Some(2);
                let thumb = it["url"].as_str().unwrap_or("").to_string();
                let tags = it["tags"]
                    .as_array()
                    .map(|arr| arr.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", "))
                    .unwrap_or_default();

                let mut meta_parts = vec![artist];
                if is_ugoira { meta_parts.push("ANIM".to_string()); }
                if page_count > 1 { meta_parts.push(format!("{} hal", page_count)); }
                if ai_type == 2 { meta_parts.push("AI".to_string()); }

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
                    is_animated: is_ugoira,
                    page_count,
                    likes: 0,
                    bookmarks: 0,
                    views: 0,
                }
            })
            .collect();

        // Jika filter/urut Like/Bookmark/View dipilih, ambil statistik 20 item secara paralel
        let need_stats = opts.stats_sort != "none" || opts.min_stat > 0;
        if need_stats && !items.is_empty() {
            let mut handles = Vec::with_capacity(items.len());
            for (i, it) in items.iter().enumerate() {
                let h = http.clone();
                let id = it.id.clone();
                handles.push(tokio::spawn(async move {
                    let st = fetch_artwork_stats(&h, &id).await.unwrap_or_default();
                    (i, st)
                }));
            }
            for task in handles {
                if let Ok((i, st)) = task.await {
                    items[i].likes = st.likes;
                    items[i].bookmarks = st.bookmarks;
                    items[i].views = st.views;
                    if st.is_ugoira { items[i].is_animated = true; }
                    items[i].meta = format!(
                        "♥{}  ★{}  👁{}",
                        format_num(st.likes),
                        format_num(st.bookmarks),
                        format_num(st.views)
                    );
                }
            }

            if opts.min_stat > 0 {
                let metric = opts.stats_sort.as_str();
                items.retain(|it| {
                    let val = match metric {
                        "likes" => it.likes,
                        "views" => it.views,
                        _ => it.bookmarks,
                    };
                    val >= opts.min_stat
                });
            }

            match opts.stats_sort.as_str() {
                "likes" => items.sort_by(|a, b| b.likes.cmp(&a.likes)),
                "bookmarks" => items.sort_by(|a, b| b.bookmarks.cmp(&a.bookmarks)),
                "views" => items.sort_by(|a, b| b.views.cmp(&a.views)),
                _ => {}
            }
        }

        let order_lbl = match order {
            "date" => "terlama",
            "popular_d" => "populer",
            _ => "terbaru",
        };
        let stat_lbl = match opts.stats_sort.as_str() {
            "likes" => "/urut-like",
            "bookmarks" => "/urut-bm",
            "views" => "/urut-view",
            _ => "",
        };
        let ai_lbl = if opts.hide_ai { "/no-ai" } else { "" };
        let mode_note = format!("{}/{}/{}{}{}", mode, work_type, order_lbl, stat_lbl, ai_lbl);

        Ok(SearchResult { items, total, mode_note })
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
    let is_ugoira = body["illustType"].as_u64() == Some(2);

    let fallback_reg = body["urls"]["regular"].as_str().unwrap_or("").to_string();
    let fallback_orig = body["urls"]["original"].as_str().unwrap_or(&fallback_reg).to_string();

    let mut pages = Vec::new();
    if is_ugoira {
        let ugoira_url = format!("https://www.pixiv.net/ajax/illust/{}/ugoira_meta", id);
        if let Ok(uraw) = http.get_text("pixiv", &ugoira_url, "https://www.pixiv.net/").await {
            if let Ok(uval) = serde_json::from_str::<Value>(&uraw) {
                let zip_url = uval["body"]["originalSrc"]
                    .as_str()
                    .or_else(|| uval["body"]["src"].as_str())
                    .unwrap_or(&fallback_orig)
                    .to_string();
                let view = if !fallback_reg.is_empty() { fallback_reg.clone() } else { zip_url.clone() };
                pages.push((view, zip_url));
            }
        }
    } else if page_count > 1 {
        let pages_url = format!("https://www.pixiv.net/ajax/illust/{}/pages", id);
        if let Ok(praw) = http.get_text("pixiv", &pages_url, "https://www.pixiv.net/").await {
            if let Ok(pval) = serde_json::from_str::<Value>(&praw) {
                if let Some(arr) = pval["body"].as_array() {
                    for entry in arr {
                        let reg = entry["urls"]["regular"].as_str().unwrap_or("").to_string();
                        let orig = entry["urls"]["original"].as_str().unwrap_or(&reg).to_string();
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

    let kind_lbl = if is_ugoira { "  •  Animasi (Ugoira)" } else { "" };
    let meta_line = format!(
        "Artist: {}  •  ♥ {}  •  ★ {}  •  👁 {}{}",
        artist,
        format_num(likes),
        format_num(bookmarks),
        format_num(views),
        kind_lbl
    );

    Ok(PixivArtworkDetail { pages, meta_line, is_ugoira, likes, bookmarks, views })
}

pub async fn autocomplete(http: &HttpEngine, term: &str) -> Result<Vec<TagSuggestion>, String> {
    let q = term.trim();
    if q.is_empty() { return Ok(vec![]); }
    let url = format!("https://www.pixiv.net/rpc/cps.php?keyword={}&lang=en", urlencoding::encode(q));
    let raw = http.get_text("pixiv", &url, "https://www.pixiv.net/").await?;
    let parsed: Value = serde_json::from_str(&raw)
        .map_err(|e| format!("Gagal baca autocomplete Pixiv: {}", e))?;
    let Some(arr) = parsed["candidates"].as_array() else { return Ok(vec![]); };
    Ok(arr
        .iter()
        .take(12)
        .filter_map(|it| {
            let value = it["tag_name"].as_str()?.trim().to_string();
            if value.is_empty() { return None; }
            let trans = it["tag_translation"].as_str().unwrap_or("").trim();
            let label = if !trans.is_empty() { format!("{} ({})", value, trans) } else { value.clone() };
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

pub async fn resolve_jp_tag(http: &HttpEngine, term: &str) -> Option<String> {
    let list = autocomplete(http, term).await.ok()?;
    list.into_iter().next().map(|s| s.value)
}

fn map_generic_item(it: &Value) -> Option<MediaItem> {
    let id = it["id"]
        .as_str()
        .map(|s| s.to_string())
        .or_else(|| it["id"].as_u64().map(|n| n.to_string()))
        .or_else(|| it["illustId"].as_u64().map(|n| n.to_string()))
        .unwrap_or_default();
    if id.is_empty() {
        return None;
    }
    let title = it["title"].as_str().unwrap_or("Pixiv Artwork").to_string();
    let artist = it["userName"]
        .as_str()
        .or_else(|| it["user_name"].as_str())
        .unwrap_or("Artist")
        .to_string();
    let thumb = it["url"].as_str().unwrap_or("").to_string();
    let page_count = it["pageCount"]
        .as_u64()
        .or_else(|| it["illust_page_count"].as_str().and_then(|s| s.parse().ok()))
        .unwrap_or(1)
        .max(1) as u32;
    let is_ugoira = it["illustType"].as_u64() == Some(2)
        || it["illust_type"].as_str() == Some("2");
    let tags = it["tags"]
        .as_array()
        .map(|arr| arr.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", "))
        .unwrap_or_default();

    let mut meta_parts = vec![artist];
    if is_ugoira { meta_parts.push("ANIM".to_string()); }
    if page_count > 1 { meta_parts.push(format!("{} hal", page_count)); }

    Some(MediaItem {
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
        is_animated: is_ugoira,
        page_count,
        likes: 0,
        bookmarks: 0,
        views: 0,
    })
}

pub async fn fetch_ranking(http: &HttpEngine, mode: &str, page: usize) -> Result<SearchResult, String> {
    let url = format!(
        "https://www.pixiv.net/ranking.php?mode={}&format=json&p={}",
        urlencoding::encode(mode),
        page.max(1)
    );
    let raw = http.get_text("pixiv", &url, "https://www.pixiv.net/ranking.php").await?;
    let parsed: Value = serde_json::from_str(&raw)
        .map_err(|e| format!("Gagal baca JSON ranking Pixiv: {}", e))?;
    let items: Vec<MediaItem> = parsed["contents"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(map_generic_item)
        .take(20)
        .collect();
    Ok(SearchResult {
        items,
        total: None,
        mode_note: format!("ranking-{}", mode),
    })
}

pub async fn fetch_user_bookmarks(http: &HttpEngine, page: usize) -> Result<SearchResult, String> {
    let uid = http
        .config()
        .site_cookies
        .get("pixiv")
        .and_then(|c| {
            c.cookie_header
                .split(';')
                .find_map(|p| p.trim().strip_prefix("PHPSESSID="))
                .and_then(|s| s.split('_').next())
                .filter(|s| !s.is_empty() && s.chars().all(|ch| ch.is_ascii_digit()))
                .map(|s| s.to_string())
        })
        .ok_or_else(|| "Login Pixiv diperlukan untuk melihat Bookmark Akun.".to_string())?;

    let offset = page.saturating_sub(1) * 20;
    let url = format!(
        "https://www.pixiv.net/ajax/user/{}/illusts/bookmarks?tag=&offset={}&limit=20&rest=show&lang=en",
        uid, offset
    );
    let raw = http.get_text("pixiv", &url, "https://www.pixiv.net/").await?;
    let parsed: Value = serde_json::from_str(&raw)
        .map_err(|e| format!("Gagal baca bookmark Pixiv: {}", e))?;
    let works = parsed["body"]["works"].as_array().cloned().unwrap_or_default();
    let total = parsed["body"]["total"].as_u64();
    let items: Vec<MediaItem> = works.iter().filter_map(map_generic_item).collect();
    Ok(SearchResult {
        items,
        total,
        mode_note: "bookmark-akun".to_string(),
    })
}

pub async fn fetch_related_works(http: &HttpEngine, id: &str) -> Result<SearchResult, String> {
    let url = format!(
        "https://www.pixiv.net/ajax/illust/{}/recommend/init?limit=20&lang=en",
        urlencoding::encode(id)
    );
    let raw = http.get_text("pixiv", &url, "https://www.pixiv.net/").await?;
    let parsed: Value = serde_json::from_str(&raw)
        .map_err(|e| format!("Gagal baca karya terkait Pixiv: {}", e))?;
    let works = parsed["body"]["illusts"].as_array().cloned().unwrap_or_default();
    let items: Vec<MediaItem> = works.iter().filter_map(map_generic_item).take(20).collect();
    Ok(SearchResult {
        items,
        total: None,
        mode_note: format!("terkait #{}", id),
    })
}
