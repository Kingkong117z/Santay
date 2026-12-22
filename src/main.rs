#![windows_subsystem = "windows"]

mod config;
mod net;
mod providers;

use config::{load_config, save_config, SiteCookie};
use net::HttpEngine;
use providers::{pixiv::PixivProvider, rule34::Rule34Provider, SiteProvider};
use slint::{ModelRc, VecModel};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

slint::include_modules!();

#[tokio::main]
async fn main() -> Result<(), slint::PlatformError> {
    let cfg = load_config();
    let cfg_state = Arc::new(Mutex::new(cfg.clone()));
    let http_state = Arc::new(Mutex::new(HttpEngine::new(cfg.clone())));

    let ui = MainWindow::new()?;
    ui.set_privacy_blur(cfg.privacy_blur);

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
        ui.on_select_site(move |site| {
            if let Some(u) = ui_handle.upgrade() {
                let s = site.to_string();
                let msg = match s.as_str() {
                    "rule34" | "pixiv" => format!("Tab {} aktif. Masukkan kata kunci lalu klik Cari.", s),
                    _ => format!("Tab {} disiapkan (provider menyusul di v0.2.0).", s),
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
        ui.on_do_search(move |query, page| {
            let Some(u) = ui_handle.upgrade() else { return; };
            let site = u.get_active_site().to_string();
            let q = query.to_string();
            let p = (page.max(1)) as usize;

            if site != "rule34" && site != "pixiv" {
                u.set_status_text(format!("Provider '{}' belum aktif di v0.1.0.", site).into());
                return;
            }

            u.set_is_loading(true);
            u.set_status_text(format!("Mencari di {} (halaman {})...", site, p).into());

            let http = http_state.lock().unwrap().clone();
            let ui_weak = ui_handle.clone();

            tokio::spawn(async move {
                let res = match site.as_str() {
                    "rule34" => Rule34Provider.search(&http, &q, p).await,
                    "pixiv" => PixivProvider.search(&http, &q, p).await,
                    _ => Ok(vec![]),
                };

                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(u) = ui_weak.upgrade() {
                        u.set_is_loading(false);
                        match res {
                            Ok(items) => {
                                let count = items.len();
                                let cards: Vec<CardData> = items
                                    .into_iter()
                                    .map(|it| CardData {
                                        id: it.id.into(),
                                        title: it.title.into(),
                                        site: it.site.into(),
                                        tags: it.tags.into(),
                                        url: it.source_url.into(),
                                    })
                                    .collect();
                                u.set_results(ModelRc::from(Rc::new(VecModel::from(cards))));
                                u.set_status_text(
                                    format!("Selesai: {} item dari {} (halaman {}).", count, site, p).into(),
                                );
                            }
                            Err(err) => {
                                u.set_status_text(err.into());
                            }
                        }
                    }
                });
            });
        });
    }

    ui.run()
}
