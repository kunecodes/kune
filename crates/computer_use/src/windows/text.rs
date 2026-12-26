use std::sync::OnceLock;

use tiny_skia::{IntSize, Mask};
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

use crate::paint::FONT;

/// GDI draws no alpha, so the text is drawn white on black and its brightness taken for coverage.
/// Drawn larger and averaged, since GDI fits small text to whole pixels, which looks rough.
pub(crate) fn draw_text(text: &str, size: f32) -> Option<Mask> {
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
