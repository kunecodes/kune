use std::io::Cursor;

use image::{ImageFormat, RgbaImage, imageops};
use windows::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleBitmap, CreateCompatibleDC,
        DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC, SelectObject,
    },
    Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow},
    UI::WindowsAndMessaging::{GetWindowRect, PW_RENDERFULLCONTENT},
};

use super::{list, order};
use crate::{Error, Screenshot, sketch::Sketch, view::View};

/// More than this only costs the agent tokens: models scale larger pictures down.
const MAX_SIDE: u32 = 1568;

/// A window as it was, with the menus and dialogs it had open.
pub(super) struct Frame {
    pixels: RgbaImage,
    area: RECT,
    window: RECT,
    /// Topmost first, the window itself last.
    layers: Vec<(HWND, RECT)>,
    look: Look,
}

/// Enough of a window to tell whether it still shows the same page, and much quicker than a `Frame`.
pub(super) struct Look {
    sketch: Sketch,
    stale: bool,
}

pub(super) fn look(hwnd: HWND) -> Result<Look, Error> {
    let print = Print::new(hwnd, &bounds(hwnd)?)?;
    Ok(Look {
        sketch: print.sketch(&list::title(hwnd)),
        stale: order::sleeps(hwnd),
    })
}

impl PartialEq for Frame {
    fn eq(&self, other: &Self) -> bool {
        self.pixels == other.pixels
    }
}

/// Works for covered windows too, and leaves out what covers them, agents' cursors included.
pub(super) fn window(hwnd: HWND) -> Result<Frame, Error> {
    let window = bounds(hwnd)?;
    let mut layers: Vec<_> = (list::popups(hwnd).into_iter())
        .filter_map(|popup| Some((popup, bounds(popup).ok()?)))
        .filter(|(_, at)| overlap(at, &window))
        .collect();
    layers.push((hwnd, window));
    let area = layers.iter().fold(window, |all, (_, at)| RECT {
        left: all.left.min(at.left),
        top: all.top.min(at.top),
        right: all.right.max(at.right),
        bottom: all.bottom.max(at.bottom),
    });
    let print = Print::new(hwnd, &window)?;
    let look = Look {
        sketch: print.sketch(&list::title(hwnd)),
        stale: order::sleeps(hwnd),
    };
    let mut print = Some(print);
    let mut pixels = RgbaImage::from_pixel(
        (area.right - area.left) as u32,
        (area.bottom - area.top) as u32,
        image::Rgba([0, 0, 0, 255]),
    );
    for (layer, at) in layers.iter().rev() {
        let (x, y) = (at.left - area.left, at.top - area.top);
        // The window comes first, and what it has open is laid over it.
        if let Some(print) = print.take() {
            let picture = solid(print.into_picture()?);
            imageops::replace(&mut pixels, &picture, x.into(), y.into());
        } else if let Ok(picture) = Print::new(*layer, at).and_then(Print::into_picture) {
            lay(&mut pixels, picture, x as u32, y as u32);
        }
    }
    Ok(Frame {
        pixels,
        area,
        window,
        layers,
        look,
    })
}

fn solid(mut picture: RgbaImage) -> RgbaImage {
    for pixel in picture.pixels_mut() {
        pixel[3] = 255;
    }
    picture
}

/// Around menus with shadows or round corners, Windows gives plain black, and it's all there is of
/// one that's closing.
fn lay(onto: &mut RgbaImage, picture: RgbaImage, left: u32, top: u32) {
    let (width, height) = picture.dimensions();
    let is_black = |x, y| picture.get_pixel(x, y).0[..3] == [0; 3];
    let mut outside = vec![false; (width * height) as usize];
    let mut edge: Vec<(u32, u32)> = (0..width)
        .flat_map(|x| [(x, 0), (x, height - 1)])
        .chain((0..height).flat_map(|y| [(0, y), (width - 1, y)]))
        .collect();
    while let Some((x, y)) = edge.pop() {
        let place = (y * width + x) as usize;
        if outside[place] || !is_black(x, y) {
            continue;
        }
        outside[place] = true;
        let beside = [
            (x.wrapping_sub(1), y),
            (x + 1, y),
            (x, y.wrapping_sub(1)),
            (x, y + 1),
        ];
        edge.extend(beside.into_iter().filter(|&(x, y)| x < width && y < height));
    }
    for (x, y, pixel) in solid(picture).enumerate_pixels() {
        if !outside[(y * width + x) as usize]
            && let Some(under) = onto.get_pixel_mut_checked(left + x, top + y)
        {
            *under = *pixel;
        }
    }
}

