use super::{MediaItem, Rule34Options, SearchResult, SiteProvider, TagSuggestion};
use crate::net::HttpEngine;
use async_trait::async_trait;
use serde_json::Value;

pub struct Rule34Provider;

fn val_to_string(v: &Value) -> String {
    if let Some(s) = v.as_str() {
        s.to_string()
    } else if let Some(n) = v.as_u64() {
        n.to_string()
    } else if let Some(n) = v.as_i64() {
        n.to_string()
    } else {
        String::new()
    }
}

fn val_to_i64(v: &Value) -> i64 {
    if let Some(n) = v.as_i64() {
        n
    } else if let Some(n) = v.as_u64() {
        n as i64
    } else if let Some(s) = v.as_str() {
        s.parse::<i64>().unwrap_or(0)
    } else {
        0
    }
}

fn is_video_url(url: &str) -> bool {
    let base = url.split('?').next().unwrap_or(url).to_ascii_lowercase();
    base.ends_with(".mp4") || base.ends_with(".webm") || base.ends_with(".mov")
}

fn is_gif_url(url: &str) -> bool {
    let base = url.split('?').next().unwrap_or(url).to_ascii_lowercase();
    base.ends_with(".gif")
}

fn compose_tags(raw_query: &str, opts: &Rule34Options) -> (String, String) {
    let mut tokens: Vec<String> = Vec::new();
    for t in raw_query.split_whitespace() {
        let low = t.to_ascii_lowercase();
        if low.starts_with("sort:") {
            continue;
        }
        if opts.rating != "all" && low.starts_with("rating:") {
            continue;
        }
        if opts.media != "all" && matches!(low.as_str(), "video" | "-video" | "animated_gif" | "-animated_gif") {
            continue;
        }
        if opts.ai != "all" && matches!(low.as_str(), "ai_generated" | "-ai_generated") {
            continue;
        }
        if !tokens.iter().any(|x| x.eq_ignore_ascii_case(t)) {
            tokens.push(t.to_string());
        }
    }

    let sort_tag = match opts.sort.as_str() {
        "score_desc" => "sort:score:desc",
        "id_asc" => "sort:id:asc",
        _ => "sort:id:desc",
    };
    tokens.push(sort_tag.to_string());

    let rating_label = match opts.rating.as_str() {
        "safe" => { tokens.push("rating:safe".to_string()); "safe" }
        "questionable" => { tokens.push("rating:questionable".to_string()); "quest" }
        "explicit" => { tokens.push("rating:explicit".to_string()); "explicit" }
        _ => "all",
    };

    let media_label = match opts.media.as_str() {
        "image" => {
            tokens.push("-video".to_string());
            tokens.push("-animated_gif".to_string());
            "gambar"
        }
        "video" => { tokens.push("video".to_string()); "video" }
        "gif" => { tokens.push("animated_gif".to_string()); "gif" }
        _ => "all",
    };

    let ai_label = match opts.ai.as_str() {
        "hide" => { tokens.push("-ai_generated".to_string()); "no-ai" }
        "only" => { tokens.push("ai_generated".to_string()); "only-ai" }
        _ => "all-ai",
    };

    let sort_label = match opts.sort.as_str() {
        "score_desc" => "populer",
        "id_asc" => "terlama",
        _ => "terbaru",
    };

    let note = format!("{}/{}/{}/{}", sort_label, rating_label, media_label, ai_label);
    (tokens.join(" "), note)
}

