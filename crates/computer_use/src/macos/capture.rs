use std::{
    collections::HashMap,
    io::Cursor,
    sync::{LazyLock, Mutex, OnceLock, PoisonError, mpsc},
    time::Duration,
};

use block2::RcBlock;
use image::{ImageFormat, RgbaImage, imageops};
use objc2::{
    class, msg_send,
    rc::{Allocated, Retained},
    runtime::{AnyClass, AnyObject, Bool},
    sel,
};
use objc2_core_graphics::{CGDataProvider, CGImage, CGImageByteOrderInfo, CGMainDisplayID};
use objc2_foundation::{NSArray, NSBundle, NSError, NSString};

use super::{
    access,
    area::Area,
    list::{self, Handle, Shown},
    screen::scale_at,
};
use crate::{Access, Error, Screenshot, sketch::Sketch, view::View};

/// More than this only costs the agent tokens: models scale larger pictures down.
const MAX_SIDE: u32 = 1568;
/// The first picture waits for macOS, which may ask the person first.
const ANSWER_LIMIT: Duration = Duration::from_secs(10);
const FRAMEWORK: &str = "/System/Library/Frameworks/ScreenCaptureKit.framework";

/// A window as it was, with the menus and bubbles it had open.
pub(super) struct Frame {
    pixels: RgbaImage,
    area: Area,
    window: Area,
    /// Topmost first, the window itself last.
    layers: Vec<(u32, Area)>,
    look: Look,
}

/// Enough of a window to tell whether it still shows the same page.
pub(super) struct Look(Sketch);

/// How far apart a color may be in two pictures of the same: a window's edge flickers by one.
const NOISE: u8 = 2;

impl PartialEq for Frame {
    fn eq(&self, other: &Self) -> bool {
        self.pixels.dimensions() == other.pixels.dimensions()
            && (self.pixels.as_raw().chunks(4096))
                .zip(other.pixels.as_raw().chunks(4096))
                .all(|(own, other)| {
                    let apart = own
                        .iter()
                        .zip(other)
                        .map(|(own, other)| own.abs_diff(*other));
                    apart.fold(0, u8::max) <= NOISE
                })
    }
}

pub(super) fn look(window: &Handle) -> Result<Look, Error> {
    let pixels = picture(window.id, &window.area, density(&window.area))?;
    Ok(sketch(&window.title, &pixels))
}

/// How a window looks right now, while the agent goes on.
pub(super) struct Glance {
    window: Handle,
    taken: Option<Taken>,
}

impl Glance {
    pub fn at(window: Handle) -> Self {
        let taken = targets()
            .get(&window.id)
            .map(|target| start(target, &window.area, density(&window.area)));
        Self { window, taken }
    }

    pub fn look(self) -> Result<Look, Error> {
        match self.taken.map(finish) {
            Some(Ok(pixels)) => Ok(sketch(&self.window.title, &pixels)),
            _ => look(&self.window),
        }
    }
}

fn sketch(title: &str, pixels: &RgbaImage) -> Look {
    Look(Sketch::new(title, pixels.dimensions(), |x, y| {
        let [red, green, blue, _] = pixels.get_pixel(x, y).0.map(u32::from);
        ((red * 3 + green * 6 + blue) / 10) as u8
    }))
}

