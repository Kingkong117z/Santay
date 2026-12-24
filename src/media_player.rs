use image::codecs::gif::GifDecoder;
use image::AnimationDecoder;
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};
use std::io::Cursor;

pub struct GifFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub delay_ms: u64,
}

impl GifFrame {
    pub fn to_slint_image(&self) -> Image {
        let buf = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&self.rgba, self.width, self.height);
        Image::from_rgba8(buf)
    }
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
        let (width, height) = rgba.dimensions();
        out.push(GifFrame {
            width,
            height,
            rgba: rgba.into_raw(),
            delay_ms,
        });
    }
    if out.len() > 1 { Some(out) } else { None }
}

pub fn is_gif_url(url: &str) -> bool {
    let base = url.split('?').next().unwrap_or(url).to_ascii_lowercase();
    base.ends_with(".gif")
}

pub fn is_gif_bytes(bytes: &[u8]) -> bool {
    bytes.len() >= 6 && (&bytes[..6] == b"GIF87a" || &bytes[..6] == b"GIF89a")
}

pub fn is_zip_bytes(bytes: &[u8]) -> bool {
    bytes.len() >= 4 && &bytes[..4] == b"PK\x03\x04"
}

pub fn decode_ugoira_zip(bytes: &[u8], max_dim: u32) -> Option<Vec<GifFrame>> {
    use std::io::Read;
    let cursor = Cursor::new(bytes);
    let mut archive = zip::ZipArchive::new(cursor).ok()?;
    let mut names: Vec<String> = (0..archive.len())
        .filter_map(|i| {
            let name = archive.by_index(i).ok()?.name().to_string();
            let low = name.to_ascii_lowercase();
            if low.ends_with(".jpg") || low.ends_with(".jpeg") || low.ends_with(".png") || low.ends_with(".webp") {
                Some(name)
            } else {
                None
            }
        })
        .collect();
    names.sort();

    let mut out = Vec::with_capacity(names.len().min(120));
    for name in names.into_iter().take(120) {
        let Ok(mut entry) = archive.by_name(&name) else { continue; };
        let mut buf = Vec::new();
        if entry.read_to_end(&mut buf).is_err() { continue; }
        let Ok(img) = image::load_from_memory(&buf) else { continue; };
        let rgba = img.thumbnail(max_dim, max_dim).to_rgba8();
        let (width, height) = rgba.dimensions();
        out.push(GifFrame {
            width,
            height,
            rgba: rgba.into_raw(),
            delay_ms: 80,
        });
    }
    if out.len() > 1 { Some(out) } else { None }
}
