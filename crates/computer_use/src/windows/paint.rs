use std::{sync::OnceLock, time::Duration};

use tiny_skia::{
    Color, FillRule, FilterQuality, GradientStop, IntSize, LineJoin, LinearGradient, Mask, Paint,
    Path, PathBuilder, Pattern, Pixmap, PixmapPaint, Point, Rect, SpreadMode, Stroke, Transform,
};
use windows::{
    Win32::{
        Foundation::{COLORREF, RECT},
        Graphics::Gdi::{
            ANTIALIASED_QUALITY, AddFontMemResourceEx, BI_RGB, BITMAPINFO, BITMAPINFOHEADER,
            CLIP_DEFAULT_PRECIS, CreateCompatibleDC, CreateDIBSection, CreateFontW,
            DEFAULT_CHARSET, DIB_RGB_COLORS, DT_CALCRECT, DT_NOPREFIX, DT_SINGLELINE, DeleteDC,
            DeleteObject, DrawTextW, FW_MEDIUM, GdiFlush, OUT_DEFAULT_PRECIS, SelectObject,
            SetBkMode, SetTextColor, TRANSPARENT,
        },
    },
    core::w,
};

use crate::{CursorStyle, Look};

pub(super) const PRESS: Duration = Duration::from_millis(420);
/// On every side of the tip: the pointer and a click's ring fit in it.
const ROOM: f32 = 24.0;

const FONT: &[u8] = include_bytes!("../../../../assets/fonts/Geist-Medium.ttf");
const FONT_SIZE: f32 = 12.0;
const CARD_AT: (f32, f32) = (14.0, 19.0);
const CARD_HEIGHT: f32 = 24.0;
const CARD_RADIUS: f32 = 8.0;
const CARD_PADDING: f32 = 9.0;
/// How far the card's shadow spreads, and how much lower than the card it is.
const SHADOW: (f32, f32) = (12.0, 4.0);
const SHADOW_LAYERS: usize = 10;
/// Half of the light's width.
const LIGHT: f32 = 34.0;

/// A title's text at one scale.
pub(super) struct Words(Mask);

impl Words {
    pub fn new(text: &str, scale: f32) -> Option<Self> {
        draw_text(text, FONT_SIZE * scale).map(Self)
    }

    pub fn width(&self) -> f32 {
        self.0.width() as f32
    }
}

/// How the card looks in one frame. Lengths are in pixels.
pub(super) struct CardPose<'a> {
    /// From its place beside the pointer.
    pub offset: (f32, f32),
    pub width: f32,
    /// From 0 to 1, and a little over as it springs.
    pub open: f32,
    pub words: Vec<Shown<'a>>,
}

pub(super) struct Shown<'a> {
    pub words: &'a Words,
    pub shift: f32,
    pub opacity: f32,
    /// Where the light passing over it is, from its left edge.
    pub light: Option<f32>,
}

/// An agent's cursor at one scale.
pub(super) struct Sprite {
    color: [u8; 3],
    look: Look,
    scale: f32,
}

impl Sprite {
    pub fn new(style: &CursorStyle, scale: f32) -> Self {
        Self {
            color: style.color,
            look: style.look,
            scale,
        }
    }

    /// Where the tip is in the picture.
    pub fn tip(&self) -> i32 {
        (ROOM * self.scale).round() as i32
    }

    /// `pressed` is the time since the last click.
    pub fn frame(&self, pressed: Option<Duration>, card: Option<&CardPose>) -> Option<Pixmap> {
        let side = 2.0 * self.tip() as f32;
        let mut size = (side, side);
        if let Some(card) = card {
            // More than it takes, since the card grows a little too far as it opens.
            let around = (ROOM + SHADOW.0 + SHADOW.1 + 4.0) * self.scale;
            let right = around + CARD_AT.0 * self.scale + card.offset.0 + card.width * 1.1;
            let height = CARD_AT.1 + CARD_HEIGHT * 1.1;
            let bottom = around + height * self.scale + card.offset.1;
            size = (side.max(right), side.max(bottom));
        }
        let mut frame = Pixmap::new(size.0.ceil() as u32, size.1.ceil() as u32)?;
        if let Some(card) = card {
            self.draw_card(&mut frame, card)?;
        }
        if let Some(pressed) = pressed {
            self.draw_ring(&mut frame, pressed);
        }
        self.draw_pointer(&mut frame, pressed)?;
        Some(frame)
    }

