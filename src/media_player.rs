use crate::config::data_dir;
use image::codecs::gif::GifDecoder;
use image::AnimationDecoder;
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};
use std::fs;
use std::io::Cursor;
use std::path::PathBuf;
use std::process::Command;

pub struct GifFrame {
    pub image: Image,
    pub delay_ms: u64,
}

pub fn decode_gif_frames(bytes: &[u8], max_dim: u32) -> Option<Vec<GifFrame>> {
    let cursor = Cursor::new(bytes);
    let decoder = GifDecoder::new(cursor).ok()?;
    let frames = decoder.into_frames().collect_frames().ok()?;
    if frames.len() <= 1 {
        return None;
    }

    let mut out = Vec::with_capacity(frames.len().min(120));
    for frame in frames.into_iter().take(120) {
        let (num, den) = frame.delay().numer_denom_ms();
        let delay_ms = if den == 0 {
            100
        } else {
            ((num / den) as u64).clamp(20, 2000)
        };
        let rgba = image::DynamicImage::ImageRgba8(frame.into_buffer())
            .thumbnail(max_dim, max_dim)
            .to_rgba8();
        let (w, h) = rgba.dimensions();
        let buf = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(rgba.as_raw(), w, h);
        out.push(GifFrame {
            image: Image::from_rgba8(buf),
            delay_ms,
        });
    }
    if out.len() > 1 { Some(out) } else { None }
}

pub fn is_gif_url(url: &str) -> bool {
    let base = url.split('?').next().unwrap_or(url).to_ascii_lowercase();
    base.ends_with(".gif")
}

fn find_edge_or_chrome() -> Option<PathBuf> {
    for p in [
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
    ] {
        let pb = PathBuf::from(p);
        if pb.exists() {
            return Some(pb);
        }
    }
    None
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub fn open_media_player(title: &str, media_url: &str, is_video: bool) -> Result<(), String> {
    let safe_title = escape_html(title);
    let safe_url = escape_html(media_url);
    let media_tag = if is_video {
        format!(
            r#"<video src="{}" controls autoplay loop playsinline style="max-width:100vw;max-height:100vh;"></video>"#,
            safe_url
        )
    } else {
        format!(
            r#"<img src="{}" style="max-width:100vw;max-height:100vh;object-fit:contain;" />"#,
            safe_url
        )
    };

    let html = format!(
        r#"<!DOCTYPE html>
<html lang="id">
<head>
<meta charset="UTF-8">
<title>{}</title>
<style>
  html, body {{
    margin: 0; padding: 0; width: 100%; height: 100%;
    background: #0d0e13; color: #e6e8f0;
    display: flex; align-items: center; justify-content: center;
    overflow: hidden; font-family: "Segoe UI", sans-serif;
  }}
</style>
</head>
<body>{}</body>
</html>"#,
        safe_title, media_tag
    );

    let player_path = data_dir().join("player.html");
    fs::write(&player_path, html).map_err(|e| format!("Gagal membuat player.html: {}", e))?;
    let file_url = format!(
        "file:///{}",
        player_path.to_string_lossy().replace('\\', "/")
    );

    if let Some(browser) = find_edge_or_chrome() {
        Command::new(browser)
            .args([
                format!("--app={}", file_url),
                "--window-size=1080,720".to_string(),
            ])
            .spawn()
            .map_err(|e| format!("Gagal membuka player: {}", e))?;
        Ok(())
    } else {
        crate::updater::open_url(media_url);
        Ok(())
    }
}
