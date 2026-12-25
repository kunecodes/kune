use tiny_skia::{
    Color, FillRule, Mask, Paint, PathBuilder, Pixmap, PixmapPaint, Stroke, Transform,
};
use windows::{
    Win32::{
        Foundation::{COLORREF, RECT},
        Graphics::Gdi::{
            ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CLIP_DEFAULT_PRECIS,
            CreateCompatibleDC, CreateDIBSection, CreateFontW, DEFAULT_CHARSET, DIB_RGB_COLORS,
            DT_CALCRECT, DT_NOPREFIX, DT_SINGLELINE, DeleteDC, DeleteObject, DrawTextW,
            FW_SEMIBOLD, GdiFlush, OUT_DEFAULT_PRECIS, SelectObject, SetBkMode, SetTextColor,
            TRANSPARENT,
        },
    },
    core::w,
};

use crate::CursorStyle;

const MAX_LABEL: usize = 32;
const TEXT_HEIGHT: f32 = 15.0;
const RIPPLE: f32 = 24.0;

/// An agent's cursor at one scale, with room around it for a click's ripple.
pub(super) struct Sprite {
    picture: Pixmap,
    color: [u8; 3],
    scale: f32,
}

impl Sprite {
    pub fn new(style: &CursorStyle, scale: f32) -> Option<Self> {
        let label: String = style.label.chars().take(MAX_LABEL).collect();
        let text = (!label.trim().is_empty())
            .then(|| text_mask(&label, (TEXT_HEIGHT * scale).round() as i32))
            .flatten();
        let origin = RIPPLE * scale;
        let pill = text.as_ref().map(|(_, width, height)| {
            let (x, y) = (origin + 15.0 * scale, origin + 19.0 * scale);
            let padding = (8.0 * scale, 3.0 * scale);
            (
                x,
                y,
                *width as f32 + 2.0 * padding.0,
                *height as f32 + 2.0 * padding.1,
                padding,
            )
        });
        let (right, bottom) = pill.map_or((0.0, 0.0), |(x, y, width, height, _)| {
            (x + width, y + height)
        });
        let least = 2.0 * origin;
        let mut picture = Pixmap::new(
            (right.max(least) + 4.0 * scale).ceil() as u32,
            (bottom.max(least) + 4.0 * scale).ceil() as u32,
        )?;

        let [r, g, b] = style.color;
        let fill = solid(r, g, b, 255);
        if let (Some((mask, width, height)), Some((x, y, wide, high, padding))) = (&text, pill) {
            let shape = rounded(x, y, wide, high, high / 2.0)?;
            let shadow = Transform::from_translate(0.0, scale);
            picture.fill_path(&shape, &solid(0, 0, 0, 60), FillRule::Winding, shadow, None);
            picture.fill_path(
                &shape,
                &fill,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
            let light = 0.299 * f32::from(r) + 0.587 * f32::from(g) + 0.114 * f32::from(b) > 160.0;
            let ink = if light { 20 } else { 255 };
            let mut text = Pixmap::new(*width, *height)?;
            text.fill(Color::from_rgba8(ink, ink, ink, 255));
            text.apply_mask(mask);
            picture.draw_pixmap(
                (x + padding.0).round() as i32,
                (y + padding.1).round() as i32,
                text.as_ref(),
                &PixmapPaint::default(),
                Transform::identity(),
                None,
            );
        }

        let arrow = arrow()?;
        let at = Transform::from_scale(scale, scale).post_translate(origin, origin);
        let below = at.post_translate(0.0, 1.5 * scale);
        let edge = |width| Stroke {
            width,
            line_join: tiny_skia::LineJoin::Round,
            ..Stroke::default()
        };
        picture.stroke_path(&arrow, &solid(0, 0, 0, 50), &edge(4.0), below, None);
        picture.stroke_path(&arrow, &solid(255, 255, 255, 255), &edge(3.0), at, None);
        picture.fill_path(&arrow, &fill, FillRule::Winding, at, None);
        Some(Self {
            picture,
            color: style.color,
            scale,
        })
    }

    /// Where the tip is in the picture.
    pub fn tip(&self) -> i32 {
        (RIPPLE * self.scale).round() as i32
    }

    /// `ripple` is how far a click's ring has spread, from 0 to 1.
    pub fn frame(&self, ripple: Option<f32>) -> Pixmap {
        let mut frame = self.picture.clone();
        let Some(spread) = ripple else {
            return frame;
        };
        let origin = RIPPLE * self.scale;
        let radius = (4.0 + (RIPPLE - 6.0) * (1.0 - (1.0 - spread).powi(3))) * self.scale;
        if let Some(ring) = PathBuilder::from_circle(origin, origin, radius) {
            let [r, g, b] = self.color;
            let alpha = ((1.0 - spread) * 220.0) as u8;
            let stroke = Stroke {
                width: 2.5 * self.scale,
                ..Stroke::default()
            };
            frame.stroke_path(
                &ring,
                &solid(r, g, b, alpha),
                &stroke,
                Transform::identity(),
                None,
            );
        }
        frame
    }
}

fn arrow() -> Option<tiny_skia::Path> {
    let mut path = PathBuilder::new();
    path.move_to(0.0, 0.0);
    for (x, y) in [(5.4, 17.2), (8.6, 10.4), (15.8, 8.0)] {
        path.line_to(x, y);
    }
    path.close();
    path.finish()
}

fn rounded(x: f32, y: f32, width: f32, height: f32, radius: f32) -> Option<tiny_skia::Path> {
    let mut path = PathBuilder::new();
    let (right, bottom) = (x + width, y + height);
    path.move_to(x + radius, y);
    path.line_to(right - radius, y);
    path.quad_to(right, y, right, y + radius);
    path.line_to(right, bottom - radius);
    path.quad_to(right, bottom, right - radius, bottom);
    path.line_to(x + radius, bottom);
    path.quad_to(x, bottom, x, bottom - radius);
    path.line_to(x, y + radius);
    path.quad_to(x, y, x + radius, y);
    path.close();
    path.finish()
}

fn solid(r: u8, g: u8, b: u8, a: u8) -> Paint<'static> {
    let mut paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    paint.set_color_rgba8(r, g, b, a);
    paint
}

