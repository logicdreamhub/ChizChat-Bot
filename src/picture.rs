//! The bot's profile photo, and its invite as a QR code to print.

use std::{io::Cursor, path::Path};

use anyhow::{Context, Result, bail};
use base64::{Engine, prelude::BASE64_STANDARD};
use image::{DynamicImage, GrayImage, ImageFormat, ImageReader, Luma, imageops::FilterType};

/// ChizChat shows photos small, and every user is sent a copy.
const PHOTO_SIZE: u32 = 192;
/// ChizChat ignores larger photos on a shared contact.
const PHOTO_MAX: usize = 90_000;

/// A JPEG, PNG or WebP file, cut to a square and shrunk, as a data URL.
pub fn load_photo(path: &Path) -> Result<String> {
    let reader = ImageReader::open(path).with_context(|| format!("cannot read the photo {}", path.display()))?;
    let img = reader
        .with_guessed_format()?
        .decode()
        .with_context(|| format!("{} is not a JPEG, PNG or WebP picture", path.display()))?;
    let img = img.resize_to_fill(PHOTO_SIZE, PHOTO_SIZE, FilterType::Lanczos3);
    if img.color().has_alpha() {
        let url = data_url(&img, ImageFormat::Png, "png")?;
        if url.len() <= PHOTO_MAX {
            return Ok(url);
        }
    }
    let url = data_url(&on_white(&img), ImageFormat::Jpeg, "jpeg")?;
    if url.len() > PHOTO_MAX {
        bail!("{} is too detailed for a profile photo", path.display());
    }
    Ok(url)
}

fn data_url(img: &DynamicImage, format: ImageFormat, name: &str) -> Result<String> {
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, format)?;
    Ok(format!("data:image/{name};base64,{}", BASE64_STANDARD.encode(out.into_inner())))
}

/// JPEG has no transparency; see-through parts would turn black.
fn on_white(img: &DynamicImage) -> DynamicImage {
    let mut page = image::RgbaImage::from_pixel(img.width(), img.height(), image::Rgba([255; 4]));
    image::imageops::overlay(&mut page, &img.to_rgba8(), 0, 0);
    DynamicImage::ImageRgba8(page).to_rgb8().into()
}

/// Black on white with the quiet border scanners need, large enough to print.
pub fn save_qr(link: &str, path: &Path) -> Result<()> {
    const DOT: u32 = 16;
    const BORDER: u32 = 4;
    let code = qrcode::QrCode::new(link).map_err(|e| anyhow::anyhow!("invite QR: {e}"))?;
    let width = code.width();
    let dots = code.to_colors();
    let side = (width as u32 + 2 * BORDER) * DOT;
    let img = GrayImage::from_fn(side, side, |x, y| {
        let at = |v: u32| (v / DOT).checked_sub(BORDER).map(|v| v as usize).filter(|v| *v < width);
        let dark = matches!((at(x), at(y)), (Some(x), Some(y)) if dots[y * width + x] == qrcode::Color::Dark);
        Luma([if dark { 0 } else { 255 }])
    });
    img.save_with_format(path, ImageFormat::Png).with_context(|| format!("cannot write {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn photo_is_small_and_square() {
        let dir = std::env::temp_dir().join(format!("chizbot-photo-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Noise: the worst case for size.
        let noise = image::RgbaImage::from_fn(900, 500, |x, y| {
            let v = x.wrapping_mul(2654435761).wrapping_add(y.wrapping_mul(40503)).rotate_left(x % 31);
            image::Rgba([v as u8, (v >> 8) as u8, (v >> 16) as u8, (v >> 24) as u8])
        });
        noise.save(dir.join("n.png")).unwrap();
        let url = load_photo(&dir.join("n.png")).unwrap();
        assert!(url.len() <= PHOTO_MAX);
        let data = BASE64_STANDARD.decode(url.split_once(',').unwrap().1).unwrap();
        let img = image::load_from_memory(&data).unwrap();
        assert_eq!((img.width(), img.height()), (PHOTO_SIZE, PHOTO_SIZE));
        std::fs::write(dir.join("no.png"), "hello").unwrap();
        assert!(load_photo(&dir.join("no.png")).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
