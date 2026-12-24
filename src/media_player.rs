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
