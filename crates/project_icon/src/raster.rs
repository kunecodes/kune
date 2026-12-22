use std::{
    io::{self, Cursor},
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{
    App, AppContext, DevicePixels, Image, ImageFormat, ImageSource, Pixels, RenderImage,
    SvgRenderer, SvgSize, Task, Window, size,
};
use image::{DynamicImage, Frame, ImageBuffer, Rgba, RgbaImage, imageops::FilterType};

// Enough for anywhere an icon shows, on any screen.
const STORED: u32 = 256;
const MAX_FILE: u64 = 32 * 1024 * 1024;

// Any image file, as the small PNG a host keeps for `Client::set_project_icon`.
pub fn read(path: PathBuf, cx: &App) -> Task<gpui::Result<Vec<u8>>> {
    let svg = cx.svg_renderer();
    cx.background_spawn(async move { read_file(&path, &svg) })
}

fn read_file(path: &Path, renderer: &SvgRenderer) -> gpui::Result<Vec<u8>> {
    if std::fs::metadata(path)?.len() > MAX_FILE {
        return Err(io::Error::other("the image is too big").into());
    }
    let bytes = std::fs::read(path)?;
    let is_svg = path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("svg"));
    let image = match is_svg {
        true => decode_svg(&bytes, renderer)?,
        false => image::load_from_memory(&bytes)?,
    };
    encode(image)
}

fn decode_svg(bytes: &[u8], renderer: &SvgRenderer) -> gpui::Result<DynamicImage> {
    let side = DevicePixels(STORED as i32);
    let svg = renderer.parse_svg(bytes)?;
    let rendered = renderer.render_parsed(&svg, SvgSize::Size(size(side, side)))?;
    let size = rendered.size(0);
    let bgra = rendered.as_bytes(0).unwrap_or_default().to_vec();
    let mut image = RgbaImage::from_raw(size.width.0 as u32, size.height.0 as u32, bgra)
        .ok_or_else(|| io::Error::other("the image is empty"))?;
    swap_red_and_blue(&mut image);
    Ok(image.into())
}

fn encode(image: DynamicImage) -> gpui::Result<Vec<u8>> {
    let longest = image.width().max(image.height());
    let small = scaled(image, longest.min(STORED));
    let mut png = Cursor::new(Vec::new());
    small.write_to(&mut png, image::ImageFormat::Png)?;
    Ok(png.into_inner())
}

pub(crate) struct Raster {
    source: Arc<Image>,
    rendered: Option<(u32, Option<Arc<RenderImage>>)>,
}

impl Raster {
    pub(crate) fn new(source: Arc<Image>) -> Self {
        Self {
            source,
            rendered: None,
        }
    }

    // GPUI draws images at their own size and lets the GPU shrink them, which aliases badly
    // (a 512px SVG at 14px), so the icon is rasterized at exactly the pixels it covers.
    pub(crate) fn prepare(&mut self, logical: Pixels, window: &Window, cx: &App) {
        let pixels = (f32::from(logical) * window.scale_factor()).round().max(1.) as u32;
        if self.rendered.as_ref().is_some_and(|(at, _)| *at == pixels) {
            return;
        }
        let image = rasterize(&self.source, pixels, cx);
        self.rendered = Some((pixels, image));
    }

    pub(crate) fn image(&self) -> ImageSource {
        match &self.rendered {
            Some((_, Some(image))) => image.clone().into(),
            _ => self.source.clone().into(),
        }
    }
}

fn rasterize(image: &Image, pixels: u32, cx: &App) -> Option<Arc<RenderImage>> {
    let result = match image.format() {
        ImageFormat::Svg => rasterize_svg(image.bytes(), pixels, cx),
        format => rasterize_bitmap(image.bytes(), format, pixels),
    };
    match result {
        Ok(image) => Some(image),
        Err(error) => {
            tracing::debug!(%error, "couldn't rasterize the project icon");
            None
        }
    }
}

