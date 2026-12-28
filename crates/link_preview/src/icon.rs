use std::{io::Cursor, sync::Arc};

use gpui::{Hsla, RenderImage};
use image::{Frame, ImageFormat, ImageReader, Limits, RgbaImage, imageops};

// Drawn at the text's size, so sharp at 2x.
const SIZE: u32 = 32;
const MAX_SIZE: u32 = 1024;
// How close in lightness to the background is too close.
const FAINT: f32 = 0.25;
const MAX_ALLOC: u64 = 16 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub struct LinkIcon {
    pub image: Arc<RenderImage>,
    // Of a mark on a clear background, 0 to 1: it can vanish on a theme's own background.
    // `None` for an icon that fills its square.
    pub lightness: Option<f32>,
}

impl LinkIcon {
    pub fn new(mut pixels: RgbaImage) -> Self {
        let lightness = lightness(&pixels);
        // GPUI draws BGRA.
        for pixel in pixels.pixels_mut() {
            pixel.0.swap(0, 2);
        }
        Self {
            image: Arc::new(RenderImage::new(vec![Frame::new(pixels)])),
            lightness,
        }
    }

    // Whether it would vanish on `background`, and needs a tile under it.
    pub fn is_faint(&self, background: Hsla) -> bool {
        (self.lightness).is_some_and(|lightness| (lightness - background.l).abs() < FAINT)
    }
}

// A site's bytes, made small. SVGs aren't decoded: they can refer to other files.
pub(crate) fn decode(bytes: &[u8]) -> Option<RgbaImage> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIZE);
    limits.max_image_height = Some(MAX_SIZE);
    limits.max_alloc = Some(MAX_ALLOC);
    reader.limits(limits);
    let image = reader.decode().ok()?;
    let image = match image.width().max(image.height()) {
        size if size > SIZE => image.resize(SIZE, SIZE, imageops::FilterType::Lanczos3),
        _ => image,
    };
    let pixels = image.into_rgba8();
    if pixels.pixels().all(|pixel| pixel.0[3] == 0) {
        return None;
    }
    let (width, height) = pixels.dimensions();
    let side = width.max(height);
    if width == height {
        return Some(pixels);
    }
    let mut square = RgbaImage::new(side, side);
    let (x, y) = ((side - width) / 2, (side - height) / 2);
    imageops::replace(&mut square, &pixels, x.into(), y.into());
    Some(square)
}

pub(crate) fn encode(pixels: &RgbaImage) -> Option<Vec<u8>> {
    let mut png = Cursor::new(Vec::new());
    pixels.write_to(&mut png, ImageFormat::Png).ok()?;
    Some(png.into_inner())
}

fn lightness(pixels: &RgbaImage) -> Option<f32> {
    let (mut light, mut covered) = (0., 0.);
    for pixel in pixels.pixels() {
        let [r, g, b, a] = pixel.0.map(|channel| f32::from(channel) / 255.);
        light += (0.2126 * r + 0.7152 * g + 0.0722 * b) * a;
        covered += a;
    }
    let total = (pixels.width() * pixels.height()) as f32;
    (covered > 0. && covered < total * 0.95).then(|| light / covered)
}

#[cfg(test)]
mod tests {
    use image::Rgba;

    use super::*;

    #[test]
    fn large_icons_shrink_and_huge_ones_are_refused() {
        let icon = |width, height| {
            encode(&RgbaImage::from_pixel(width, height, Rgba([9, 9, 9, 255]))).unwrap()
        };
        let wide = decode(&icon(256, 128)).unwrap();
        assert_eq!(wide.dimensions(), (32, 32));
        assert_eq!(wide.get_pixel(16, 0).0[3], 0);
        assert_eq!(wide.get_pixel(16, 16).0[3], 255);
        assert_eq!(decode(&icon(16, 16)).unwrap().dimensions(), (16, 16));
        assert!(decode(&icon(1025, 1)).is_none());
        assert!(decode(b"<svg xmlns='http://www.w3.org/2000/svg'/>").is_none());
        assert!(decode(b"").is_none());
    }
}