/// Works for covered windows too, and leaves out what covers them, agents' cursors included.
pub(super) fn window(handle: &Handle) -> Result<Frame, Error> {
    let density = density(&handle.area);
    let own = picture(handle.id, &handle.area, density)?;
    let look = sketch(&handle.title, &own);
    let layers: Vec<(u32, Area)> = (list::popups(handle).into_iter())
        .map(|popup| (popup.id, popup.area))
        .chain([(handle.id, handle.area)])
        .collect();
    if layers.len() == 1 {
        return Ok(Frame {
            pixels: on_black(own),
            area: handle.area,
            window: handle.area,
            layers,
            look,
        });
    }
    let area = (layers.iter()).fold(handle.area, |all, (_, at)| all.around(at));
    let length = |points: i32| (points as f32 * density).round() as i64;
    let place = |at: &Area| (length(at.left - area.left), length(at.top - area.top));
    let (width, height) = area.size();
    let mut pixels = RgbaImage::from_pixel(
        length(width) as u32,
        length(height) as u32,
        image::Rgba([0, 0, 0, 255]),
    );
    let (x, y) = place(&handle.area);
    imageops::overlay(&mut pixels, &own, x, y);
    for (id, at) in layers.iter().rev().skip(1) {
        // One may have closed meanwhile.
        if let Ok(popup) = picture(*id, at, density) {
            let (x, y) = place(at);
            imageops::overlay(&mut pixels, &popup, x, y);
        }
    }
    Ok(Frame {
        pixels,
        area,
        window: handle.area,
        layers,
        look,
    })
}

fn on_black(mut pixels: RgbaImage) -> RgbaImage {
    for pixel in pixels.pixels_mut().filter(|pixel| pixel.0[3] < 255) {
        let [red, green, blue, alpha] = pixel.0;
        let dim = |color: u8| (u32::from(color) * u32::from(alpha) / 255) as u8;
        pixel.0 = [dim(red), dim(green), dim(blue), 255];
    }
    pixels
}

/// Pixels for each point, so that a window fits in the largest picture.
fn density(area: &Area) -> f32 {
    let (width, height) = area.size();
    let (x, y) = area.middle();
    scale_at(x.into(), y.into()).min(MAX_SIDE as f32 / width.max(height).max(1) as f32)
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
            stale: false,
        };
        let (wide, high) = self.area.size();
        let seen = Seen {
            view: View {
                size: (width, height),
                area: (self.area.left, self.area.top, wide, high),
            },
            window: self.window,
            layers: self.layers,
            sketch: self.look.0,
            refused: false,
            moves: false,
        };
        Ok((shot, seen))
    }
}

/// What a picture showed where.
pub(super) struct Seen {
    view: View,
    window: Area,
    layers: Vec<(u32, Area)>,
    /// How the window looked then, or when an action last went there.
    sketch: Sketch,
    /// Whether the agent got it because the one before was of another page.
    refused: bool,
    /// Whether it never looks the same for long, like a game or a video.
    moves: bool,
}

/// What's at a spot in a picture, and where on the screen that is now.
pub(super) struct Spotted {
    /// The window itself, or something it has open.
    pub over: u32,
    pub over_area: Area,
    pub x: i32,
    pub y: i32,
}

impl Seen {
    /// Fails if the window shows another page by now, as when the person has switched tabs.
    pub fn check(&mut self, Look(now): Look) -> Result<(), Error> {
        if self.sketch.is_other_page(&now) {
            // Still another one right after a new picture: it does that by itself.
            self.moves = self.sketch.same_title(&now) && (self.moves || self.refused);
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
    pub fn follow(&mut self, Look(now): Look) {
        if self.sketch.same_title(&now) {
            self.sketch = now;
        }
    }

    /// For the picture that follows this one.
    pub fn hand_over(&self, next: &mut Self, refused: bool) {
        next.refused = refused;
        next.moves = self.moves && self.sketch.same_title(&next.sketch);
    }

    /// Where a spot is on the screen now, whatever shows there.
    pub fn place(&self, window: &Handle, (x, y): (u32, u32)) -> Result<(i32, i32), Error> {
        let (x, y) = self.view.locate(x, y)?;
        let now = window.area;
        Ok((
            x + now.left - self.window.left,
            y + now.top - self.window.top,
        ))
    }

    pub fn find(&self, window: &Handle, x: u32, y: u32) -> Result<Spotted, Error> {
        if window.area.size() != self.window.size() {
            // After the check that it's in the picture at all.
            self.view.locate(x, y)?;
            return Err(Error::Resized);
        }
        let (left, top) = self.view.locate(x, y)?;
        let shown = (self.layers.iter())
            .find(|(_, at)| at.contains(left, top))
            .map(|(id, _)| *id)
            .ok_or(Error::Outside)?;
        let (x, y) = self.place(window, (x, y))?;
        // Something may have opened or closed there since.
        let there = (list::popups(window).into_iter()).find(|popup| popup.area.contains(x, y));
        let (over, over_area) = match there {
            Some(Shown { id, area, .. }) => (id, area),
            None => (window.id, window.area),
        };
        match over == shown {
            true => Ok(Spotted {
                over,
                over_area,
                x,
                y,
            }),
            false => Err(Error::Changed),
        }
    }
}

/// ScreenCaptureKit's own object for a window.
struct Target(Retained<AnyObject>);

// It only names the window.
unsafe impl Send for Target {}

static TARGETS: LazyLock<Mutex<HashMap<u32, Target>>> = LazyLock::new(Mutex::default);

/// Kune runs on systems without the framework, or without the part for single pictures, so it's
/// loaded only here.
fn is_available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        // Connects to the window server, without which the framework ends the process.
        CGMainDisplayID();
        NSBundle::bundleWithPath(&NSString::from_str(FRAMEWORK))
            .is_some_and(|bundle| unsafe { bundle.load() })
            && AnyClass::get(c"SCScreenshotManager").is_some()
    })
}

