#![windows_subsystem = "windows"]

mod config;
mod net;
mod providers;

use config::{cache_dir, load_config, save_config, SiteCookie};
use net::HttpEngine;
use providers::{pixiv::PixivProvider, rule34::Rule34Provider, SiteProvider};
use slint::{Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, VecModel};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

slint::include_modules!();

fn decode_to_slint_image(bytes: &[u8]) -> Option<Image> {
    let img = image::load_from_memory(bytes).ok()?;
    let thumb = img.thumbnail(360, 360).to_rgba8();
    let (w, h) = thumb.dimensions();
    let buf = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(thumb.as_raw(), w, h);
    Some(Image::from_rgba8(buf))
}

fn thumb_cache_path(site: &str, url: &str) -> std::path::PathBuf {
    let mut hasher = DefaultHasher::new();
    site.hash(&mut hasher);
    url.hash(&mut hasher);
    let key = hasher.finish();
    cache_dir().join(format!("{}_{:016x}.img", site, key))
}

#[tokio::main]
async fn main() -> Result<(), slint::PlatformError> {
    let cfg = load_config();
    let cfg_state = Arc::new(Mutex::new(cfg.clone()));
    let http_state = Arc::new(Mutex::new(HttpEngine::new(cfg.clone())));
    let search_gen = Arc::new(Mutex::new(0u64));

    let ui = MainWindow::new()?;
    ui.set_privacy_blur(cfg.privacy_blur);
    ui.set_r34_user_id(cfg.rule34_user_id.clone().into());
    ui.set_r34_api_key(cfg.rule34_api_key.clone().into());

    // Toggle blur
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

    // Save Rule34 Auth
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
                u.set_status_text("Auth Rule34 disimpan di data/config.json.".into());
            }
        });
    }

    // Save cookie
    {
        let ui_handle = ui.as_weak();
        let cfg_state = Arc::clone(&cfg_state);
        let http_state = Arc::clone(&http_state);
        ui.on_save_cookie(move |site, cookie, ua| {
            let key = site.trim().to_lowercase();
            if key.is_empty() {
                return;
            }
            if let Ok(mut c) = cfg_state.lock() {
                c.site_cookies.insert(
                    key.clone(),
                    SiteCookie {
                        user_agent: ua.to_string(),
                        cookie_header: cookie.to_string(),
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

    // Select site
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
                    _ => format!("Tab {} disiapkan (provider menyusul di v0.3.0).", s),
                };
                u.set_status_text(msg.into());
                u.set_results(ModelRc::from(Rc::new(VecModel::<CardData>::default())));
            }
        });
    }

    // Search
    {
        let ui_handle = ui.as_weak();
        let http_state = Arc::clone(&http_state);
        let search_gen = Arc::clone(&search_gen);
        ui.on_do_search(move |query, page| {
            let Some(u) = ui_handle.upgrade() else { return; };
            let site = u.get_active_site().to_string();
            let q = query.to_string();
            let p = (page.max(1)) as usize;

            if site != "rule34" && site != "pixiv" {
                u.set_status_text(format!("Provider '{}' belum aktif di v0.2.0.", site).into());
                return;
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
                    "pixiv" => PixivProvider.search(&http, &q, p).await,
                    _ => Ok(vec![]),
                };

                match res {
                    Ok(items) => {
                        let thumbs: Vec<(usize, String, String)> = items
                            .iter()
                            .enumerate()
                            .map(|(i, it)| (i, it.site.clone(), it.thumb_url.clone()))
                            .collect();
                        let count = items.len();
                        let ui_for_list = ui_weak.clone();
                        let site_label = site.clone();

                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(u) = ui_for_list.upgrade() {
                                u.set_is_loading(false);
                                let cards: Vec<CardData> = items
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
                                u.set_status_text(
                                    format!("Selesai: {} item dari {} (halaman {}). Memuat thumbnail...", count, site_label, p).into(),
                                );
                            }
                        });

                        // Lazy-load thumbnails sequentially to keep CPU/RAM light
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
