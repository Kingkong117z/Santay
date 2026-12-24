#![windows_subsystem = "windows"]

mod auth_bridge;
mod local_bridge;
mod media_player;
mod config;
mod net;
mod providers;
mod updater;

use config::{app_dir, cache_dir, load_config, save_config, SiteCookie};
use net::HttpEngine;
use providers::{pixiv::PixivProvider, rule34::Rule34Provider, PixivOptions, Rule34Options};
use slint::{Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, VecModel};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

slint::include_modules!();

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct FavEntry {
    id: String,
    title: String,
    meta: String,
    site: String,
    tags: String,
    source_url: String,
    thumb_url: String,
    view_url: String,
    download_url: String,
    is_video: bool,
    is_animated: bool,
    page_count: u32,
}

fn favorites_path() -> std::path::PathBuf {
    config::data_dir().join("favorites.json")
}

fn load_favorites() -> Vec<FavEntry> {
    std::fs::read_to_string(favorites_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_favorites(list: &[FavEntry]) {
    if let Ok(json) = serde_json::to_string_pretty(list) {
        let _ = std::fs::write(favorites_path(), json);
    }
}

#[derive(Default, Clone)]
struct ViewerState {
    gen: u64,
    site: String,
    id: String,
    is_video: bool,
    is_animated: bool,
    current_page: usize,
    pages: Vec<(String, String)>,
    last_entry: Option<FavEntry>,
}

fn decode_to_slint_image_max(bytes: &[u8], max_dim: u32) -> Option<Image> {
    let img = image::load_from_memory(bytes).ok()?;
    let scaled = img.thumbnail(max_dim, max_dim).to_rgba8();
    let (w, h) = scaled.dimensions();
    let buf = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(scaled.as_raw(), w, h);
    Some(Image::from_rgba8(buf))
}

fn decode_to_slint_image(bytes: &[u8]) -> Option<Image> {
    decode_to_slint_image_max(bytes, 360)
}

fn thumb_cache_path(site: &str, url: &str) -> std::path::PathBuf {
    let mut hasher = DefaultHasher::new();
    site.hash(&mut hasher);
    url.hash(&mut hasher);
    let key = hasher.finish();
    cache_dir().join(format!("{}_{:016x}.img", site, key))
}

fn infer_ext(url: &str) -> &'static str {
    let base = url.split('?').next().unwrap_or(url).to_ascii_lowercase();
    if base.ends_with(".png") {
        "png"
    } else if base.ends_with(".webp") {
        "webp"
    } else if base.ends_with(".gif") {
        "gif"
    } else if base.ends_with(".mp4") {
        "mp4"
    } else if base.ends_with(".webm") {
        "webm"
    } else if base.ends_with(".mov") {
        "mov"
    } else {
        "jpg"
    }
}

fn detect_users_filter(query: &str) -> String {
    for t in query.split_whitespace() {
        if let Some(prefix) = t.strip_suffix("users入り") {
            if matches!(prefix, "500" | "1000" | "5000" | "10000" | "50000") {
                return prefix.to_string();
            }
        }
    }
    String::new()
}

fn spawn_check_update(
    ui_weak: slint::Weak<MainWindow>,
    latest_info: Arc<Mutex<Option<updater::UpdateInfo>>>,
    silent: bool,
) {
    if !silent {
        if let Some(u) = ui_weak.upgrade() {
            u.set_update_checking(true);
            u.set_update_status("Memeriksa rilis terbaru di GitHub...".into());
        }
    }

    tokio::spawn(async move {
        let res = updater::check_latest().await;
        let _ = slint::invoke_from_event_loop(move || {
            let Some(u) = ui_weak.upgrade() else { return; };
            u.set_update_checking(false);
            match res {
                Ok(info) => {
                    u.set_latest_version(info.latest_version.clone().into());
                    u.set_update_url(info.html_url.clone().into());
                    u.set_update_changelog(info.changelog.clone().into());
                    u.set_update_available(info.has_update);

                    if info.has_update {
                        u.set_update_status(
                            format!("Versi baru v{} tersedia! Klik tombol di bawah untuk update otomatis.", info.latest_version).into(),
                        );
                        if silent {
                            u.set_status_text(
                                format!("Update tersedia: v{} (klik ikon lonceng 🔔 di kiri atas).", info.latest_version).into(),
                            );
                        }
                    } else if !silent {
                        u.set_update_status("Sudah versi paling baru.".into());
                    }

                    if let Ok(mut guard) = latest_info.lock() {
                        *guard = Some(info);
                    }
                }
                Err(err) => {
                    if !silent {
                        u.set_update_status(err.into());
                    }
                }
            }
        });
    });
}

fn read_clipboard_text() -> Result<String, String> {
    let out = std::process::Command::new("powershell")
        .args(["-NoProfile", "-Command", "Get-Clipboard"])
        .output()
        .map_err(|_| "Gagal membaca clipboard.".to_string())?;
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn run_search(
    ui_weak: slint::Weak<MainWindow>,
    http_state: Arc<Mutex<HttpEngine>>,
    search_gen: Arc<Mutex<u64>>,
    query: String,
    page: usize,
) {
    let Some(u) = ui_weak.upgrade() else { return; };
    let site = u.get_active_site().to_string();
    let p = page.max(1);
    let pixiv_opts = PixivOptions {
        mode: u.get_pixiv_mode().to_string(),
        work_type: u.get_pixiv_type().to_string(),
        order: u.get_pixiv_order().to_string(),
        s_mode: u.get_pixiv_s_mode().to_string(),
        hide_ai: u.get_pixiv_hide_ai(),
        stats_sort: u.get_pixiv_stats_sort().to_string(),
        min_stat: u.get_pixiv_min_stat().max(0) as u64,
    };
    let auto_tag = u.get_r34_auto_tag();
    let auto_jp = u.get_pixiv_auto_jp();
    let r34_opts = Rule34Options {
        sort: u.get_r34_sort().to_string(),
        rating: u.get_r34_rating().to_string(),
        media: u.get_r34_media().to_string(),
        ai: u.get_r34_ai().to_string(),
    };

    if site != "rule34" && site != "pixiv" {
        u.set_status_text(format!("Provider '{}' belum aktif di v0.6.0.", site).into());
        return;
    }

    if site == "pixiv" && pixiv_opts.mode == "r18" {
        let has_sess = http_state
            .lock()
            .ok()
            .and_then(|h| h.config().site_cookies.get("pixiv").cloned())
            .map(|c| c.cookie_header.contains("PHPSESSID="))
            .unwrap_or(false);
        if !has_sess {
            u.set_status_text("Mode R-18 Pixiv butuh login. Klik 'Login Otomatis via Browser (Pixiv)' di menu Pengaturan.".into());
            return;
        }
    }

    let my_gen = {
        let mut g = search_gen.lock().unwrap();
        *g += 1;
        *g
    };

    u.set_current_page(p as i32);
    u.set_jump_page_text(p.to_string().into());
    u.set_pixiv_users_filter(detect_users_filter(&query).into());
    u.set_is_loading(true);
    u.set_status_text(format!("Mencari di {} (halaman {})...", site, p).into());

    let http = http_state.lock().unwrap().clone();
    let gen_ref = Arc::clone(&search_gen);

    tokio::spawn(async move {
        let mut effective_query = query.clone();
        if site == "rule34" && auto_tag && !effective_query.trim().is_empty() {
            let mut resolved_tokens = Vec::new();
            for raw_tok in effective_query.split_whitespace() {
                let low = raw_tok.to_ascii_lowercase();
                if low.starts_with('-') || low.contains(':') || raw_tok.contains('*') {
                    resolved_tokens.push(raw_tok.to_string());
                    continue;
                }
                if let Some(best) = providers::rule34::resolve_best_tag(&http, raw_tok).await {
                    resolved_tokens.push(best);
                } else {
                    resolved_tokens.push(raw_tok.to_string());
                }
            }
            if !resolved_tokens.is_empty() {
                effective_query = resolved_tokens.join(" ");
            }
        }
        if site == "pixiv" && auto_jp && !effective_query.trim().is_empty() && effective_query.is_ascii() {
            let parts: Vec<&str> = effective_query.split_whitespace().collect();
            let users_tags: Vec<String> = parts.iter().copied().filter(|t| t.ends_with("users入り")).map(|s| s.to_string()).collect();
            let base: Vec<&str> = parts.iter().copied().filter(|t| !t.ends_with("users入り")).collect();
            if !base.is_empty() {
                let phrase = base.join(" ");
                let mut out = if let Some(jp_phrase) = providers::pixiv::resolve_jp_tag(&http, &phrase).await {
                    vec![jp_phrase]
                } else {
                    let mut per_word = Vec::new();
                    for w in base {
                        if let Some(jp) = providers::pixiv::resolve_jp_tag(&http, w).await {
                            per_word.push(jp);
                        } else {
                            per_word.push(w.to_string());
                        }
                    }
                    per_word
                };
                out.extend(users_tags);
                effective_query = out.join(" ");
            }
        }
        let res = match site.as_str() {
            "rule34" => Rule34Provider.search_with_opts(&http, &effective_query, p, &r34_opts).await,
            "pixiv" => PixivProvider.search_with_opts(&http, &effective_query, p, &pixiv_opts).await,
            _ => Ok(providers::SearchResult { items: vec![], total: None, mode_note: String::new() }),
        };

        match res {
            Ok(sr) => {
                let thumbs: Vec<(usize, String, String)> = sr.items
                    .iter()
                    .enumerate()
                    .map(|(i, it)| (i, it.site.clone(), it.thumb_url.clone()))
                    .collect();
                let count = sr.items.len();
                let total_pages_val = sr.total.map(|t| ((t + 19) / 20) as i32).unwrap_or(0);
                let total_str = sr.total
                    .map(|t| format!(" dari total {}", t))
                    .unwrap_or_default();
                let mode_note = sr.mode_note;
                let ui_for_list = ui_weak.clone();
                let site_label = site.clone();

                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(u) = ui_for_list.upgrade() {
                        u.set_is_loading(false);
                        u.set_total_pages(total_pages_val);
                        let cards: Vec<CardData> = sr.items
                            .into_iter()
                            .map(|it| CardData {
                                id: it.id.into(),
                                title: it.title.into(),
                                meta: it.meta.into(),
                                site: it.site.into(),
                                tags: it.tags.into(),
                                url: it.source_url.into(),
                                thumb_url: it.thumb_url.into(),
                                view_url: it.view_url.into(),
                                download_url: it.download_url.into(),
                                is_video: it.is_video,
                                is_animated: it.is_animated,
                                page_count: it.page_count as i32,
                                thumb: Image::default(),
                                has_thumb: false,
                            })
                            .collect();
                        u.set_results(ModelRc::from(Rc::new(VecModel::from(cards))));
                        let page_info = if total_pages_val > 0 {
                            format!("hal {}/{}", p, total_pages_val)
                        } else {
                            format!("hal {}", p)
                        };
                        let status = if count > 0 {
                            format!("{} item{} • {} ({}, {}). Memuat thumbnail...", count, total_str, site_label, page_info, mode_note)
                        } else {
                            format!("0 item{} • {} ({}, {}). Tidak ada hasil lagi.", total_str, site_label, page_info, mode_note)
                        };
                        u.set_status_text(status.into());
                    }
                });

                for (idx, s_key, t_url) in thumbs {
                    if *gen_ref.lock().unwrap() != my_gen {
                        break;
                    }
                    if t_url.trim().is_empty() {
                        continue;
                    }

                    let cache_file = thumb_cache_path(&s_key, &t_url);
                    let bytes = if let Ok(cached) = tokio::fs::read(&cache_file).await {
                        Some(cached)
                    } else {
                        let referer = match s_key.as_str() {
                            "pixiv" => "https://www.pixiv.net/",
                            "rule34" => "https://rule34.xxx/",
                            _ => "",
                        };
                        match http.get_bytes(&s_key, &t_url, referer).await {
                            Ok(b) => {
                                let _ = tokio::fs::write(&cache_file, &b).await;
                                Some(b)
                            }
                            Err(_) => None,
                        }
                    };

                    if let Some(raw_bytes) = bytes {
                        let ui_for_img = ui_weak.clone();
                        let gen_check = Arc::clone(&gen_ref);
                        let _ = slint::invoke_from_event_loop(move || {
                            if *gen_check.lock().unwrap() != my_gen {
                                return;
                            }
                            if let Some(img) = decode_to_slint_image(&raw_bytes) {
                                if let Some(u) = ui_for_img.upgrade() {
                                    let model = u.get_results();
                                    if let Some(mut card) = model.row_data(idx) {
                                        card.thumb = img;
                                        card.has_thumb = true;
                                        model.set_row_data(idx, card);
                                    }
                                }
                            }
                        });
                    }
                }
            }
            Err(err) => {
                let ui_for_err = ui_weak.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(u) = ui_for_err.upgrade() {
                        u.set_is_loading(false);
                        u.set_status_text(err.into());
                    }
                });
            }
        }
    });
}