fn picture(id: u32, area: &Area, density: f32) -> Result<RgbaImage, Error> {
    access::check(Access::ScreenRecording)?;
    if !is_available() {
        return Err(Error::Os(
            "pictures of windows need macOS 14 or later".into(),
        ));
    }
    if area.is_empty() {
        return Err(Error::Empty);
    }
    let known = targets().remove(&id);
    let target = match known {
        Some(target) => target,
        None => find(id)?,
    };
    let taken = match capture(&target, area, density) {
        // The window may have been made anew since.
        Err(_) => {
            let target = find(id)?;
            let taken = capture(&target, area, density)?;
            targets().insert(id, target);
            return Ok(taken);
        }
        taken => taken,
    };
    targets().insert(id, target);
    taken
}

fn targets() -> std::sync::MutexGuard<'static, HashMap<u32, Target>> {
    TARGETS.lock().unwrap_or_else(PoisonError::into_inner)
}

fn find(id: u32) -> Result<Target, Error> {
    let (answer, answered) = mpsc::channel();
    let done = RcBlock::new(move |content: *mut AnyObject, error: *mut NSError| {
        let Some(content) = (unsafe { content.as_ref() }) else {
            let _ = answer.send(Err(described(error)));
            return;
        };
        let windows: Retained<NSArray<AnyObject>> = unsafe { msg_send![content, windows] };
        let mut all = targets();
        all.clear();
        for window in &windows {
            let id: u32 = unsafe { msg_send![&*window, windowID] };
            all.insert(id, Target(window.clone()));
        }
        drop(all);
        let _ = answer.send(Ok(()));
    });
    unsafe {
        let _: () = msg_send![
            class!(SCShareableContent),
            getShareableContentExcludingDesktopWindows: Bool::YES,
            onScreenWindowsOnly: Bool::NO,
            completionHandler: &*done
        ];
    }
    (answered.recv_timeout(ANSWER_LIMIT)).map_err(|_| Error::NotResponding)??;
    targets().remove(&id).ok_or(Error::NoWindow(id))
}

fn capture(target: &Target, area: &Area, density: f32) -> Result<RgbaImage, Error> {
    finish(start(target, area, density))
}

type Taken = mpsc::Receiver<Result<RgbaImage, Error>>;

fn finish(taken: Taken) -> Result<RgbaImage, Error> {
    (taken.recv_timeout(ANSWER_LIMIT)).map_err(|_| Error::NotResponding)?
}