    fn draw_card(&self, frame: &mut Pixmap, pose: &CardPose) -> Option<()> {
        let scale = self.scale;
        let around = (SHADOW.0 * scale).ceil();
        let lower = (SHADOW.1 * scale).round();
        let (width, height) = (pose.width.round(), (CARD_HEIGHT * scale).round());
        let mut card = Pixmap::new(
            (width + 2.0 * around) as u32,
            (height + 2.0 * around + lower) as u32,
        )?;
        let still = Transform::identity();
        let radius = CARD_RADIUS * scale;
        let shape = |grow: f32| {
            rounded(
                around - grow,
                around - grow,
                width + 2.0 * grow,
                height + 2.0 * grow,
                radius + grow,
            )
        };
        for layer in 0..SHADOW_LAYERS {
            let grow = SHADOW.0 * scale * (1.0 - layer as f32 / SHADOW_LAYERS as f32);
            // Denser closer to the card, like a blurred shadow.
            let opacity = 0.22 * (2 * layer + 1) as f32 / SHADOW_LAYERS.pow(2) as f32;
            let below = Transform::from_translate(0.0, lower);
            card.fill_path(
                &shape(grow)?,
                &solid([0; 3], opacity),
                FillRule::Winding,
                below,
                None,
            );
        }
        let line = border_width(scale);
        let (border, fill) = (solid(self.look.border, 1.0), solid(self.look.card, 1.0));
        card.fill_path(&shape(0.0)?, &border, FillRule::Winding, still, None);
        card.fill_path(&shape(-line)?, &fill, FillRule::Winding, still, None);

        let inside = Rect::from_xywh(
            around + line,
            around + line,
            width - 2.0 * line,
            height - 2.0 * line,
        )?;
        for shown in &pose.words {
            self.draw_words(&mut card, shown, inside, height);
        }

        // On whole pixels once open, or the text and the border would blur.
        let at = |place: f32, offset: f32| (self.tip() as f32 + place * scale + offset).round();
        let (x, y) = (at(CARD_AT.0, pose.offset.0), at(CARD_AT.1, pose.offset.1));
        let resting = (pose.open - 1.0).abs() < 0.004;
        let grown = if resting { 1.0 } else { 0.6 + 0.4 * pose.open };
        // It grows out of the pointer.
        let from = around - 4.0 * scale;
        let place = Transform::from_translate(-from, -from)
            .post_scale(grown, grown)
            .post_translate(x - around + from, y - around + from);
        let paint = PixmapPaint {
            opacity: (pose.open * 1.5).clamp(0.0, 1.0),
            quality: if resting {
                FilterQuality::Nearest
            } else {
                FilterQuality::Bilinear
            },
            ..PixmapPaint::default()
        };
        frame.draw_pixmap(0, 0, card.as_ref(), &paint, place, None);
        Some(())
    }

    /// Only the part of it that's `inside` the card.
    fn draw_words(
        &self,
        card: &mut Pixmap,
        shown: &Shown,
        inside: Rect,
        height: f32,
    ) -> Option<()> {
        let mask = &shown.words.0;
        let mut words = Pixmap::new(mask.width(), mask.height())?;
        let color = |[r, g, b]: [u8; 3]| Color::from_rgba8(r, g, b, 255);
        match shown.light {
            None => words.fill(color(self.look.text)),
            Some(light) => {
                let (muted, half) = (color(self.look.muted), LIGHT * self.scale);
                let shader = LinearGradient::new(
                    Point::from_xy(light - half, 0.0),
                    Point::from_xy(light + half, 0.0),
                    vec![
                        GradientStop::new(0.0, muted),
                        GradientStop::new(0.5, color(self.look.text)),
                        GradientStop::new(1.0, muted),
                    ],
                    SpreadMode::Pad,
                    Transform::identity(),
                )?;
                let paint = Paint {
                    shader,
                    ..Paint::default()
                };
                let all = Rect::from_xywh(0.0, 0.0, mask.width() as f32, mask.height() as f32)?;
                words.fill_rect(all, &paint, Transform::identity(), None);
            }
        }
        words.apply_mask(mask);

        let border = border_width(self.scale);
        let x = inside.x() - border + (CARD_PADDING * self.scale).round();
        let middle = inside.y() - border + (height - mask.height() as f32) / 2.0;
        let y = (middle + shown.shift).round();
        let area = Rect::from_xywh(x, y, mask.width() as f32, mask.height() as f32)?;
        let paint = Paint {
            shader: Pattern::new(
                words.as_ref(),
                SpreadMode::Pad,
                FilterQuality::Nearest,
                shown.opacity,
                Transform::from_translate(x, y),
            ),
            ..Paint::default()
        };
        card.fill_rect(
            area.intersect(&inside)?,
            &paint,
            Transform::identity(),
            None,
        );
        Some(())
    }