fn load_viewer_page(
    ui_weak: slint::Weak<MainWindow>,
    http: HttpEngine,
    viewer_state: Arc<Mutex<ViewerState>>,
    target_page: usize,
) {
    let (my_gen, site, view_url, is_video) = {
        let mut st = viewer_state.lock().unwrap();
        if target_page == 0 || target_page > st.pages.len() {
            return;
        }
        st.gen += 1;
        st.current_page = target_page;
        let pair = st.pages[target_page - 1].clone();
        (st.gen, st.site.clone(), pair.0, st.is_video)
    };

    if let Some(u) = ui_weak.upgrade() {
        u.set_viewer_page(target_page as i32);
        u.set_viewer_loading(true);
        u.set_viewer_status(if is_video {
            "Video terdeteksi. Klik 'Simpan File' atau 'Buka di Browser'.".into()
        } else {
            format!("Memuat halaman {}...", target_page).into()
        });
    }

    if is_video {
        if let Some(u) = ui_weak.upgrade() {
            u.set_viewer_loading(false);
        }
        return;
    }

    tokio::spawn(async move {
        let referer = match site.as_str() {
            "pixiv" => "https://www.pixiv.net/",
            "rule34" => "https://rule34.xxx/",
            _ => "",
        };
        let res = http.get_bytes(&site, &view_url, referer).await;
        let _ = slint::invoke_from_event_loop(move || {
            if viewer_state.lock().unwrap().gen != my_gen {
                return;
            }
            let Some(u) = ui_weak.upgrade() else { return; };
            u.set_viewer_loading(false);
            match res {
                                Ok(bytes) => {
                    let anim_frames = if media_player::is_zip_bytes(&bytes) {
                        media_player::decode_ugoira_zip(&bytes, 1000)
                    } else if media_player::is_gif_url(&view_url) || media_player::is_gif_bytes(&bytes) {
                        media_player::decode_gif_frames(&bytes, 1000)
                    } else {
                        None
                    };
                    if let Some(frames) = anim_frames {
                            let first_img = frames[0].to_slint_image();
                            u.set_viewer_image(first_img);
                            u.set_viewer_has_image(true);
                            u.set_viewer_is_animated(true);
                            u.set_viewer_status("GIF aktif (built-in).".into());
                            let frames_arc = Arc::new(frames);
                            let ui_gif = ui_weak.clone();
                            let vs_gif = Arc::clone(&viewer_state);
                            let gif_gen = my_gen;
                            tokio::spawn(async move {
                                let mut idx = 1usize;
                                loop {
                                    let delay = frames_arc[idx % frames_arc.len()].delay_ms;
                                    tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
                                    if vs_gif.lock().unwrap().gen != gif_gen {
                                        break;
                                    }
                                    let frame_ref = Arc::clone(&frames_arc);
                                    let cur = idx % frames_arc.len();
                                    idx = (cur + 1) % frames_arc.len();
                                    let ui_f = ui_gif.clone();
                                    let _ = slint::invoke_from_event_loop(move || {
                                        if let Some(w) = ui_f.upgrade() {
                                            w.set_viewer_image(frame_ref[cur].to_slint_image());
                                        }
                                    });
                                }
                            });
                            return;
                        }
                    if let Some(img) = decode_to_slint_image_max(&bytes, 1600) {
                        u.set_viewer_image(img);
                        u.set_viewer_has_image(true);
                        u.set_viewer_status("".into());
                    } else {
                        u.set_viewer_status("Format gambar tidak didukung viewer.".into());
                    }
                }
                Err(e) => {
                    u.set_viewer_status(format!("Gagal muat gambar: {}", e).into());
                }
            }
        });
    });
}

