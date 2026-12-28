use std::{
    cell::RefCell,
    collections::HashMap,
    sync::{
        LazyLock, Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    thread::{self, Thread},
    time::Duration,
};

use dispatch2::DispatchQueue;
use objc2::{MainThreadMarker, MainThreadOnly, rc::Retained};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSScreenSaverWindowLevel, NSWindow, NSWindowCollectionBehavior,
    NSWindowStyleMask, NSWorkspace,
};
use objc2_core_foundation::{CFData, CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGDataProvider, CGDisplayBounds,
    CGDisplayCopyDisplayMode, CGDisplayMode, CGGetDisplaysWithPoint, CGImage, CGImageAlphaInfo,
    CGMainDisplayID,
};
use objc2_foundation::NSProcessInfo;
use objc2_quartz_core::CATransaction;
use tiny_skia::Pixmap;

use super::escape::Escapes;
use crate::{
    Error,
    motion::{self, Point},
};

const FRAME: Duration = Duration::from_millis(8);

/// What the thread that draws the cursors waits with.
pub(crate) struct Screen {
    escapes: Escapes,
}

pub(crate) struct Waker(Thread);

impl Waker {
    pub fn wake(&self) {
        self.0.unpark();
    }
}

impl Screen {
    /// On the thread that draws.
    pub fn open() -> (Self, Waker) {
        let thread = thread::current();
        let screen = Self {
            escapes: Escapes::new(thread.clone()),
        };
        (screen, Waker(thread))
    }

    pub fn listen(&mut self, on: bool) {
        self.escapes.listen(on);
    }

    /// Until it's woken or the time is over: zero is for the screen's next frame. Whether the
    /// person pressed escape twice meanwhile.
    pub fn wait(&mut self, next: Option<Duration>) -> bool {
        match next {
            Some(Duration::ZERO) => thread::sleep(FRAME),
            Some(wait) => thread::park_timeout(wait),
            None => thread::park(),
        }
        self.escapes.twice()
    }
}

/// How large to draw at a point, and how many pixels one of its units is: the same here, as the
/// screen counts in points.
pub(crate) fn density(at: Point) -> (f32, f32) {
    let scale = scale_at(at.x.into(), at.y.into());
    (scale, scale)
}

fn mode_at(x: f64, y: f64) -> Option<CFRetained<CGDisplayMode>> {
    let (mut display, mut count) = (0, 0);
    unsafe { CGGetDisplaysWithPoint(CGPoint::new(x, y), 1, &mut display, &mut count) };
    CGDisplayCopyDisplayMode(if count > 0 {
        display
    } else {
        CGMainDisplayID()
    })
}

/// How often apps there look at the mouse, in milliseconds. At 120 Hz they'd do so every 8, but
/// some of a stroke's points get lost below 12.
pub(super) fn stroke_frame(at: Point) -> f32 {
    const FAST: f32 = 12.0;
    let mode = mode_at(at.x.into(), at.y.into());
    // Low power mode halves it without saying so here.
    match CGDisplayMode::refresh_rate(mode.as_deref()) >= 100.0
        && !NSProcessInfo::processInfo().isLowPowerModeEnabled()
    {
        true => FAST,
        false => motion::FRAME,
    }
}

pub(super) fn scale_at(x: f64, y: f64) -> f32 {
    let mode = mode_at(x, y);
    let (points, pixels) = (
        CGDisplayMode::width(mode.as_deref()),
        CGDisplayMode::pixel_width(mode.as_deref()),
    );
    match points {
        0 => 1.0,
        points => pixels as f32 / points as f32,
    }
}