/// GDI draws no alpha, so the text is drawn white on black and its brightness taken for coverage.
fn text_mask(text: &str, height: i32) -> Option<(Mask, u32, u32)> {
    let mut text: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        let dc = CreateCompatibleDC(None);
        let font = CreateFontW(
            -height * 4 / 5,
            0,
            0,
            0,
            FW_SEMIBOLD.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            ANTIALIASED_QUALITY,
            0,
            w!("Segoe UI"),
        );
        let old_font = SelectObject(dc, font.into());
        let format = DT_SINGLELINE | DT_NOPREFIX;
        let mut area = RECT::default();
        DrawTextW(dc, &mut text, &mut area, format | DT_CALCRECT);
        let mask = (|| {
            let (width, height) = (area.right, area.bottom);
            let size = tiny_skia::IntSize::from_wh(width as u32, height as u32)?;
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let bitmap =
                CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
            let old_bitmap = SelectObject(dc, bitmap.into());
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, COLORREF(0x00ff_ffff));
            DrawTextW(dc, &mut text, &mut area, format);
            let _ = GdiFlush();
            let coverage =
                std::slice::from_raw_parts(bits.cast::<u8>(), (width * height * 4) as usize)
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|pixel| pixel[1])
                    .collect();
            SelectObject(dc, old_bitmap);
            let _ = DeleteObject(bitmap.into());
            Some((Mask::from_vec(coverage, size)?, width as u32, height as u32))
        })();
        SelectObject(dc, old_font);
        let _ = DeleteObject(font.into());
        let _ = DeleteDC(dc);
        mask
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_label_makes_room_for_itself() {
        let style = |label: &str| CursorStyle {
            label: label.into(),
            color: [90, 120, 255],
        };
        let bare = Sprite::new(&style(""), 1.0).unwrap();
        let named = Sprite::new(&style("Fix the login page"), 1.0).unwrap();
        assert!(named.picture.width() > bare.picture.width() + 60);
        let larger = Sprite::new(&style("Fix the login page"), 2.0).unwrap();
        assert!(larger.picture.width() > named.picture.width() * 3 / 2);
    }

    #[test]
    fn the_tip_is_drawn_and_the_corner_is_not() {
        let style = CursorStyle {
            label: "Kune".into(),
            color: [90, 120, 255],
        };
        let sprite = Sprite::new(&style, 1.0).unwrap();
        let frame = sprite.frame(None);
        let tip = sprite.tip() as u32;
        assert_eq!(frame.pixel(tip + 4, tip + 6).unwrap().alpha(), 255);
        assert_eq!(frame.pixel(0, 0).unwrap().alpha(), 0);
    }
}