    fn draw_ring(&self, frame: &mut Pixmap, pressed: Duration) {
        let left = 1.0 - (pressed.as_secs_f32() / PRESS.as_secs_f32()).min(1.0);
        let grown = 0.25 + 0.85 * (1.0 - left.powi(3));
        let tip = self.tip() as f32;
        if let Some(ring) = PathBuilder::from_circle(tip, tip, 17.0 * grown * self.scale) {
            let stroke = Stroke {
                width: 2.0 * grown * self.scale,
                ..Stroke::default()
            };
            let paint = solid(self.color, left * 0.9);
            frame.stroke_path(&ring, &paint, &stroke, Transform::identity(), None);
        }
    }

    fn draw_pointer(&self, frame: &mut Pixmap, pressed: Option<Duration>) -> Option<()> {
        let pressed = pressed.map_or(0.0, |pressed| match pressed.as_secs_f32() * 1000.0 {
            down if down < 90.0 => down / 90.0,
            up => (1.0 - (up - 90.0) / 170.0).max(0.0),
        });
        let scale = self.scale * (1.0 - 0.14 * pressed);
        let tip = self.tip() as f32;
        let pointer = pointer()?;
        let place = Transform::from_scale(scale, scale).post_translate(tip, tip);
        let edge = |width| Stroke {
            width,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        let below = place.post_translate(0.0, 1.5 * scale);
        for width in [7.0, 5.5, 4.0] {
            frame.stroke_path(&pointer, &solid([0; 3], 0.1), &edge(width), below, None);
        }
        let outline = solid(self.look.edge, 1.0);
        frame.stroke_path(&pointer, &outline, &edge(2.8), place, None);
        let fill = solid(self.look.pointer, 1.0);
        frame.fill_path(&pointer, &fill, FillRule::Winding, place, None);
        Some(())
    }
}

fn pointer() -> Option<Path> {
    let mut path = PathBuilder::new();
    path.move_to(0.6, 0.2);
    path.line_to(16.3, 6.2);
    path.quad_to(18.0, 6.9, 16.4, 7.9);
    path.line_to(10.2, 10.7);
    path.line_to(7.5, 16.9);
    path.quad_to(6.6, 18.5, 5.9, 16.8);
    path.line_to(-0.1, 1.0);
    path.quad_to(-0.4, -0.2, 0.6, 0.2);
    path.close();
    path.finish()
}

fn rounded(x: f32, y: f32, width: f32, height: f32, radius: f32) -> Option<Path> {
    let mut path = PathBuilder::new();
    let (right, bottom) = (x + width, y + height);
    let rest = radius * (1.0 - 0.5523);
    path.move_to(x + radius, y);
    path.line_to(right - radius, y);
    path.cubic_to(right - rest, y, right, y + rest, right, y + radius);
    path.line_to(right, bottom - radius);
    path.cubic_to(
        right,
        bottom - rest,
        right - rest,
        bottom,
        right - radius,
        bottom,
    );
    path.line_to(x + radius, bottom);
    path.cubic_to(x + rest, bottom, x, bottom - rest, x, bottom - radius);
    path.line_to(x, y + radius);
    path.cubic_to(x, y + rest, x + rest, y, x + radius, y);
    path.close();
    path.finish()
}

/// How wide the card's border is.
fn border_width(scale: f32) -> f32 {
    scale.round().max(1.0)
}

fn solid([r, g, b]: [u8; 3], opacity: f32) -> Paint<'static> {
    let mut paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    paint.set_color_rgba8(r, g, b, (opacity * 255.0).round() as u8);
    paint
}

