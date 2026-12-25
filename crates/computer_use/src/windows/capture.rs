use std::io::Cursor;

use image::{ImageFormat, RgbaImage, imageops};
use windows::Win32::{
    Foundation::{HWND, RECT},
    Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleBitmap, CreateCompatibleDC,
        DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC, SelectObject,
    },
    Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow},
    UI::WindowsAndMessaging::{GetWindowRect, PW_RENDERFULLCONTENT},
};

use super::list;
use crate::{Error, Screenshot};

/// More than this only costs the agent tokens: models scale larger pictures down.
const MAX_SIDE: u32 = 1568;

/// Works for covered windows too, and leaves out what covers them, agents' cursors included.
pub(super) fn window(hwnd: HWND) -> Result<Screenshot, Error> {
    let mut bounds = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut bounds) }?;
    let (width, height) = (bounds.right - bounds.left, bounds.bottom - bounds.top);
    if width <= 0 || height <= 0 {
        return Err(Error::Empty);
    }
    let mut pixels = print(hwnd, width, height)?;
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
        pixel[3] = 255;
    }
    let mut picture = RgbaImage::from_raw(width as u32, height as u32, pixels)
        .ok_or_else(|| Error::Os("the picture came out incomplete".into()))?;

    if let Some(frame) = list::frame(hwnd) {
        let left = (frame.left - bounds.left).clamp(0, width - 1) as u32;
        let top = (frame.top - bounds.top).clamp(0, height - 1) as u32;
        let wide = (frame.right - frame.left).max(1) as u32;
        let high = (frame.bottom - frame.top).max(1) as u32;
        picture = imageops::crop(&mut picture, left, top, wide, high).to_image();
    }
    let longest = picture.width().max(picture.height());
    if longest > MAX_SIDE {
        let scaled = |side: u32| (side * MAX_SIDE / longest).max(1);
        let (width, height) = (scaled(picture.width()), scaled(picture.height()));
        picture = imageops::resize(&picture, width, height, imageops::FilterType::Triangle);
    }

    let mut png = Vec::new();
    picture
        .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
        .map_err(|error| Error::Os(error.to_string()))?;
    Ok(Screenshot {
        png,
        width: picture.width(),
        height: picture.height(),
    })
}

fn print(hwnd: HWND, width: i32, height: i32) -> Result<Vec<u8>, Error> {
    let mut pixels = vec![0; width as usize * height as usize * 4];
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            // Negative: top row first.
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let printed = unsafe {
        let screen = GetDC(None);
        let memory = CreateCompatibleDC(Some(screen));
        let bitmap = CreateCompatibleBitmap(screen, width, height);
        let previous = SelectObject(memory, bitmap.into());
        let printed = PrintWindow(hwnd, memory, PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT)).as_bool();
        SelectObject(memory, previous);
        let lines = GetDIBits(
            memory,
            bitmap,
            0,
            height as u32,
            Some(pixels.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(memory);
        ReleaseDC(None, screen);
        printed && lines > 0
    };
    if printed {
        Ok(pixels)
    } else {
        Err(Error::Os("the window couldn't be captured".into()))
    }
}