#[tokio::main]
async fn main() -> Result<(), slint::PlatformError> {
    let cfg = load_config();
    let cfg_state = Arc::new(Mutex::new(cfg.clone()));
    let http_state = Arc::new(Mutex::new(HttpEngine::new(cfg.clone())));
    let search_gen = Arc::new(Mutex::new(0u64));
    let viewer_state = Arc::new(Mutex::new(ViewerState::default()));
    let latest_info: Arc<Mutex<Option<updater::UpdateInfo>>> = Arc::new(Mutex::new(None));

    let ui = MainWindow::new()?;
    ui.set_current_version(updater::CURRENT_VERSION.into());
    ui.set_privacy_blur(cfg.privacy_blur);
    ui.set_global_mute(cfg.global_mute);
    ui.set_mute_r34(cfg.muted_sites.iter().any(|s| s == "rule34"));
    ui.set_mute_pixiv(cfg.muted_sites.iter().any(|s| s == "pixiv"));
    ui.set_r34_user_id(cfg.rule34_user_id.clone().into());
    ui.set_r34_api_key(cfg.rule34_api_key.clone().into());
    if let Some(sc) = cfg.site_cookies.get("pixiv") {
        ui.set_setting_cookie(sc.cookie_header.clone().into());
        ui.set_setting_ua(sc.user_agent.clone().into());
    }

    spawn_check_update(ui.as_weak(), Arc::clone(&latest_info), true);

    {
        let ui_weak = ui.as_weak();
        let cfg_arc = Arc::clone(&cfg_state);
        let http_arc = Arc::clone(&http_state);
        local_bridge::start_server(move |payload| {
            let site = payload.site.trim().to_ascii_lowercase();
            let msg = {
                let mut c = cfg_arc.lock().map_err(|_| "Gagal akses config.".to_string())?;
                if site == "rule34" {
                    let uid = payload.rule34_user_id.trim().to_string();
                    let akey = payload.rule34_api_key.trim().to_string();
                    c.rule34_user_id = uid.clone();
                    c.rule34_api_key = akey.clone();
                    if !payload.cookie_header.trim().is_empty() || !payload.user_agent.trim().is_empty() {
                        c.site_cookies.insert(
                            "rule34".to_string(),
                            SiteCookie {
                                user_agent: payload.user_agent.trim().to_string(),
                                cookie_header: payload.cookie_header.trim().to_string(),
                            },
                        );
                    }
                    save_config(&c);
                    if let Ok(mut h) = http_arc.lock() {
                        h.update_config(c.clone());
                    }
                    let ui_u = ui_weak.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(u) = ui_u.upgrade() {
                            u.set_r34_user_id(uid.into());
                            u.set_r34_api_key(akey.into());
                            u.set_status_text("Sesi Rule34 diterima dari Edge Bridge!".into());
                        }
                    });
                    "Sesi Rule34 berhasil dikirim ke Santay.".to_string()
                } else if site == "pixiv" {
                    let ck = payload.cookie_header.trim().to_string();
                    let ua = payload.user_agent.trim().to_string();
                    c.site_cookies.insert(
                        "pixiv".to_string(),
                        SiteCookie {
                            user_agent: ua.clone(),
                            cookie_header: ck.clone(),
                        },
                    );
                    save_config(&c);
                    if let Ok(mut h) = http_arc.lock() {
                        h.update_config(c.clone());
                    }
                    let ui_u = ui_weak.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(u) = ui_u.upgrade() {
                            u.set_setting_site("pixiv".into());
                            u.set_setting_cookie(ck.into());
                            if !ua.is_empty() {
                                u.set_setting_ua(ua.into());
                            }
                            u.set_status_text("Sesi Pixiv diterima dari Edge Bridge! Mode R-18 siap.".into());
                        }
                    });
                    "Sesi Pixiv berhasil dikirim ke Santay.".to_string()
                } else {
                    return Err("Situs tidak didukung.".to_string());
                }
            };
            Ok(msg)
        });
    }

    {
        let ui_weak = ui.as_weak();
        let latest_info = Arc::clone(&latest_info);
        ui.on_check_update(move || {
            spawn_check_update(ui_weak.clone(), Arc::clone(&latest_info), false);
        });
    }

    // Auto-login via portable Edge popup (Rule34 & Pixiv — tidak diubah)
    {
        let ui_handle = ui.as_weak();
        let cfg_state = Arc::clone(&cfg_state);
        let http_state = Arc::clone(&http_state);
        ui.on_auto_login_site(move |site| {
            let site_key = site.trim().to_lowercase();
            if site_key != "rule34" && site_key != "pixiv" {
                return;
            }
            if let Some(u) = ui_handle.upgrade() {
                u.set_auth_busy(true);
                let msg = if site_key == "rule34" {
                    "Jendela login Rule34 dibuka. Login di jendela itu (klik Generate API Key jika belum ada), lalu Santay akan mengambilnya otomatis..."
                } else {
                    "Jendela login Pixiv dibuka. Login seperti biasa, lalu Santay akan mengambil PHPSESSID otomatis..."
                };
                u.set_status_text(msg.into());
            }

            let ui_res = ui_handle.clone();
            let cfg_arc = Arc::clone(&cfg_state);
            let http_arc = Arc::clone(&http_state);
            let site_for_task = site_key.clone();

            tokio::spawn(async move {
                let res = tokio::task::spawn_blocking(move || {
                    auth_bridge::capture_login_blocking(&site_for_task)
                })
                .await
                .unwrap_or_else(|e| Err(format!("Task login gagal: {}", e)));

                let _ = slint::invoke_from_event_loop(move || {
                    let Some(u) = ui_res.upgrade() else { return; };
                    u.set_auth_busy(false);
                    match res {
                        Ok(data) => {
                            if let Ok(mut c) = cfg_arc.lock() {
                                if data.site == "rule34" {
                                    c.rule34_user_id = data.rule34_user_id.clone();
                                    c.rule34_api_key = data.rule34_api_key.clone();
                                    if !data.cookie_header.is_empty() || !data.user_agent.is_empty() {
                                        c.site_cookies.insert(
                                            "rule34".to_string(),
                                            SiteCookie {
                                                user_agent: data.user_agent.clone(),
                                                cookie_header: data.cookie_header.clone(),
                                            },
                                        );
                                    }
                                    u.set_r34_user_id(data.rule34_user_id.into());
                                    u.set_r34_api_key(data.rule34_api_key.into());
                                    u.set_status_text("Rule34 terhubung otomatis! Siap dipakai.".into());
                                } else if data.site == "pixiv" {
                                    c.site_cookies.insert(
                                        "pixiv".to_string(),
                                        SiteCookie {
                                            user_agent: data.user_agent.clone(),
                                            cookie_header: data.cookie_header.clone(),
                                        },
                                    );
                                    u.set_setting_site("pixiv".into());
                                    u.set_setting_cookie(data.cookie_header.into());
                                    if !data.user_agent.is_empty() {
                                        u.set_setting_ua(data.user_agent.into());
                                    }
                                    u.set_status_text("Pixiv terhubung otomatis! Mode R-18 siap dipakai.".into());
                                }
                                save_config(&c);
                                if let Ok(mut h) = http_arc.lock() {
                                    h.update_config(c.clone());
                                }
                            }
                        }
                        Err(err) => {
                            u.set_status_text(err.into());
                        }
                    }
                });
            });
        });
    }

    ui.on_open_rule34_browser(|| {
        updater::open_url("https://rule34.xxx/index.php?page=account&s=options");
    });

    ui.on_open_pixiv_browser(|| {
        updater::open_url("https://www.pixiv.net/");
    });

    {
        let ui_handle = ui.as_weak();
        let cfg_state = Arc::clone(&cfg_state);
        let http_state = Arc::clone(&http_state);
        ui.on_smart_paste_rule34(move || {
            let Some(u) = ui_handle.upgrade() else { return; };
            let text = match read_clipboard_text() {
                Ok(t) => t,
                Err(e) => { u.set_status_text(e.into()); return; }
            };
            if text.is_empty() {
                u.set_status_text("Clipboard kosong. Copy dulu API Key & User ID dari Rule34.".into());
                return;
            }
            let extract = |key: &str| -> Option<String> {
                let needle = format!("{}=", key);
                let idx = text.find(&needle)?;
                let rest = &text[idx + needle.len()..];
                let val: String = rest
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                    .collect();
                if val.is_empty() { None } else { Some(val) }
            };
            if let (Some(user_id), Some(api_key)) = (extract("user_id"), extract("api_key")) {
                if let Ok(mut c) = cfg_state.lock() {
                    c.rule34_user_id = user_id.clone();
                    c.rule34_api_key = api_key.clone();
                    save_config(&c);
                    if let Ok(mut h) = http_state.lock() {
                        h.update_config(c.clone());
                    }
                }
                u.set_r34_user_id(user_id.into());
                u.set_r34_api_key(api_key.into());
                u.set_status_text("Berhasil! User ID & API Key Rule34 otomatis disimpan.".into());
            } else {
                u.set_status_text("Format tidak dikenali. Gunakan 'Login Otomatis via Browser (Rule34)' atau copy teks 'api_key=...&user_id=...'.".into());
            }
        });
    }

    {
        let ui_handle = ui.as_weak();
        let cfg_state = Arc::clone(&cfg_state);
        let http_state = Arc::clone(&http_state);
        ui.on_smart_paste_pixiv(move || {
            let Some(u) = ui_handle.upgrade() else { return; };
            let raw = match read_clipboard_text() {
                Ok(t) => t,
                Err(e) => { u.set_status_text(e.into()); return; }
            };
            if raw.is_empty() {
                u.set_status_text("Clipboard kosong. Gunakan 'Login Otomatis via Browser (Pixiv)'.".into());
                return;
            }
            let cookie_val = if raw.contains("PHPSESSID=") {
                raw
            } else {
                format!("PHPSESSID={}", raw)
            };
            if let Ok(mut c) = cfg_state.lock() {
                let ua = c.site_cookies.get("pixiv").map(|s| s.user_agent.clone()).unwrap_or_default();
                c.site_cookies.insert(
                    "pixiv".to_string(),
                    SiteCookie {
                        user_agent: ua,
                        cookie_header: cookie_val.clone(),
                    },
                );
                save_config(&c);
                if let Ok(mut h) = http_state.lock() {
                    h.update_config(c.clone());
                }
            }
            u.set_setting_site("pixiv".into());
            u.set_setting_cookie(cookie_val.into());
            u.set_status_text("Berhasil! Cookie PHPSESSID Pixiv otomatis disimpan. Mode R-18 siap dipakai.".into());
        });
    }

    {
        let ui_handle = ui.as_weak();
        ui.on_paste_cookie_from_clipboard(move || {
            let Some(u) = ui_handle.upgrade() else { return; };
            match read_clipboard_text() {
                Ok(text) if !text.is_empty() => {
                    u.set_setting_cookie(text.into());
                    u.set_status_text("Cookie ditempel dari clipboard. Klik 'Simpan'.".into());
                }
                Ok(_) => u.set_status_text("Clipboard kosong.".into()),
                Err(e) => u.set_status_text(e.into()),
            }
        });
    }

    ui.on_open_external_url(|url| {
        let u = url.to_string();
        if !u.trim().is_empty() {
            updater::open_url(&u);
        }
    });

    // Open Download Folder (portable beside Santay.exe)
    ui.on_open_download_folder(|| {
        let dir = app_dir().join("downloads");
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::process::Command::new("explorer").arg(dir).spawn();
    });

    // Toggle Pixiv users入り smartly (replace/toggle instead of duplicating)
    {
        let ui_handle = ui.as_weak();
        ui.on_toggle_pixiv_users(move |num| {
            let Some(u) = ui_handle.upgrade() else { return; };
            let n = num.trim().to_string();
            let current = u.get_search_query().to_string();
            let active = u.get_pixiv_users_filter().to_string();

            let mut tokens: Vec<String> = current
                .split_whitespace()
                .filter(|t| !t.ends_with("users入り"))
                .map(|s| s.to_string())
                .collect();

            if active == n {
                u.set_pixiv_users_filter("".into());
            } else {
                tokens.push(format!("{}users入り", n));
                u.set_pixiv_users_filter(n.into());
            }
            u.set_search_query(tokens.join(" ").into());
        });
    }

    // Autocomplete suggestions for Rule34 & Pixiv
    {
        let ui_handle = ui.as_weak();
        let http_state = Arc::clone(&http_state);
        ui.on_fetch_suggestions(move |raw_query| {
            let Some(u) = ui_handle.upgrade() else { return; };
            let site = u.get_active_site().to_string();
            let term = raw_query
                .split_whitespace()
                .last()
                .unwrap_or("")
                .trim()
                .to_string();

            if term.chars().count() < 2 {
                u.set_status_text("Ketik minimal 2 huruf dulu lalu klik 'Saran Tag'.".into());
                return;
            }
            u.set_status_text(format!("Mencari saran tag '{}' di {}...", term, site).into());
            let http = http_state.lock().unwrap().clone();
            let ui_weak = ui_handle.clone();

            tokio::spawn(async move {
                let res = match site.as_str() {
                    "rule34" => providers::rule34::autocomplete(&http, &term).await,
                    "pixiv" => providers::pixiv::autocomplete(&http, &term).await,
                    _ => Ok(vec![]),
                };
                let _ = slint::invoke_from_event_loop(move || {
                    let Some(u) = ui_weak.upgrade() else { return; };
                    match res {
                        Ok(list) => {
                            let count = list.len();
                            let mapped: Vec<TagSuggestion> = list
                                .into_iter()
                                .map(|s| TagSuggestion {
                                    value: s.value.into(),
                                    label: s.label.into(),
                                })
                                .collect();
                            u.set_tag_suggestions(ModelRc::from(Rc::new(VecModel::from(mapped))));
                            u.set_status_text(if count > 0 {
                                format!("Ditemukan {} saran tag untuk '{}'. Klik chip untuk memakai.", count, term).into()
                            } else {
                                format!("Tidak ada saran tag untuk '{}'.", term).into()
                            });
                        }
                        Err(e) => u.set_status_text(e.into()),
                    }
                });
            });
        });
    }

    {
        let ui_handle = ui.as_weak();
        ui.on_apply_tag_suggestion(move |tag| {
            let Some(u) = ui_handle.upgrade() else { return; };
            let current = u.get_search_query().to_string();
            let mut parts: Vec<&str> = current.split_whitespace().collect();
            if !current.ends_with(' ') && !parts.is_empty() {
                parts.pop();
            }
            let chosen = tag.trim();
            if !chosen.is_empty() {
                parts.push(chosen);
            }
            let updated = parts.join(" ");
            u.set_search_query(updated.clone().into());
            u.set_pixiv_users_filter(detect_users_filter(&updated).into());
            u.set_tag_suggestions(ModelRc::from(Rc::new(VecModel::<TagSuggestion>::default())));
        });
    }

    {
        let ui_handle = ui.as_weak();
        ui.on_clear_suggestions(move || {
            if let Some(u) = ui_handle.upgrade() {
                u.set_tag_suggestions(ModelRc::from(Rc::new(VecModel::<TagSuggestion>::default())));
            }
        });
    }

    // Lightbox Open
    {
        let ui_handle = ui.as_weak();
        let http_state = Arc::clone(&http_state);
        let viewer_state = Arc::clone(&viewer_state);
        ui.on_open_item(move |card| {
            let Some(u) = ui_handle.upgrade() else { return; };
            let site = card.site.to_string();
            let id = card.id.to_string();
            let view_url = card.view_url.to_string();
            let dl_url = card.download_url.to_string();
            let is_video = card.is_video;
            let is_animated = card.is_animated;

            let my_gen = {
                let mut st = viewer_state.lock().unwrap();
                st.gen += 1;
                st.site = site.clone();
                st.id = id.clone();
                st.is_video = is_video;
                st.is_animated = is_animated;
                st.last_entry = Some(FavEntry {
                    id: id.clone(),
                    title: card.title.to_string(),
                    meta: card.meta.to_string(),
                    site: site.clone(),
                    tags: card.tags.to_string(),
                    source_url: card.url.to_string(),
                    thumb_url: card.thumb_url.to_string(),
                    view_url: view_url.clone(),
                    download_url: dl_url.clone(),
                    is_video,
                    is_animated,
                    page_count: card.page_count.max(1) as u32,
                });
                st.current_page = 1;
                st.pages = vec![(view_url, dl_url)];
                st.gen
            };

            u.set_viewer_open(true);
            u.set_viewer_loading(true);
            u.set_viewer_save_busy(false);
            u.set_viewer_is_video(is_video);
            u.set_viewer_is_animated(is_animated);
            let is_f = load_favorites().iter().any(|f| f.site == site && f.id == id);
            u.set_viewer_is_fav(is_f);
            u.set_viewer_page(1);
            u.set_viewer_page_count(card.page_count.max(1));
            u.set_viewer_has_image(card.has_thumb);
            if card.has_thumb {
                u.set_viewer_image(card.thumb.clone());
            } else {
                u.set_viewer_image(Image::default());
            }
            u.set_viewer_title(card.title.clone());
            u.set_viewer_meta(card.meta.clone());
            u.set_viewer_tags(card.tags.clone());
            u.set_viewer_url(card.url.clone());
            u.set_viewer_status(if is_video {
                "Video terdeteksi. Klik 'Simpan File' atau 'Buka di Browser'.".into()
            } else {
                "Memuat resolusi besar...".into()
            });

            let http = http_state.lock().unwrap().clone();
            let ui_weak = ui_handle.clone();
            let v_state = Arc::clone(&viewer_state);

            if site == "pixiv" {
                tokio::spawn(async move {
                    match providers::pixiv::fetch_artwork_detail(&http, &id).await {
                        Ok(detail) => {
                            let total_p = detail.pages.len().max(1);
                            {
                                let mut st = v_state.lock().unwrap();
                                if st.gen != my_gen {
                                    return;
                                }
                                st.pages = detail.pages;
                            }
                            let ui_meta = ui_weak.clone();
                            let meta_line = detail.meta_line;
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(u) = ui_meta.upgrade() {
                                    u.set_viewer_meta(meta_line.into());
                                    u.set_viewer_page_count(total_p as i32);
                                }
                            });
                            load_viewer_page(ui_weak, http, v_state, 1);
                        }
                        Err(e) => {
                            let _ = slint::invoke_from_event_loop(move || {
                                if v_state.lock().unwrap().gen != my_gen {
                                    return;
                                }
                                if let Some(u) = ui_weak.upgrade() {
                                    u.set_viewer_loading(false);
                                    u.set_viewer_status(format!("Gagal muat detail Pixiv: {}", e).into());
                                }
                            });
                        }
                    }
                });
            } else {
                load_viewer_page(ui_weak, http, v_state, 1);
            }
        });
    }

    // Lightbox Close (bebaskan memori gambar besar)
    {
        let ui_handle = ui.as_weak();
        let viewer_state = Arc::clone(&viewer_state);
        ui.on_close_viewer(move || {
            if let Ok(mut st) = viewer_state.lock() {
                st.gen += 1;
            }
            if let Some(u) = ui_handle.upgrade() {
                u.set_viewer_open(false);
                u.set_viewer_has_image(false);
                u.set_viewer_image(Image::default());
                u.set_viewer_status("".into());
            }
        });
    }

    // Lightbox multi-page navigation
    {
        let ui_handle = ui.as_weak();
        let http_state = Arc::clone(&http_state);
        let viewer_state = Arc::clone(&viewer_state);
        ui.on_viewer_change_page(move |target| {
            let http = http_state.lock().unwrap().clone();
            load_viewer_page(ui_handle.clone(), http, Arc::clone(&viewer_state), target.max(1) as usize);
        });
    }

    // Save current displayed file (portable downloads/{site}/)
    {
        let ui_handle = ui.as_weak();
        let http_state = Arc::clone(&http_state);
        let viewer_state = Arc::clone(&viewer_state);
        ui.on_save_current_media(move || {
            let (site, id, page_idx, total_pages, dl_url) = {
                let st = viewer_state.lock().unwrap();
                if st.pages.is_empty() || st.current_page == 0 || st.current_page > st.pages.len() {
                    return;
                }
                let pair = &st.pages[st.current_page - 1];
                (st.site.clone(), st.id.clone(), st.current_page, st.pages.len(), pair.1.clone())
            };

            if let Some(u) = ui_handle.upgrade() {
                u.set_viewer_save_busy(true);
                u.set_viewer_status("Mengunduh file asli...".into());
            }

            let http = http_state.lock().unwrap().clone();
            let ui_weak = ui_handle.clone();

            tokio::spawn(async move {
                let referer = match site.as_str() {
                    "pixiv" => "https://www.pixiv.net/",
                    "rule34" => "https://rule34.xxx/",
                    _ => "",
                };
                let res = http.get_bytes(&site, &dl_url, referer).await;
                let save_result: Result<String, String> = match res {
                    Ok(bytes) => {
                        let ext = infer_ext(&dl_url);
                        let dir = app_dir().join("downloads").join(&site);
                        if let Err(e) = tokio::fs::create_dir_all(&dir).await {
                            Err(format!("Gagal buat folder download: {}", e))
                        } else {
                            let safe_id: String = id
                                .chars()
                                .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                                .collect();
                            let fname = if total_pages > 1 {
                                format!("{}_{}_p{}.{}", site, safe_id, page_idx, ext)
                            } else {
                                format!("{}_{}.{}", site, safe_id, ext)
                            };
                            let path = dir.join(&fname);
                            match tokio::fs::write(&path, &bytes).await {
                                Ok(()) => Ok(format!("Tersimpan: downloads\\{}\\{} ({:.2} MB)", site, fname, bytes.len() as f64 / 1_048_576.0)),
                                Err(e) => Err(format!("Gagal simpan file: {}", e)),
                            }
                        }
                    }
                    Err(e) => Err(format!("Gagal unduh file: {}", e)),
                };

                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(u) = ui_weak.upgrade() {
                        u.set_viewer_save_busy(false);
                        match save_result {
                            Ok(msg) => {
                                u.set_viewer_status(msg.clone().into());
                                u.set_status_text(msg.into());
                            }
                            Err(err) => {
                                u.set_viewer_status(err.into());
                            }
                        }
                    }
                });
            });
        });
    }

            {
        let ui_handle = ui.as_weak();
        let cfg_state = Arc::clone(&cfg_state);
        ui.on_toggle_global_mute(move || {
            if let Some(u) = ui_handle.upgrade() {
                let next = !u.get_global_mute();
                u.set_global_mute(next);
                if let Ok(mut c) = cfg_state.lock() {
                    c.global_mute = next;
                    save_config(&c);
                }
            }
        });
    }

    {
        let ui_handle = ui.as_weak();
        let cfg_state = Arc::clone(&cfg_state);
        ui.on_toggle_site_mute(move |site| {
            let key = site.trim().to_lowercase();
            if let Some(u) = ui_handle.upgrade() {
                let mut muted_now = false;
                if let Ok(mut c) = cfg_state.lock() {
                    if let Some(pos) = c.muted_sites.iter().position(|s| s == &key) {
                        c.muted_sites.remove(pos);
                        muted_now = false;
                    } else {
                        c.muted_sites.push(key.clone());
                        muted_now = true;
                    }
                    save_config(&c);
                }
                if key == "rule34" {
                    u.set_mute_r34(muted_now);
                } else if key == "pixiv" {
                    u.set_mute_pixiv(muted_now);
                }
            }
        });
    }

        {
        let ui_handle = ui.as_weak();
        let http_state = Arc::clone(&http_state);
        let search_gen = Arc::clone(&search_gen);
        ui.on_pixiv_special(move |kind| {
            let Some(u) = ui_handle.upgrade() else { return; };
            let k = kind.to_string();
            let my_gen = {
                let mut g = search_gen.lock().unwrap();
                *g += 1;
                *g
            };
            u.set_is_loading(true);
            u.set_status_text(format!("Memuat Pixiv ({})...", k).into());
            let http = http_state.lock().unwrap().clone();
            let ui_weak = ui_handle.clone();
            let gen_ref = Arc::clone(&search_gen);
            tokio::spawn(async move {
                let res = if k == "bookmarks" {
                    providers::pixiv::fetch_user_bookmarks(&http, 1).await
                } else {
                    providers::pixiv::fetch_ranking(&http, &k, 1).await
                };
                match res {
                    Ok(sr) => {
                        let thumbs: Vec<(usize, String, String)> = sr.items.iter().enumerate().map(|(i, it)| (i, it.site.clone(), it.thumb_url.clone())).collect();
                        let count = sr.items.len();
                        let note = sr.mode_note;
                        let ui_list = ui_weak.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w) = ui_list.upgrade() {
                                w.set_is_loading(false);
                                w.set_current_page(1);
                                w.set_total_pages(0);
                                let cards: Vec<CardData> = sr.items.into_iter().map(|it| CardData {
                                    id: it.id.into(), title: it.title.into(), meta: it.meta.into(), site: it.site.into(),
                                    tags: it.tags.into(), url: it.source_url.into(), thumb_url: it.thumb_url.into(),
                                    view_url: it.view_url.into(), download_url: it.download_url.into(),
                                    is_video: it.is_video, is_animated: it.is_animated, page_count: it.page_count as i32,
                                    thumb: Image::default(), has_thumb: false,
                                }).collect();
                                w.set_results(ModelRc::from(Rc::new(VecModel::from(cards))));
                                w.set_status_text(format!("{} item • pixiv ({}). Memuat thumbnail...", count, note).into());
                            }
                        });
                        for (idx, s_key, t_url) in thumbs {
                            if *gen_ref.lock().unwrap() != my_gen { break; }
                            let cf = thumb_cache_path(&s_key, &t_url);
                            let bytes = if let Ok(c) = tokio::fs::read(&cf).await { Some(c) } else {
                                match http.get_bytes(&s_key, &t_url, "https://www.pixiv.net/").await {
                                    Ok(b) => { let _ = tokio::fs::write(&cf, &b).await; Some(b) }
                                    Err(_) => None,
                                }
                            };
                            if let Some(raw_bytes) = bytes {
                                let ui_img = ui_weak.clone();
                                let gc = Arc::clone(&gen_ref);
                                let _ = slint::invoke_from_event_loop(move || {
                                    if *gc.lock().unwrap() != my_gen { return; }
                                    if let Some(img) = decode_to_slint_image(&raw_bytes) {
                                        if let Some(w) = ui_img.upgrade() {
                                            let m = w.get_results();
                                            if let Some(mut c) = m.row_data(idx) {
                                                c.thumb = img; c.has_thumb = true; m.set_row_data(idx, c);
                                            }
                                        }
                                    }
                                });
                            }
                        }
                    }
                    Err(e) => {
                        let ui_e = ui_weak.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w) = ui_e.upgrade() {
                                w.set_is_loading(false);
                                w.set_status_text(e.into());
                            }
                        });
                    }
                }
            });
        });
    }

    {
        let ui_handle = ui.as_weak();
        let http_state = Arc::clone(&http_state);
        let search_gen = Arc::clone(&search_gen);
        let viewer_state = Arc::clone(&viewer_state);
        ui.on_viewer_related(move || {
            let (site, id) = {
                let st = viewer_state.lock().unwrap();
                (st.site.clone(), st.id.clone())
            };
            let Some(u) = ui_handle.upgrade() else { return; };
            if site != "pixiv" || id.is_empty() {
                u.set_viewer_status("Fitur Terkait hanya aktif untuk Pixiv.".into());
                return;
            }
            u.set_viewer_open(false);
            u.set_active_site("pixiv".into());
            let my_gen = {
                let mut g = search_gen.lock().unwrap();
                *g += 1;
                *g
            };
            u.set_is_loading(true);
            u.set_status_text(format!("Memuat karya terkait #{}...", id).into());
            let http = http_state.lock().unwrap().clone();
            let ui_weak = ui_handle.clone();
            let gen_ref = Arc::clone(&search_gen);
            tokio::spawn(async move {
                match providers::pixiv::fetch_related_works(&http, &id).await {
                    Ok(sr) => {
                        let thumbs: Vec<(usize, String, String)> = sr.items.iter().enumerate().map(|(i, it)| (i, it.site.clone(), it.thumb_url.clone())).collect();
                        let count = sr.items.len();
                        let note = sr.mode_note;
                        let ui_list = ui_weak.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w) = ui_list.upgrade() {
                                w.set_is_loading(false);
                                let cards: Vec<CardData> = sr.items.into_iter().map(|it| CardData {
                                    id: it.id.into(), title: it.title.into(), meta: it.meta.into(), site: it.site.into(),
                                    tags: it.tags.into(), url: it.source_url.into(), thumb_url: it.thumb_url.into(),
                                    view_url: it.view_url.into(), download_url: it.download_url.into(),
                                    is_video: it.is_video, is_animated: it.is_animated, page_count: it.page_count as i32,
                                    thumb: Image::default(), has_thumb: false,
                                }).collect();
                                w.set_results(ModelRc::from(Rc::new(VecModel::from(cards))));
                                w.set_status_text(format!("{} karya • pixiv ({}).", count, note).into());
                            }
                        });
                        for (idx, s_key, t_url) in thumbs {
                            if *gen_ref.lock().unwrap() != my_gen { break; }
                            let cf = thumb_cache_path(&s_key, &t_url);
                            let bytes = if let Ok(c) = tokio::fs::read(&cf).await { Some(c) } else {
                                match http.get_bytes(&s_key, &t_url, "https://www.pixiv.net/").await {
                                    Ok(b) => { let _ = tokio::fs::write(&cf, &b).await; Some(b) }
                                    Err(_) => None,
                                }
                            };
                            if let Some(raw_bytes) = bytes {
                                let ui_img = ui_weak.clone();
                                let gc = Arc::clone(&gen_ref);
                                let _ = slint::invoke_from_event_loop(move || {
                                    if *gc.lock().unwrap() != my_gen { return; }
                                    if let Some(img) = decode_to_slint_image(&raw_bytes) {
                                        if let Some(w) = ui_img.upgrade() {
                                            let m = w.get_results();
                                            if let Some(mut c) = m.row_data(idx) {
                                                c.thumb = img; c.has_thumb = true; m.set_row_data(idx, c);
                                            }
                                        }
                                    }
                                });
                            }
                        }
                    }
                    Err(e) => {
                        let ui_e = ui_weak.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w) = ui_e.upgrade() {
                                w.set_is_loading(false);
                                w.set_status_text(e.into());
                            }
                        });
                    }
                }
            });
        });
    }

    {
        let ui_handle = ui.as_weak();
        let viewer_state = Arc::clone(&viewer_state);
        ui.on_viewer_toggle_fav(move || {
            let entry = viewer_state.lock().ok().and_then(|s| s.last_entry.clone());
            let Some(item) = entry else { return; };
            let mut list = load_favorites();
            let now_fav = if let Some(pos) = list.iter().position(|f| f.site == item.site && f.id == item.id) {
                list.remove(pos);
                false
            } else {
                list.insert(0, item);
                true
            };
            save_favorites(&list);
            if let Some(u) = ui_handle.upgrade() {
                u.set_viewer_is_fav(now_fav);
                u.set_viewer_status(if now_fav { "Ditambahkan ke Favorit Lokal." } else { "Dihapus dari Favorit Lokal." }.into());
            }
        });
    }

        {
        let order = if cfg.collection_site_order.is_empty() {
            config::default_collection_order()
        } else {
            cfg.collection_site_order.clone()
        };
        let rows: Vec<CollectionSiteRow> = order
            .into_iter()
            .map(|k| CollectionSiteRow { key: k.clone().into(), label: k.into() })
            .collect();
        ui.set_col_sites(ModelRc::from(Rc::new(VecModel::from(rows))));
    }

    let apply_collections = {
        let ui_handle = ui.as_weak();
        let http_state = Arc::clone(&http_state);
        move |scope: String| {
            let Some(u) = ui_handle.upgrade() else { return; };
            let q = u.get_col_query().to_string().to_lowercase();
            let media = u.get_col_media().to_string();

            if scope == "online" || scope == "pixiv" {
                u.set_is_loading(true);
                u.set_status_text("Memuat koleksi akun online Pixiv...".into());
                let http = http_state.lock().unwrap().clone();
                let ui_w = ui_handle.clone();
                tokio::spawn(async move {
                    match providers::pixiv::fetch_user_bookmarks(&http, 1).await {
                        Ok(sr) => {
                            let items: Vec<_> = sr.items.into_iter()
                                .filter(|it| (media == "all") || (media == "video" && (it.is_video || it.is_animated)) || (media == "image" && !it.is_video))
                                .filter(|it| q.is_empty() || it.title.to_lowercase().contains(&q) || it.tags.to_lowercase().contains(&q))
                                .collect();
                            let n = items.len();
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(w) = ui_w.upgrade() {
                                    let cards: Vec<CardData> = items.into_iter().map(|it| CardData {
                                        id: it.id.into(), title: it.title.into(), meta: it.meta.into(), site: it.site.into(),
                                        tags: it.tags.into(), url: it.source_url.into(), thumb_url: it.thumb_url.into(),
                                        view_url: it.view_url.into(), download_url: it.download_url.into(),
                                        is_video: it.is_video, is_animated: it.is_animated, page_count: it.page_count as i32,
                                        thumb: Image::default(), has_thumb: false,
                                    }).collect();
                                    w.set_is_loading(false);
                                    w.set_results(ModelRc::from(Rc::new(VecModel::from(cards))));
                                    w.set_status_text(format!("{} item koleksi akun online.", n).into());
                                }
                            });
                        }
                        Err(e) => {
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(w) = ui_w.upgrade() {
                                    w.set_is_loading(false);
                                    w.set_status_text(e.into());
                                }
                            });
                        }
                    }
                });
                return;
            }

            let favs = load_favorites();
            let cards: Vec<CardData> = favs.into_iter()
                .filter(|f| match scope.as_str() {
                    "all" | "local" => true,
                    site => f.site.eq_ignore_ascii_case(site),
                })
                .filter(|f| match media.as_str() {
                    "video" => f.is_video || f.is_animated,
                    "image" => !f.is_video,
                    _ => true,
                })
                .filter(|f| q.is_empty() || f.title.to_lowercase().contains(&q) || f.tags.to_lowercase().contains(&q) || f.site.to_lowercase().contains(&q))
                .map(|f| CardData {
                    id: f.id.into(), title: f.title.into(), meta: f.meta.into(), site: f.site.into(),
                    tags: f.tags.into(), url: f.source_url.into(), thumb_url: f.thumb_url.into(),
                    view_url: f.view_url.into(), download_url: f.download_url.into(),
                    is_video: f.is_video, is_animated: f.is_animated, page_count: f.page_count as i32,
                    thumb: Image::default(), has_thumb: false,
                }).collect();
            let n = cards.len();
            u.set_results(ModelRc::from(Rc::new(VecModel::from(cards))));
            u.set_status_text(format!("{} item koleksi ({}).", n, scope).into());
        }
    };

    {
        let apply = apply_collections.clone();
        ui.on_col_select(move |scope| apply(scope.to_string()));
    }
    {
        let ui_handle = ui.as_weak();
        let apply = apply_collections.clone();
        ui.on_col_search(move || {
            if let Some(u) = ui_handle.upgrade() {
                apply(u.get_col_scope().to_string());
            }
        });
    }
    {
        let ui_handle = ui.as_weak();
        let cfg_state = Arc::clone(&cfg_state);
        ui.on_col_move_site(move |idx, delta| {
            let Some(u) = ui_handle.upgrade() else { return; };
            let model = u.get_col_sites();
            let mut items: Vec<CollectionSiteRow> = (0..model.row_count()).filter_map(|i| model.row_data(i)).collect();
            let cur = idx as isize;
            let dst = cur + delta as isize;
            if dst < 0 || dst >= items.len() as isize {
                return;
            }
            items.swap(cur as usize, dst as usize);
            let order: Vec<String> = items.iter().map(|x| x.key.to_string()).collect();
            if let Ok(mut c) = cfg_state.lock() {
                c.collection_site_order = order;
                save_config(&c);
            }
            u.set_col_sites(ModelRc::from(Rc::new(VecModel::from(items))));
        });
    }

    ui.on_open_github_releases(|| {
        updater::open_url(updater::RELEASES_PAGE_URL);
    });

    {
        let ui_weak = ui.as_weak();
        let latest_info = Arc::clone(&latest_info);
        ui.on_start_update(move || {
            let url = latest_info
                .lock()
                .ok()
                .and_then(|g| g.clone())
                .map(|i| i.download_url)
                .unwrap_or_default();

            if let Some(u) = ui_weak.upgrade() {
                if url.is_empty() {
                    u.set_update_status("Link file ZIP rilis tidak ditemukan.".into());
                    return;
                }
                u.set_update_downloading(true);
                u.set_update_progress(0.0);
                u.set_update_status("Memulai unduhan...".into());
            }

            let ui_dl = ui_weak.clone();
            tokio::spawn(async move {
                let mut last_pct_step: i32 = -1;
                let res = updater::download_and_extract(&url, |pct, done, total| {
                    let step = (pct * 100.0) as i32;
                    if step == last_pct_step && step < 100 {
                        return;
                    }
                    last_pct_step = step;
                    let ui_p = ui_dl.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(u) = ui_p.upgrade() {
                            u.set_update_progress(pct);
                            let done_mb = done as f64 / 1_048_576.0;
                            let total_mb = total as f64 / 1_048_576.0;
                            let text = if total > 0 {
                                format!("Mengunduh update: {}% ({:.1} / {:.1} MB)", step, done_mb, total_mb)
                            } else {
                                format!("Mengunduh update: {:.1} MB", done_mb)
                            };
                            u.set_update_status(text.into());
                        }
                    });
                })
                .await;

                match res {
                    Ok(extract_dir) => {
                        let apply = updater::launch_apply_script(&extract_dir);
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(u) = ui_dl.upgrade() {
                                match apply {
                                    Ok(()) => {
                                        u.set_update_status("Menerapkan update dan memulai ulang...".into());
                                        let _ = slint::quit_event_loop();
                                    }
                                    Err(err) => {
                                        u.set_update_downloading(false);
                                        u.set_update_status(err.into());
                                    }
                                }
                            }
                        });
                    }
                    Err(err) => {
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(u) = ui_dl.upgrade() {
                                u.set_update_downloading(false);
                                u.set_update_status(err.into());
                            }
                        });
                    }
                }
            });
        });
    }

    {
        let ui_handle = ui.as_weak();
        let cfg_state = Arc::clone(&cfg_state);
        ui.on_toggle_blur(move || {
            if let Some(u) = ui_handle.upgrade() {
                let next = !u.get_privacy_blur();
                u.set_privacy_blur(next);
                if let Ok(mut c) = cfg_state.lock() {
                    c.privacy_blur = next;
                    save_config(&c);
                }
            }
        });
    }

    {
        let ui_handle = ui.as_weak();
        let cfg_state = Arc::clone(&cfg_state);
        let http_state = Arc::clone(&http_state);
        ui.on_save_r34_auth(move |uid, api_key| {
            if let Ok(mut c) = cfg_state.lock() {
                c.rule34_user_id = uid.trim().to_string();
                c.rule34_api_key = api_key.trim().to_string();
                save_config(&c);
                if let Ok(mut h) = http_state.lock() {
                    h.update_config(c.clone());
                }
            }
            if let Some(u) = ui_handle.upgrade() {
                u.set_status_text("Auth Rule34 disimpan ke data/config.json.".into());
            }
        });
    }

    {
        let ui_handle = ui.as_weak();
        let cfg_state = Arc::clone(&cfg_state);
        let http_state = Arc::clone(&http_state);
        ui.on_save_cookie(move |site, cookie, ua| {
            let key = site.trim().to_lowercase();
            if key.is_empty() {
                return;
            }
            let raw_cookie = cookie.trim().to_string();
            let final_cookie = if key == "pixiv" && !raw_cookie.is_empty() && !raw_cookie.contains("PHPSESSID=") {
                format!("PHPSESSID={}", raw_cookie)
            } else {
                raw_cookie
            };
            if let Ok(mut c) = cfg_state.lock() {
                c.site_cookies.insert(
                    key.clone(),
                    SiteCookie {
                        user_agent: ua.to_string(),
                        cookie_header: final_cookie,
                    },
                );
                save_config(&c);
                if let Ok(mut h) = http_state.lock() {
                    h.update_config(c.clone());
                }
            }
            if let Some(u) = ui_handle.upgrade() {
                u.set_status_text(format!("Cookie untuk '{}' disimpan di data/config.json.", key).into());
            }
        });
    }

    {
        let ui_handle = ui.as_weak();
        let search_gen = Arc::clone(&search_gen);
        ui.on_select_site(move |site| {
            if let Ok(mut g) = search_gen.lock() {
                *g += 1;
            }
            if let Some(u) = ui_handle.upgrade() {
                let s = site.to_string();
                let msg = match s.as_str() {
                    "rule34" | "pixiv" => format!("Tab {} aktif. Masukkan kata kunci lalu klik Cari.", s),
                    _ => format!("Tab {} disiapkan (provider menyusul).", s),
                };
                u.set_status_text(msg.into());
                if s == "favorites" {
                    let favs = load_favorites();
                    let cards: Vec<CardData> = favs
                        .into_iter()
                        .map(|f| CardData {
                            id: f.id.into(),
                            title: f.title.into(),
                            meta: f.meta.into(),
                            site: f.site.into(),
                            tags: f.tags.into(),
                            url: f.source_url.into(),
                            thumb_url: f.thumb_url.into(),
                            view_url: f.view_url.into(),
                            download_url: f.download_url.into(),
                            is_video: f.is_video,
                            is_animated: f.is_animated,
                            page_count: f.page_count as i32,
                            thumb: Image::default(),
                            has_thumb: false,
                        })
                        .collect();
                    let n = cards.len();
                    u.set_results(ModelRc::from(Rc::new(VecModel::from(cards))));
                    u.set_status_text(format!("{} favorit lokal tersimpan di data/favorites.json.", n).into());
                } else {
                    u.set_results(ModelRc::from(Rc::new(VecModel::<CardData>::default())));
                }
                u.set_tag_suggestions(ModelRc::from(Rc::new(VecModel::<TagSuggestion>::default())));
            }
        });
    }

    {
        let ui_handle = ui.as_weak();
        let http_state = Arc::clone(&http_state);
        let search_gen = Arc::clone(&search_gen);
        ui.on_do_search(move |query, page| {
            run_search(
                ui_handle.clone(),
                Arc::clone(&http_state),
                Arc::clone(&search_gen),
                query.to_string(),
                page.max(1) as usize,
            );
        });
    }

    {
        let ui_handle = ui.as_weak();
        let http_state = Arc::clone(&http_state);
        let search_gen = Arc::clone(&search_gen);
        ui.on_jump_page(move |raw_page| {
            let Some(u) = ui_handle.upgrade() else { return; };
            let mut target = raw_page.trim().parse::<i32>().unwrap_or(1).max(1);
            let max_p = u.get_total_pages();
            if max_p > 0 && target > max_p {
                target = max_p;
            }
            let query = u.get_search_query().to_string();
            run_search(
                ui_handle.clone(),
                Arc::clone(&http_state),
                Arc::clone(&search_gen),
                query,
                target as usize,
            );
        });
    }

    ui.run()
}