impl Rule34Provider {
    pub async fn search_with_opts(
        &self,
        http: &HttpEngine,
        query: &str,
        page: usize,
        opts: &Rule34Options,
    ) -> Result<SearchResult, String> {
        let cfg = http.config();
        let has_api = !cfg.rule34_user_id.trim().is_empty() && !cfg.rule34_api_key.trim().is_empty();
        if !has_api {
            return Err("Rule34 belum terhubung. Klik 'Login Otomatis via Browser (Rule34)' atau pakai Edge Bridge.".to_string());
        }

        let (composed, mode_note) = compose_tags(query, opts);
        let encoded = urlencoding::encode(&composed);
        let pid = page.saturating_sub(1);
        let url = format!(
            "https://api.rule34.xxx/index.php?page=dapi&s=post&q=index&json=1&limit=42&pid={}&tags={}&user_id={}&api_key={}",
            pid,
            encoded,
            urlencoding::encode(cfg.rule34_user_id.trim()),
            urlencoding::encode(cfg.rule34_api_key.trim())
        );

        let raw = http.get_text("rule34", &url, "https://rule34.xxx/").await?;
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed == "[]" {
            return Ok(SearchResult { items: vec![], total: None, mode_note });
        }
        if trimmed.contains("Missing authentication") {
            return Err("Autentikasi Rule34 ditolak. Login ulang lewat Pengaturan atau Edge Bridge.".to_string());
        }

        let parsed: Value = serde_json::from_str(trimmed)
            .map_err(|e| format!("Gagal baca JSON Rule34: {}", e))?;
        let Some(arr) = parsed.as_array() else {
            return Err(format!("Respons Rule34 tidak terduga: {}", trimmed.chars().take(120).collect::<String>()));
        };

        let items = arr
            .iter()
            .filter_map(|p| {
                let id = val_to_string(&p["id"]);
                if id.is_empty() {
                    return None;
                }
                let file_url = p["file_url"].as_str().unwrap_or("").to_string();
                let sample_url = p["sample_url"].as_str().unwrap_or("").to_string();
                let preview_url = p["preview_url"].as_str().unwrap_or("").to_string();
                let tags = p["tags"].as_str().unwrap_or("").to_string();
                let score = val_to_i64(&p["score"]);
                let width = val_to_i64(&p["width"]);
                let height = val_to_i64(&p["height"]);
                let rating_short = match p["rating"].as_str().unwrap_or("") {
                    "safe" | "s" => "S",
                    "questionable" | "q" => "Q",
                    "explicit" | "e" => "E",
                    _ => "-",
                };

                let is_video = is_video_url(&file_url) || tags.split_whitespace().any(|t| t == "video");
                let is_gif = is_gif_url(&file_url) || tags.split_whitespace().any(|t| t == "animated_gif");
                let is_ai = tags.split_whitespace().any(|t| t == "ai_generated");
                let is_animated = is_video || is_gif;

                let thumb_url = if !preview_url.is_empty() {
                    preview_url.clone()
                } else if !sample_url.is_empty() {
                    sample_url.clone()
                } else {
                    file_url.clone()
                };

                let view_url = if is_video {
                    if !file_url.is_empty() { file_url.clone() } else { preview_url }
                } else if is_gif {
                    if !file_url.is_empty() { file_url.clone() } else { sample_url }
                } else if !sample_url.is_empty() {
                    sample_url
                } else {
                    file_url.clone()
                };

                let download_url = if !file_url.is_empty() { file_url } else { view_url.clone() };

                let mut parts = Vec::new();
                if is_video { parts.push("VID".to_string()); }
                else if is_gif { parts.push("GIF".to_string()); }
                if is_ai { parts.push("AI".to_string()); }
                parts.push(format!("Skor {}", score));
                parts.push(rating_short.to_string());
                if width > 0 && height > 0 && !is_video {
                    parts.push(format!("{}x{}", width, height));
                }

                Some(MediaItem {
                    title: format!("#{}", id),
                    meta: parts.join(" • "),
                    source_url: format!("https://rule34.xxx/index.php?page=post&s=view&id={}", id),
                    id,
                    site: "rule34".to_string(),
                    tags,
                    thumb_url,
                    view_url,
                    download_url,
                    is_video,
                    is_animated,
                    page_count: 1,
                    likes: 0,
                    bookmarks: 0,
                    views: 0,
                })
            })
            .collect();

        Ok(SearchResult { items, total: None, mode_note })
    }
}

pub async fn autocomplete(http: &HttpEngine, term: &str) -> Result<Vec<TagSuggestion>, String> {
    let q = term.trim();
    if q.is_empty() {
        return Ok(vec![]);
    }
    let url = format!("https://api.rule34.xxx/autocomplete.php?q={}", urlencoding::encode(q));
    let raw = http.get_text("rule34", &url, "https://rule34.xxx/").await?;
    let parsed: Value = serde_json::from_str(raw.trim())
        .map_err(|e| format!("Gagal baca autocomplete Rule34: {}", e))?;
    let Some(arr) = parsed.as_array() else { return Ok(vec![]); };
    Ok(arr
        .iter()
        .take(12)
        .filter_map(|it| {
            let value = it["value"].as_str()?.trim().to_string();
            if value.is_empty() { return None; }
            let label = it["label"]
                .as_str()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| value.clone());
            Some(TagSuggestion { value, label })
        })
        .collect())
}

#[async_trait]
impl SiteProvider for Rule34Provider {
    fn key(&self) -> &'static str { "rule34" }
    fn display_name(&self) -> &'static str { "Rule34" }

    async fn search(&self, http: &HttpEngine, query: &str, page: usize) -> Result<SearchResult, String> {
        self.search_with_opts(http, query, page, &Rule34Options::default()).await
    }
}

pub async fn resolve_best_tag(http: &HttpEngine, term: &str) -> Option<String> {
    let list = autocomplete(http, term).await.ok()?;
    list.into_iter().next().map(|s| s.value)
}