impl Frame {
    pub fn into_picture(self) -> Result<(Screenshot, Seen), Error> {
        let mut pixels = self.pixels;
        let longest = pixels.width().max(pixels.height());
        if longest > MAX_SIDE {
            let scaled = |side: u32| (side * MAX_SIDE / longest).max(1);
            let (width, height) = (scaled(pixels.width()), scaled(pixels.height()));
            pixels = imageops::resize(&pixels, width, height, imageops::FilterType::Triangle);
        }
        let (width, height) = pixels.dimensions();
        let mut png = Vec::new();
        pixels
            .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .map_err(|error| Error::Os(error.to_string()))?;
        let shot = Screenshot {
            png,
            width,
            height,
            stale: self.look.stale,
        };
        let seen = Seen {
            view: View {
                size: (width, height),
                area: (
                    self.area.left,
                    self.area.top,
                    self.area.right - self.area.left,
                    self.area.bottom - self.area.top,
                ),
            },
            window: self.window,
            layers: self.layers,
            sketch: self.look.sketch,
            refused: false,
            moves: false,
        };
        Ok((shot, seen))
    }
}

/// What a picture showed where.
pub(super) struct Seen {
    view: View,
    window: RECT,
    layers: Vec<(HWND, RECT)>,
    /// How the window looked then, or when an action last went there.
    sketch: Sketch,
    /// Whether the agent got it because the one before was of another page.
    refused: bool,
    /// Whether it never looks the same for long, like a game or a video.
    moves: bool,
}

impl Seen {
    /// Fails if the window shows another page by now, as when the person has switched tabs.
    pub fn check(&mut self, now: Look) -> Result<(), Error> {
        let Look { sketch: now, stale } = now;
        let same_title = self.sketch.same_title(&now);
        // Without a picture to go by, the title has to do.
        if self.sketch.is_other_page(&now) || stale && !same_title {
            // Still another one right after a new picture: it does that by itself.
            self.moves = same_title && (self.moves || self.refused);
            if !self.moves {
                return Err(Error::OtherPage);
            }
        }
        self.refused = false;
        self.sketch = now;
        Ok(())
    }

    /// Right after an action, what's different is the action's doing. But with another title too,
    /// the agent may be on a page it has never seen.
    pub fn follow(&mut self, now: Look) {
        if self.sketch.same_title(&now.sketch) {
            self.sketch = now.sketch;
        }
    }

    /// Where a spot is on the screen now, whatever shows there.
    pub fn place(&self, hwnd: HWND, (x, y): (u32, u32)) -> Result<POINT, Error> {
        let (x, y) = self.view.locate(x, y)?;
        let now = bounds(hwnd)?;
        Ok(POINT {
            x: x + now.left - self.window.left,
            y: y + now.top - self.window.top,
        })
    }

    /// For the picture that follows this one.
    pub fn hand_over(&self, next: &mut Self, refused: bool) {
        next.refused = refused;
        next.moves = self.moves && self.sketch.same_title(&next.sketch);
    }

    /// The window that's at a spot in the picture, and where on the screen that is now.
    pub fn find(&self, hwnd: HWND, x: u32, y: u32) -> Result<(HWND, POINT), Error> {
        let (x, y) = self.view.locate(x, y)?;
        let now = bounds(hwnd)?;
        let size = |at: &RECT| (at.right - at.left, at.bottom - at.top);
        if size(&now) != size(&self.window) {
            return Err(Error::Resized);
        }
        let moved = (now.left - self.window.left, now.top - self.window.top);
        let over = |layers: &[(HWND, RECT)], x, y| {
            (layers.iter())
                .find(|(_, at)| contains(at, x, y))
                .map(|(layer, _)| *layer)
        };
        let shown = over(&self.layers, x, y).ok_or(Error::Outside)?;
        let (x, y) = (x + moved.0, y + moved.1);
        // Something may have opened or closed there since.
        let there = (list::popups(hwnd).into_iter())
            .find(|popup| bounds(*popup).is_ok_and(|at| contains(&at, x, y)))
            .unwrap_or(hwnd);
        if there != shown {
            return Err(Error::Changed);
        }
        Ok((shown, POINT { x, y }))
    }
}

