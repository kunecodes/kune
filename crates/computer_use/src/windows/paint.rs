use std::{f32::consts::PI, sync::OnceLock, time::Duration};

use tiny_skia::{
    ColorU8, FillRule, FilterQuality, IntSize, LineJoin, Paint, Path, PathBuilder, Pattern, Pixmap,
    Rect, SpreadMode, Stroke, StrokeDash, Transform,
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

/// How far the card may trail behind.
pub(super) const LEASH: f32 = 16.0;
pub(super) const PRESS: Duration = Duration::from_millis(420);

const FONT: &[u8] = include_bytes!("../../../../assets/fonts/Geist-Medium.ttf");
const FONT_SIZE: f32 = 12.0;
const MAX_LABEL: usize = 32;

/// Around the tip, for a click's ring.
const ROOM: f32 = 24.0;
const CARD_AT: (f32, f32) = (14.0, 18.0);
/// The card's height, and its width without the name.
const CARD: f32 = 26.0;
const CARD_RADIUS: f32 = 9.0;
const NAME_PADDING: f32 = 9.0;
/// How far the card's shadow spreads, and how much lower than the card it is.
const SHADOW: (f32, f32) = (12.0, 4.0);
const SHADOW_LAYERS: usize = 10;

// The mark's centre line, in the units of `assets/logo/logo.svg`, as in `ui`'s `mark_spinner.rs`.
const MARK_SIZE: f32 = 15.0 / 396.0;
const MARK_CENTER: f32 = 256.0;
const MARK_STROKE: f32 = 60.0;
const MARK_LENGTH: f32 = 2.0 * 124.0 + 2.0 * PI * 84.0 + 24.0;
const TRACK_OPACITY: f32 = 0.16;

/// An agent's cursor at one scale: a pointer, and a card with the Kune mark and the agent's name.
pub(super) struct Sprite {
    color: [u8; 3],
    look: Look,
    scale: f32,
    name: Option<Pixmap>,
}

/// What of a cursor moves.
pub(super) struct Pose {
    /// How far the card is from its place, in pixels.
    pub card: (f32, f32),
    /// How much of the name is out, from 0 to 1.
    pub name: f32,
    /// How far the mark is in drawing itself, from 0 to 1. Whole without.
    pub mark: Option<f32>,
    /// Since the last click.
    pub pressed: Option<Duration>,
}

impl Sprite {
    pub fn new(style: &CursorStyle, scale: f32) -> Self {
        let label = style.label.trim();
        let label = match label.char_indices().nth(MAX_LABEL) {
            Some((end, _)) => format!("{}…", label[..end].trim_end()),
            None => label.to_string(),
        };
        Self {
            color: style.color,
            look: style.look,
            scale,
            name: (!label.is_empty())
                .then(|| draw_text(&label, FONT_SIZE * scale, style.look.text))
                .flatten(),
        }
    }

    /// Where the tip is in the picture.
    pub fn tip(&self) -> i32 {
        (ROOM * self.scale).round() as i32
    }

    fn name_width(&self) -> f32 {
        (self.name.as_ref()).map_or(0.0, |name| name.width() as f32 + NAME_PADDING * self.scale)
    }

    pub fn frame(&self, pose: &Pose) -> Option<Pixmap> {
        let least = ROOM + LEASH + CARD + SHADOW.0;
        let width = (least + CARD_AT.0) * self.scale + self.name_width();
        let height = (least + CARD_AT.1 + SHADOW.1) * self.scale;
        let mut frame = Pixmap::new(width.ceil() as u32, height.ceil() as u32)?;
        self.draw_card(&mut frame, pose)?;
        if let Some(pressed) = pose.pressed {
            self.draw_ring(&mut frame, pressed);
        }
        self.draw_pointer(&mut frame, pose.pressed)?;
        Some(frame)
    }

    fn draw_card(&self, frame: &mut Pixmap, pose: &Pose) -> Option<()> {
        let scale = self.scale;
        // On whole pixels, or the text and the border would blur.
        let x = (self.tip() as f32 + CARD_AT.0 * scale + pose.card.0).round();
        let y = (self.tip() as f32 + CARD_AT.1 * scale + pose.card.1).round();
        let height = (CARD * scale).round();
        let out = (self.name_width() * pose.name.clamp(0.0, 1.0)).round();
        let width = height + out;
        let radius = CARD_RADIUS * scale;
        let still = Transform::identity();

        for layer in 0..SHADOW_LAYERS {
            let grow = SHADOW.0 * scale * (1.0 - layer as f32 / SHADOW_LAYERS as f32);
            // Denser closer to the card, like a blurred shadow.
            let opacity = 0.22 * (2 * layer + 1) as f32 / SHADOW_LAYERS.pow(2) as f32;
            let shape = rounded(
                x - grow,
                y - grow,
                width + 2.0 * grow,
                height + 2.0 * grow,
                radius + grow,
            )?;
            let below = Transform::from_translate(0.0, SHADOW.1 * scale);
            frame.fill_path(
                &shape,
                &solid([0; 3], opacity),
                FillRule::Winding,
                below,
                None,
            );
        }
        let line = scale.round().max(1.0);
        let outer = rounded(x, y, width, height, radius)?;
        let inner = rounded(
            x + line,
            y + line,
            width - 2.0 * line,
            height - 2.0 * line,
            radius - line,
        )?;
        let (border, card) = (solid(self.look.border, 1.0), solid(self.look.card, 1.0));
        frame.fill_path(&outer, &border, FillRule::Winding, still, None);
        frame.fill_path(&inner, &card, FillRule::Winding, still, None);

        self.draw_mark(frame, (x + height / 2.0, y + height / 2.0), pose.mark)?;

        let shown = out - line;
        if let (Some(name), true) = (&self.name, shown >= 1.0) {
            let top = y + ((height - name.height() as f32) / 2.0).round();
            let paint = Paint {
                shader: Pattern::new(
                    name.as_ref(),
                    SpreadMode::Pad,
                    FilterQuality::Nearest,
                    1.0,
                    Transform::from_translate(x + height, top),
                ),
                ..Paint::default()
            };
            let area = Rect::from_xywh(
                x + height,
                top,
                shown.min(name.width() as f32),
                name.height() as f32,
            )?;
            frame.fill_rect(area, &paint, still, None);
        }
        Some(())
    }

    fn draw_mark(&self, frame: &mut Pixmap, center: (f32, f32), round: Option<f32>) -> Option<()> {
        let mark = mark()?;
        let place = Transform::from_translate(-MARK_CENTER, -MARK_CENTER)
            .post_scale(MARK_SIZE * self.scale, MARK_SIZE * self.scale)
            .post_translate(center.0, center.1);
        let whole = Stroke {
            width: MARK_STROKE,
            ..Stroke::default()
        };
        let Some(round) = round else {
            frame.stroke_path(&mark, &solid(self.color, 1.0), &whole, place, None);
            return Some(());
        };
        let track = solid(self.color, TRACK_OPACITY);
        frame.stroke_path(&mark, &track, &whole, place, None);
        let (dashes, opacity) = strokes(round);
        let drawn = Stroke {
            dash: StrokeDash::new(dashes.map(|part| part * MARK_LENGTH).to_vec(), 0.0),
            ..whole
        };
        frame.stroke_path(&mark, &solid(self.color, opacity), &drawn, place, None);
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

/// What to draw of the mark's line, as dashes and gaps in parts of its length, and how opaque:
/// two strokes grow from the ends, join in the middle and leave the way they came.
fn strokes(round: f32) -> ([f32; 4], f32) {
    let ease = |x: f32| {
        let x = x.clamp(0.0, 1.0);
        x * x * (3.0 - 2.0 * x)
    };
    let drawn = ease(round / 0.42) / 2.0;
    let gone = ease((round - 0.54) / 0.38) / 2.0;
    let opacity = ease(round / 0.18) * (1.0 - ease((round - 0.78) / 0.14));
    let dashes = if drawn >= 0.5 {
        // One stroke once joined: two would leave a seam in the middle.
        [0.0, gone, 1.0 - 2.0 * gone, 2.0]
    } else {
        [drawn, 1.0 - 2.0 * drawn, drawn, 2.0]
    };
    (dashes, opacity)
}

fn mark() -> Option<Path> {
    // Of a quarter circle's radius, how far its curve's handles reach.
    let reach = 84.0 * 0.5523;
    let mut path = PathBuilder::new();
    path.move_to(88.0, 144.0);
    path.line_to(88.0, 268.0);
    path.cubic_to(88.0, 268.0 + reach, 172.0 - reach, 352.0, 172.0, 352.0);
    path.cubic_to(172.0 + reach, 352.0, 256.0, 268.0 + reach, 256.0, 268.0);
    path.line_to(256.0, 244.0);
    path.cubic_to(256.0, 244.0 - reach, 340.0 - reach, 160.0, 340.0, 160.0);
    path.cubic_to(340.0 + reach, 160.0, 424.0, 244.0 - reach, 424.0, 244.0);
    path.line_to(424.0, 368.0);
    path.finish()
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
fn draw_text(text: &str, size: f32, [r, g, b]: [u8; 3]) -> Option<Pixmap> {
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
        let picture = (|| {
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
            let mut picture = Pixmap::new(small.width(), small.height())?;
            let row = small.width() as usize;
            let larger = LARGER as usize;
            for (at, pixel) in picture.pixels_mut().iter_mut().enumerate() {
                let (x, y) = (at % row * larger, at / row * larger);
                let sum: u32 = (y..y + larger)
                    .flat_map(|y| &large[y * width as usize + x..][..larger])
                    .map(|pixel| u32::from(pixel[1]))
                    .sum();
                let coverage = (sum / (LARGER * LARGER) as u32) as u8;
                *pixel = ColorU8::from_rgba(r, g, b, coverage).premultiply();
            }
            SelectObject(dc, old_bitmap);
            let _ = DeleteObject(bitmap.into());
            Some(picture)
        })();
        SelectObject(dc, old_font);
        let _ = DeleteObject(font.into());
        let _ = DeleteDC(dc);
        picture
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REST: Pose = Pose {
        card: (0.0, 0.0),
        name: 1.0,
        mark: None,
        pressed: None,
    };

    fn sprite(label: &str, scale: f32) -> Sprite {
        let style = CursorStyle {
            label: label.into(),
            color: [90, 120, 255],
            look: Look::DARK,
        };
        Sprite::new(&style, scale)
    }

    #[test]
    fn a_label_makes_room_for_itself() {
        let width = |label, scale| sprite(label, scale).frame(&REST).unwrap().width();
        let named = width("Fix the login page", 1.0);
        assert!(named > width("", 1.0) + 60);
        assert!(width("Fix the login page", 2.0) > named * 3 / 2);
        let long = "Fix the login page and everything else that is broken";
        assert!(width(long, 1.0) < 2 * named + 60);
    }

    #[test]
    fn the_tip_is_drawn_and_the_corner_is_not() {
        let sprite = sprite("Kune", 1.0);
        let frame = sprite.frame(&REST).unwrap();
        let tip = sprite.tip() as u32;
        assert_eq!(frame.pixel(tip + 4, tip + 4).unwrap().alpha(), 255);
        assert_eq!(frame.pixel(0, 0).unwrap().alpha(), 0);
    }

    #[test]
    fn the_name_tucks_away() {
        let sprite = sprite("Fix the login page", 1.0);
        let opaque = |name| {
            let frame = sprite.frame(&Pose { name, ..REST }).unwrap();
            let pixels = frame.pixels().iter();
            pixels.filter(|pixel| pixel.alpha() == 255).count()
        };
        assert!(opaque(1.0) > opaque(0.5) + 500);
        assert!(opaque(0.5) > opaque(0.0) + 500);
    }

    #[test]
    fn stays_inside_its_picture() {
        let sprite = sprite("Fix the login page", 1.5);
        let far = LEASH * 1.5;
        for card in [(far, 0.0), (0.0, far), (-far, 0.0), (0.0, -far)] {
            let pressed = Some(PRESS / 2);
            let pose = Pose {
                card,
                pressed,
                ..REST
            };
            let frame = sprite.frame(&pose).unwrap();
            let (right, bottom) = (frame.width() - 1, frame.height() - 1);
            let edges = (0..=right)
                .flat_map(|x| [(x, 0), (x, bottom)])
                .chain((0..=bottom).flat_map(|y| [(0, y), (right, y)]));
            for (x, y) in edges {
                let alpha = frame.pixel(x, y).unwrap().alpha();
                assert!(alpha < 16, "{card:?} is cut off at {x}, {y}: {alpha}");
            }
        }
    }

    #[test]
    fn the_mark_joins_without_a_jump() {
        let inked = |round| {
            let ([first, _, second, _], opacity) = strokes(round);
            (first + second) * opacity
        };
        let mut last = inked(0.0);
        for step in 0..=200 {
            let now = inked(step as f32 / 200.0);
            assert!((now - last).abs() < 0.06, "at {step}: {now} after {last}");
            last = now;
        }
        assert!(last < 0.01);
    }
}