fn rasterize_svg(bytes: &[u8], pixels: u32, cx: &App) -> gpui::Result<Arc<RenderImage>> {
    let renderer = cx.svg_renderer();
    let svg = renderer.parse_svg(bytes)?;
    let side = DevicePixels(pixels as i32);
    Ok(renderer.render_parsed(&svg, SvgSize::Size(size(side, side)))?)
}

fn rasterize_bitmap(
    bytes: &[u8],
    format: ImageFormat,
    pixels: u32,
) -> gpui::Result<Arc<RenderImage>> {
    let format = match format {
        ImageFormat::Png => image::ImageFormat::Png,
        ImageFormat::Jpeg => image::ImageFormat::Jpeg,
        ImageFormat::Webp => image::ImageFormat::WebP,
        ImageFormat::Gif => image::ImageFormat::Gif,
        ImageFormat::Bmp => image::ImageFormat::Bmp,
        ImageFormat::Tiff => image::ImageFormat::Tiff,
        ImageFormat::Ico => image::ImageFormat::Ico,
        ImageFormat::Pnm => image::ImageFormat::Pnm,
        ImageFormat::Svg => unreachable!(),
    };
    let source = image::load_from_memory_with_format(bytes, format)?;
    let mut image = scaled(source, pixels);
    swap_red_and_blue(&mut image);
    Ok(Arc::new(RenderImage::new(vec![Frame::new(image)])))
}

// GPUI's images are BGRA.
fn swap_red_and_blue(image: &mut RgbaImage) {
    for pixel in image.pixels_mut() {
        pixel.0.swap(0, 2);
    }
}

// To fit a square of `pixels`.
fn scaled(source: DynamicImage, pixels: u32) -> RgbaImage {
    let (width, height) = fit(source.width(), source.height(), pixels);

    // Resampling straight alpha bleeds the color of transparent pixels into the edges.
    let mut premultiplied = source.into_rgba32f();
    for pixel in premultiplied.pixels_mut() {
        let [r, g, b, a] = pixel.0;
        pixel.0 = [r * a, g * a, b * a, a];
    }
    let resized = image::imageops::resize(&premultiplied, width, height, FilterType::Lanczos3);

    let mut scaled = ImageBuffer::<Rgba<u8>, Vec<u8>>::new(width, height);
    for (out, pixel) in scaled.pixels_mut().zip(resized.pixels()) {
        let [r, g, b, a] = pixel.0;
        let a = a.clamp(0., 1.);
        let straight = |c: f32| {
            let c = if a > 0. { c / a } else { 0. };
            (c.clamp(0., 1.) * 255.).round() as u8
        };
        out.0 = [
            straight(r),
            straight(g),
            straight(b),
            (a * 255.).round() as u8,
        ];
    }
    scaled
}

fn fit(width: u32, height: u32, pixels: u32) -> (u32, u32) {
    let scale = pixels as f32 / width.max(height).max(1) as f32;
    let side = |n: u32| ((n as f32 * scale).round() as u32).max(1);
    (side(width), side(height))
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: Rgba<u8> = Rgba([255, 0, 0, 255]);

    #[test]
    fn a_chosen_image_is_kept_small() {
        for (from, to) in [((1024, 512), (256, 128)), ((32, 16), (32, 16))] {
            let image = RgbaImage::from_pixel(from.0, from.1, RED);
            let png = encode(image.into()).unwrap();
            let kept = image::load_from_memory_with_format(&png, image::ImageFormat::Png).unwrap();
            assert_eq!((kept.width(), kept.height()), to);
            assert_eq!(kept.to_rgba8().get_pixel(0, 0), &RED);
        }
    }

    #[test]
    fn a_chosen_svg_keeps_its_colors_and_shape() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="40"><rect width="10" height="40" fill="#f00"/></svg>"##;
        let renderer = SvgRenderer::new(Arc::new(()));
        let image = decode_svg(svg, &renderer).unwrap();
        let png = encode(image).unwrap();
        let kept = image::load_from_memory(&png).unwrap();
        assert_eq!((kept.width(), kept.height()), (64, 256));
        assert_eq!(kept.to_rgba8().get_pixel(32, 128), &RED);
    }
}