pub(super) fn contains(at: &RECT, x: i32, y: i32) -> bool {
    (at.left..at.right).contains(&x) && (at.top..at.bottom).contains(&y)
}

fn overlap(a: &RECT, b: &RECT) -> bool {
    a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
}

fn bounds(hwnd: HWND) -> Result<RECT, Error> {
    let at = match list::frame(hwnd) {
        Some(frame) => frame,
        None => whole(hwnd)?,
    };
    match at.right > at.left && at.bottom > at.top {
        true => Ok(at),
        false => Err(Error::Empty),
    }
}

fn whole(hwnd: HWND) -> Result<RECT, Error> {
    let mut at = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut at) }?;
    Ok(at)
}

/// A window as Windows gives it, invisible borders included.
struct Print {
    /// Blue, green, red and opacity.
    bytes: Vec<u8>,
    size: (u32, u32),
    /// Where its frame starts.
    corner: (u32, u32),
    frame: (u32, u32),
}

impl Print {
    fn new(hwnd: HWND, frame: &RECT) -> Result<Self, Error> {
        let bounds = whole(hwnd)?;
        let (width, height) = (bounds.right - bounds.left, bounds.bottom - bounds.top);
        if width <= 0 || height <= 0 {
            return Err(Error::Empty);
        }
        let bytes = pixels(hwnd, width, height)?;
        let left = (frame.left - bounds.left).clamp(0, width - 1);
        let top = (frame.top - bounds.top).clamp(0, height - 1);
        Ok(Self {
            bytes,
            size: (width as u32, height as u32),
            corner: (left as u32, top as u32),
            frame: (
                (frame.right - frame.left).clamp(1, width - left) as u32,
                (frame.bottom - frame.top).clamp(1, height - top) as u32,
            ),
        })
    }

    fn sketch(&self, title: &str) -> Sketch {
        Sketch::new(title, self.frame, |x, y| {
            let row = (self.corner.1 + y) as usize * self.size.0 as usize;
            let at = (row + (self.corner.0 + x) as usize) * 4;
            let [blue, green, red] = [0, 1, 2].map(|color| self.bytes[at + color] as u32);
            ((red * 3 + green * 6 + blue) / 10) as u8
        })
    }

    fn into_picture(mut self) -> Result<RgbaImage, Error> {
        for pixel in self.bytes.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        let mut picture = RgbaImage::from_raw(self.size.0, self.size.1, self.bytes)
            .ok_or_else(|| Error::Os("the picture came out incomplete".into()))?;
        let (left, top) = self.corner;
        let (width, height) = self.frame;
        Ok(imageops::crop(&mut picture, left, top, width, height).to_image())
    }
}

fn pixels(hwnd: HWND, width: i32, height: i32) -> Result<Vec<u8>, Error> {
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

#[cfg(test)]
mod tests {
    use image::Rgba;

    use super::*;

    const PAGE: Rgba<u8> = Rgba([200, 200, 200, 255]);
    const MENU: Rgba<u8> = Rgba([31, 31, 31, 255]);
    const BLACK: Rgba<u8> = Rgba([0, 0, 0, 0]);

    #[test]
    fn a_menu_covers_only_where_it_draws() {
        let mut page = RgbaImage::from_pixel(10, 10, PAGE);
        // A shadow, the menu in it, and a black letter in that.
        let menu = RgbaImage::from_fn(6, 6, |x, y| match (x, y) {
            (3, 3) => BLACK,
            (1..5, 1..5) => MENU,
            _ => BLACK,
        });
        lay(&mut page, menu, 6, 2);
        assert_eq!(page[(6, 2)], PAGE);
        assert_eq!(page[(7, 3)], MENU);
        assert_eq!(page[(9, 5)], Rgba([0, 0, 0, 255]));

        let before = page.clone();
        lay(&mut page, RgbaImage::from_pixel(5, 5, BLACK), 0, 0);
        assert!(page == before);
    }
}
