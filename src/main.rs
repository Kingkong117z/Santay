#![windows_subsystem = "windows"]

mod auth_bridge;
mod config;
mod net;
mod providers;
mod updater;

use config::{cache_dir, load_config, save_config, SiteCookie};
use net::HttpEngine;
use providers::{pixiv::PixivProvider, rule34::Rule34Provider, PixivOptions, SiteProvider};
use slint::{Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, VecModel};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

slint::include_modules!();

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

#[tokio::main]
async fn main() -> Result<(), slint::PlatformError> {
    let cfg = load_config();
    let cfg_state = Arc::new(Mutex::new(cfg.clone()));
    let http_state = Arc::new(Mutex::new(HttpEngine::new(cfg.clone())));
    let search_gen = Arc::new(Mutex::new(0u64));
    let latest_info: Arc<Mutex<Option<updater::UpdateInfo>>> = Arc::new(Mutex::new(None));

    let ui = MainWindow::new()?;
    ui.set_current_version(updater::CURRENT_VERSION.into());
    ui.set_privacy_blur(cfg.privacy_blur);
    ui.set_r34_user_id(cfg.rule34_user_id.clone().into());
    ui.set_r34_api_key(cfg.rule34_api_key.clone().into());
    if let Some(sc) = cfg.site_cookies.get("pixiv") {
        ui.set_setting_cookie(sc.cookie_header.clone().into());
        ui.set_setting_ua(sc.user_agent.clone().into());
    }

    spawn_check_update(ui.as_weak(), Arc::clone(&latest_info), true);

    {
        let ui_weak = ui.as_weak();
        let latest_info = Arc::clone(&latest_info);
        ui.on_check_update(move || {
            spawn_check_update(ui_weak.clone(), Arc::clone(&latest_info), false);
        });
    }

    // Auto-login via portable Edge popup (Rule34 & Pixiv)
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

    {
        let ui_handle = ui.as_weak();
        let http_state = Arc::clone(&http_state);
        ui.on_open_item(move |card| {
            let Some(u) = ui_handle.upgrade() else { return; };
            let site = card.site.to_string();
            let id = card.id.to_string();
            let src_url = card.url.to_string();

            u.set_viewer_open(true);
            u.set_viewer_loading(true);
            u.set_viewer_has_image(card.has_thumb);
            if card.has_thumb {
                u.set_viewer_image(card.thumb.clone());
            }
            u.set_viewer_title(card.title.clone());
            u.set_viewer_tags(card.tags.clone());
            u.set_viewer_url(card.url.clone());
            u.set_viewer_status("Memuat gambar resolusi besar...".into());

            let http = http_state.lock().unwrap().clone();
            let ui_weak = ui_handle.clone();

            tokio::spawn(async move {
                let img_url_res = if site == "pixiv" {
                    providers::pixiv::fetch_full_image_url(&http, &id).await
                } else {
                    Ok(src_url)
                };

                let result = match img_url_res {
                    Ok(full_url) => {
                        let referer = match site.as_str() {
                            "pixiv" => "https://www.pixiv.net/",
                            "rule34" => "https://rule34.xxx/",
                            _ => "",
                        };
                        http.get_bytes(&site, &full_url, referer).await
                    }
                    Err(e) => Err(e),
                };

                let _ = slint::invoke_from_event_loop(move || {
                    let Some(u) = ui_weak.upgrade() else { return; };
                    u.set_viewer_loading(false);
                    match result {
                        Ok(bytes) => {
                            if let Some(img) = decode_to_slint_image_max(&bytes, 1400) {
                                u.set_viewer_image(img);
                                u.set_viewer_has_image(true);
                                u.set_viewer_status("".into());
                            } else {
                                u.set_viewer_status("Gagal menampilkan format gambar ini.".into());
                            }
                        }
                        Err(e) => {
                            u.set_viewer_status(format!("Gagal muat gambar besar: {}", e).into());
                        }
                    }
                });
            });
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
                u.set_results(ModelRc::from(Rc::new(VecModel::<CardData>::default())));
            }
        });
    }

    {
        let ui_handle = ui.as_weak();
        let http_state = Arc::clone(&http_state);
        let search_gen = Arc::clone(&search_gen);
        ui.on_do_search(move |query, page| {
            let Some(u) = ui_handle.upgrade() else { return; };
            let site = u.get_active_site().to_string();
            let q = query.to_string();
            let p = (page.max(1)) as usize;
            let pixiv_opts = PixivOptions {
                mode: u.get_pixiv_mode().to_string(),
                work_type: u.get_pixiv_type().to_string(),
                order: u.get_pixiv_order().to_string(),
            };

            if site != "rule34" && site != "pixiv" {
                u.set_status_text(format!("Provider '{}' belum aktif di v0.3.5.", site).into());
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

            u.set_is_loading(true);
            u.set_status_text(format!("Mencari di {} (halaman {})...", site, p).into());

            let http = http_state.lock().unwrap().clone();
            let ui_weak = ui_handle.clone();
            let gen_ref = Arc::clone(&search_gen);

            tokio::spawn(async move {
                let res = match site.as_str() {
                    "rule34" => Rule34Provider.search(&http, &q, p).await,
                    "pixiv" => PixivProvider.search_with_opts(&http, &q, p, &pixiv_opts).await,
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
                        let total_str = sr.total
                            .map(|t| format!(" dari total {}", t))
                            .unwrap_or_default();
                        let mode_note = sr.mode_note;
                        let ui_for_list = ui_weak.clone();
                        let site_label = site.clone();

                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(u) = ui_for_list.upgrade() {
                                u.set_is_loading(false);
                                let cards: Vec<CardData> = sr.items
                                    .into_iter()
                                    .map(|it| CardData {
                                        id: it.id.into(),
                                        title: it.title.into(),
                                        site: it.site.into(),
                                        tags: it.tags.into(),
                                        url: it.source_url.into(),
                                        thumb: Image::default(),
                                        has_thumb: false,
                                    })
                                    .collect();
                                u.set_results(ModelRc::from(Rc::new(VecModel::from(cards))));
                                let status = if count > 0 {
                                    format!("{} item{} • {} (hal {}, {}). Memuat thumbnail...", count, total_str, site_label, p, mode_note)
                                } else {
                                    format!("0 item{} • {} (hal {}, {}). Tidak ada hasil lagi.", total_str, site_label, p, mode_note)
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
        });
    }

    ui.run()
}
