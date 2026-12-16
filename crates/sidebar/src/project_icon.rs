use std::sync::Arc;

use gpui::{
    App, DevicePixels, Image, ImageFormat, ImageSource, Pixels, RenderImage, SvgSize, Window, size,
};
use image::{Frame, ImageBuffer, Rgba, imageops::FilterType};

pub(crate) struct ProjectIcon {
    source: Arc<Image>,
    rendered: Option<(u32, Option<Arc<RenderImage>>)>,
}

impl ProjectIcon {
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
    let (width, height) = fit(source.width(), source.height(), pixels);

    // Resampling straight alpha bleeds the color of transparent pixels into the edges.
    let mut premultiplied = source.into_rgba32f();
    for pixel in premultiplied.pixels_mut() {
        let [r, g, b, a] = pixel.0;
        pixel.0 = [r * a, g * a, b * a, a];
    }
    let resized = image::imageops::resize(&premultiplied, width, height, FilterType::Lanczos3);

    let mut bgra = ImageBuffer::<Rgba<u8>, Vec<u8>>::new(width, height);
    for (out, pixel) in bgra.pixels_mut().zip(resized.pixels()) {
        let [r, g, b, a] = pixel.0;
        let a = a.clamp(0., 1.);
        let straight = |c: f32| {
            let c = if a > 0. { c / a } else { 0. };
            (c.clamp(0., 1.) * 255.).round() as u8
        };
        out.0 = [
            straight(b),
            straight(g),
            straight(r),
            (a * 255.).round() as u8,
        ];
    }
    Ok(Arc::new(RenderImage::new(vec![Frame::new(bgra)])))
}

fn fit(width: u32, height: u32, pixels: u32) -> (u32, u32) {
    let scale = pixels as f32 / width.max(height).max(1) as f32;
    let side = |n: u32| ((n as f32 * scale).round() as u32).max(1);
    (side(width), side(height))
}