pub(crate) fn animations() -> bool {
    !NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

/// How high the main display is. AppKit counts from its bottom, everything else from its top.
pub(super) fn main_height() -> f64 {
    CGDisplayBounds(CGMainDisplayID()).size.height
}

/// A picture above everything that no click can hit.
pub(crate) struct Layer(u64);

struct Frame {
    picture: CFRetained<CGImage>,
    area: CGRect,
    opacity: f64,
}

/// The latest one of each, as the main thread may be too busy to show them all.
static FRAMES: LazyLock<Mutex<HashMap<u64, Frame>>> = LazyLock::new(Mutex::default);

// A finished picture never changes.
unsafe impl Send for Frame {}

thread_local! {
    /// AppKit's windows are for the main thread only.
    static WINDOWS: RefCell<HashMap<u64, Retained<NSWindow>>> = RefCell::default();
}

impl Layer {
    pub fn new() -> Result<Self, Error> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Ok(Self(NEXT.fetch_add(1, Ordering::Relaxed)))
    }

    pub fn raise(&self) {
        self.on_window(|window| window.orderFrontRegardless());
    }

    pub fn hide(&self) {
        frames().remove(&self.0);
        self.on_window(|window| window.orderOut(None));
    }

    /// With the pixel `tip` right and down from its corner at a point.
    pub fn show(&self, at: Point, tip: i32, picture: Pixmap, opacity: f32) {
        let scale = f64::from(density(at).0);
        let (width, height) = (picture.width() as f64, picture.height() as f64);
        let size = CGSize::new(width / scale, height / scale);
        // On whole pixels, or it would blur.
        let corner = |at: f32| ((f64::from(at) * scale).round() - f64::from(tip)) / scale;
        let origin = CGPoint::new(corner(at.x), main_height() - corner(at.y) - size.height);
        let Some(picture) = image(&picture) else {
            return;
        };
        let frame = Frame {
            picture,
            area: CGRect::new(origin, size),
            opacity: opacity.into(),
        };
        // One that's still there is on its way to the main thread already.
        if frames().insert(self.0, frame).is_none() {
            let id = self.0;
            DispatchQueue::main().exec_async(move || present(id));
        }
    }

    fn on_window(&self, act: fn(&NSWindow)) {
        let id = self.0;
        DispatchQueue::main().exec_async(move || {
            WINDOWS.with_borrow(|windows| windows.get(&id).map(|window| act(window)));
        });
    }
}

impl Drop for Layer {
    fn drop(&mut self) {
        let id = self.0;
        frames().remove(&id);
        DispatchQueue::main().exec_async(move || {
            let window = WINDOWS.with_borrow_mut(|windows| windows.remove(&id));
            if let Some(window) = window {
                window.orderOut(None);
            }
        });
    }
}

fn frames() -> std::sync::MutexGuard<'static, HashMap<u64, Frame>> {
    FRAMES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// On the main thread.
fn present(id: u64) {
    let (Some(frame), Some(main)) = (frames().remove(&id), MainThreadMarker::new()) else {
        return;
    };
    WINDOWS.with_borrow_mut(|windows| {
        let is_new = !windows.contains_key(&id);
        let window = windows.entry(id).or_insert_with(|| window(main));
        window.setFrame_display(frame.area, false);
        window.setAlphaValue(frame.opacity);
        if let Some(layer) = window.contentView().and_then(|view| view.layer()) {
            CATransaction::begin();
            CATransaction::setDisableActions(true);
            unsafe { layer.setContents(Some(frame.picture.as_ref())) };
            CATransaction::commit();
        }
        if is_new || !window.isVisible() {
            window.orderFrontRegardless();
        }
    });
}

fn window(main: MainThreadMarker) -> Retained<NSWindow> {
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(main),
            CGRect::default(),
            NSWindowStyleMask::Borderless,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    unsafe { window.setReleasedWhenClosed(false) };
    window.setOpaque(false);
    window.setBackgroundColor(Some(&NSColor::clearColor()));
    window.setHasShadow(false);
    window.setIgnoresMouseEvents(true);
    window.setLevel(NSScreenSaverWindowLevel);
    window.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Stationary
            | NSWindowCollectionBehavior::IgnoresCycle,
    );
    if let Some(view) = window.contentView() {
        view.setWantsLayer(true);
    }
    window
}

fn image(picture: &Pixmap) -> Option<CFRetained<CGImage>> {
    let data = CFData::from_bytes(picture.data());
    let provider = CGDataProvider::with_cf_data(Some(&data))?;
    let (width, height) = (picture.width() as usize, picture.height() as usize);
    unsafe {
        CGImage::new(
            width,
            height,
            8,
            32,
            width * 4,
            CGColorSpace::new_device_rgb().as_deref(),
            CGBitmapInfo(CGImageAlphaInfo::PremultipliedLast.0),
            Some(&provider),
            std::ptr::null(),
            false,
            CGColorRenderingIntent::RenderingIntentDefault,
        )
    }
}