/// GDI draws no alpha, so the text is drawn white on black and its brightness taken for coverage.
/// Drawn larger and averaged, since GDI fits small text to whole pixels, which looks rough.
fn draw_text(text: &str, size: f32) -> Option<Mask> {
    const LARGER: i32 = 4;
    static LOADED: OnceLock<()> = OnceLock::new();
    LOADED.get_or_init(|| {
        let count = 0;
        // Only this process sees it. Without it GDI picks another font.
        let _ =
            unsafe { AddFontMemResourceEx(FONT.as_ptr().cast(), FONT.len() as u32, None, &count) };
    });

    let mut text: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        let dc = CreateCompatibleDC(None);
        let font = CreateFontW(
            -(size * LARGER as f32).round() as i32,
            0,
            0,
            0,
            FW_MEDIUM.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            ANTIALIASED_QUALITY,
            0,
            w!("Geist Medium"),
        );
        let old_font = SelectObject(dc, font.into());
        let format = DT_SINGLELINE | DT_NOPREFIX;
        let mut area = RECT::default();
        DrawTextW(dc, &mut text, &mut area, format | DT_CALCRECT);
        let mask = (|| {
            let across = |length: i32| (length + LARGER - 1) / LARGER;
            let small = IntSize::from_wh(across(area.right) as u32, across(area.bottom) as u32)?;
            let width = small.width() as i32 * LARGER;
            let height = small.height() as i32 * LARGER;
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
            let large = std::slice::from_raw_parts(bits.cast::<[u8; 4]>(), (width * height) as _);
            let larger = LARGER as usize;
            let coverage = (0..(small.height() * small.width()) as usize)
                .map(|at| {
                    let row = small.width() as usize;
                    let (x, y) = (at % row * larger, at / row * larger);
                    let sum: u32 = (y..y + larger)
                        .flat_map(|y| &large[y * width as usize + x..][..larger])
                        .map(|pixel| u32::from(pixel[1]))
                        .sum();
                    (sum / (LARGER * LARGER) as u32) as u8
                })
                .collect();
            SelectObject(dc, old_bitmap);
            let _ = DeleteObject(bitmap.into());
            Mask::from_vec(coverage, small)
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

    fn sprite(scale: f32) -> Sprite {
        let style = CursorStyle {
            color: [90, 120, 255],
            look: Look::DARK,
        };
        Sprite::new(&style, scale)
    }

    #[test]
    fn the_tip_is_drawn_and_the_corner_is_not() {
        let sprite = sprite(1.0);
        let frame = sprite.frame(None, None).unwrap();
        let tip = sprite.tip() as u32;
        assert_eq!(frame.pixel(tip + 4, tip + 4).unwrap().alpha(), 255);
        assert_eq!(frame.pixel(0, 0).unwrap().alpha(), 0);
    }

    #[test]
    fn stays_inside_its_picture() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let sprite = sprite(scale);
            for pressed in [None, Some(0), Some(90), Some(200), Some(400)] {
                let frame = sprite
                    .frame(pressed.map(Duration::from_millis), None)
                    .unwrap();
                let last = frame.width() - 1;
                for at in 0..=last {
                    for (x, y) in [(at, 0), (at, last), (0, at), (last, at)] {
                        let alpha = frame.pixel(x, y).unwrap().alpha();
                        assert_eq!(alpha, 0, "{pressed:?} at {scale} is cut off at {x}, {y}");
                    }
                }
            }
        }
    }

    fn pose<'a>(words: &'a Words, offset: (f32, f32), open: f32) -> CardPose<'a> {
        CardPose {
            offset,
            width: words.width() + 27.0,
            open,
            words: vec![Shown {
                words,
                shift: 0.0,
                opacity: 1.0,
                light: None,
            }],
        }
    }

    #[test]
    fn a_card_fits_in_its_picture() {
        let sprite = sprite(1.5);
        let words = Words::new("Needs your OK", 1.5).unwrap();
        for offset in [(21.0, 0.0), (0.0, 21.0), (-21.0, 0.0), (0.0, -21.0)] {
            for open in [0.4, 1.0, 1.08] {
                let card = pose(&words, offset, open);
                let frame = sprite.frame(None, Some(&card)).unwrap();
                let (right, bottom) = (frame.width() - 1, frame.height() - 1);
                let edges = (0..=right)
                    .flat_map(|x| [(x, 0), (x, bottom)])
                    .chain((0..=bottom).flat_map(|y| [(0, y), (right, y)]));
                for (x, y) in edges {
                    let alpha = frame.pixel(x, y).unwrap().alpha();
                    assert!(
                        alpha < 8,
                        "{offset:?} {open} is cut off at {x}, {y}: {alpha}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_light_brightens_the_text_under_it() {
        let sprite = sprite(1.0);
        let words = Words::new("mmmmmmmmmmmmmmmmmmmm", 1.0).unwrap();
        let brightest = |light: f32, from: f32| {
            let mut card = pose(&words, (0.0, 0.0), 1.0);
            card.words[0].light = Some(light);
            let frame = sprite.frame(None, Some(&card)).unwrap();
            let left = sprite.tip() as f32 + CARD_AT.0 + CARD_PADDING + from;
            let area = (0..20).flat_map(|x| (0..CARD_HEIGHT as u32).map(move |y| (x, y)));
            let top = sprite.tip() as u32 + CARD_AT.1 as u32;
            area.map(|(x, y)| frame.pixel(left as u32 + x, top + y).unwrap().green())
                .max()
        };
        assert!(brightest(10.0, 0.0) > brightest(10.0, 100.0));
        assert!(brightest(110.0, 0.0) < brightest(110.0, 100.0));
    }
}