fn start(target: &Target, area: &Area, density: f32) -> Taken {
    let (answer, answered) = mpsc::channel();
    let done = RcBlock::new(move |image: *mut CGImage, error: *mut NSError| {
        let image = unsafe { image.as_ref() };
        let _ = answer.send(match image {
            Some(image) => read(image),
            None => Err(described(error)),
        });
    });
    let (width, height) = area.size();
    let pixels = |points: i32| ((points as f32 * density).round() as usize).max(1);
    unsafe {
        let filter: Allocated<AnyObject> = msg_send![class!(SCContentFilter), alloc];
        let filter: Retained<AnyObject> =
            msg_send![filter, initWithDesktopIndependentWindow: &*target.0];
        let config: Retained<AnyObject> = msg_send![class!(SCStreamConfiguration), new];
        let _: () = msg_send![&*config, setWidth: pixels(width)];
        let _: () = msg_send![&*config, setHeight: pixels(height)];
        let _: () = msg_send![&*config, setShowsCursor: Bool::NO];
        let _: () = msg_send![&*config, setIgnoreShadowsSingleWindow: Bool::YES];
        // They're laid over it one by one instead, to know what's where.
        let responds: Bool = msg_send![&*config, respondsToSelector: sel!(setIncludeChildWindows:)];
        if responds.as_bool() {
            let _: () = msg_send![&*config, setIncludeChildWindows: Bool::NO];
        }
        let _: () = msg_send![
            class!(SCScreenshotManager),
            captureImageWithFilter: &*filter,
            configuration: &*config,
            completionHandler: &*done
        ];
    }
    answered
}

fn described(error: *mut NSError) -> Error {
    match unsafe { error.as_ref() } {
        Some(error) => Error::Os(error.localizedDescription().to_string()),
        None => Error::Os("the window couldn't be captured".into()),
    }
}

/// Its pixels come as blue, green, red and opacity, with the colors multiplied by that.
fn read(image: &CGImage) -> Result<RgbaImage, Error> {
    let broken = || Error::Os("the picture came out incomplete".into());
    let (width, height) = (CGImage::width(Some(image)), CGImage::height(Some(image)));
    let row = CGImage::bytes_per_row(Some(image));
    let little = CGImage::byte_order_info(Some(image)) == CGImageByteOrderInfo::Order32Little;
    if CGImage::bits_per_pixel(Some(image)) != 32 || !little {
        return Err(Error::Os("the picture has an unknown format".into()));
    }
    let provider = CGImage::data_provider(Some(image)).ok_or_else(broken)?;
    let data = CGDataProvider::data(Some(&provider)).ok_or_else(broken)?;
    // Nothing else has it, so it stays as it is.
    let bytes = unsafe { data.as_bytes_unchecked() };
    let mut pixels = vec![0; width * height * 4];
    for (line, out) in bytes.chunks(row).zip(pixels.chunks_mut((width * 4).max(1))) {
        let line = line.get(..width * 4).ok_or_else(broken)?.as_chunks::<4>().0;
        let out = out.as_chunks_mut::<4>().0;
        for (&[blue, green, red, alpha], out) in line.iter().zip(out.iter_mut()) {
            *out = [red, green, blue, alpha];
        }
        for pixel in out.iter_mut().filter(|pixel| !matches!(pixel[3], 0 | 255)) {
            let alpha = u32::from(pixel[3]);
            for color in &mut pixel[..3] {
                *color = (u32::from(*color) * 255 / alpha).min(255) as u8;
            }
        }
    }
    if bytes.len() < row * (height.max(1) - 1) + width * 4 {
        return Err(broken());
    }
    RgbaImage::from_raw(width as u32, height as u32, pixels).ok_or_else(broken)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flicker_is_no_change() {
        let area = Area {
            left: 0,
            top: 0,
            right: 8,
            bottom: 8,
        };
        let frame = |shade: u8| {
            let mut pixels = RgbaImage::from_pixel(8, 8, image::Rgba([255; 4]));
            pixels.put_pixel(7, 7, image::Rgba([shade, shade, shade, 255]));
            let look = sketch("", &pixels);
            Frame {
                pixels,
                area,
                window: area,
                layers: Vec::new(),
                look,
            }
        };
        assert!(frame(200) == frame(201));
        assert!(frame(200) != frame(210));
    }
}
