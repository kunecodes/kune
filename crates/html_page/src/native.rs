#![allow(unsafe_code)]

use std::{borrow::Cow, cell::Cell, pin::pin, ptr::null_mut, time::Duration};

use crate::offline::{NO_RTC, POLICY};
use base64::{Engine as _, prelude::BASE64_STANDARD};
use futures::{
    StreamExt as _,
    channel::mpsc::UnboundedSender,
    future::{Either, select},
};
use gpui::{BackgroundExecutor, Bounds, Pixels, SharedString, Window};
use raw_window_handle::{
    HandleError, HasWindowHandle, RawWindowHandle, Win32WindowHandle, WindowHandle,
};
use ui::Cover;
use webview2_com::{
    AcceleratorKeyPressedEventHandler, CallDevToolsProtocolMethodCompletedHandler,
    FocusChangedEventHandler,
    Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN, COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN,
        ICoreWebView2_3, ICoreWebView2_8,
    },
    NavigationStartingEventHandler, NewWindowRequestedEventHandler, TrySuspendCompletedHandler,
    take_pwstr,
};
use windows_core::{BOOL, HSTRING, Interface as _, PWSTR};
use windows_sys::Win32::{
    Foundation::HWND,
    Graphics::Gdi::{
        CombineRgn, CreateRectRgn, CreateRoundRectRgn, DeleteObject, RGN_DIFF, SetWindowRgn,
    },
    UI::{
        Input::KeyboardAndMouse::{
            GetFocus, GetKeyState, VK_BACK, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_F1, VK_F24,
            VK_HOME, VK_INSERT, VK_LEFT, VK_MENU, VK_RIGHT, VK_SHIFT, VK_UP,
        },
        WindowsAndMessaging::{
            DestroyWindow, FindWindowExW, GW_CHILD, GetWindow, IsChild, PostMessageW, WM_KEYDOWN,
            WM_SYSKEYDOWN,
        },
    },
};
use wry::{
    NewWindowResponse, PageLoadEvent, Rect, Theme, WebContext, WebView, WebViewBuilder,
    WebViewBuilderExtWindows, WebViewExtWindows,
    dpi::{PhysicalPosition, PhysicalSize},
    http::{Response, header},
};

const SCHEME: &str = "kune-page";
// How WebView2 is given a custom scheme.
const ORIGIN: &str = "http://kune-page.localhost/";
// The corners of what's cut out of a page, about as round as a menu's.
const CORNER: f32 = 8.;

// For a picture: nothing may pop up from a page the user hasn't opened, and a scrollbar says
// nothing there.
const POSE: &str = "for (const name of ['alert', 'confirm', 'prompt', 'print']) \
    globalThis[name] = () => null; \
    addEventListener('DOMContentLoaded', () => { \
        const style = document.createElement('style'); \
        style.textContent = '::-webkit-scrollbar { display: none }'; \
        document.head.append(style); \
    });";
// The page's size for one, in its own pixels: as narrow as the sidebar, so it's laid out alike.
const POSE_SIZE: (f32, f32) = (560., 350.);
// For charts to finish moving.
const POSE_SETTLE: Duration = Duration::from_millis(500);
const POSE_TIMEOUT: Duration = Duration::from_secs(8);

pub enum Event {
    Loaded,
    Focused,
    Link(String),
}

// The app's window, as wry needs it. It may close while a page is built, which fails the build.
#[derive(Clone, Copy)]
pub struct Parent(Win32WindowHandle);

impl Parent {
    pub fn of(window: &Window) -> Option<Self> {
        match HasWindowHandle::window_handle(window).ok()?.as_raw() {
            RawWindowHandle::Win32(handle) => Some(Self(handle)),
            _ => None,
        }
    }

    fn hwnd(self) -> HWND {
        self.0.hwnd.get() as HWND
    }
}

impl HasWindowHandle for Parent {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        // SAFETY: Windows checks a window handle on every use, so a stale one only fails.
        Ok(unsafe { WindowHandle::borrow_raw(self.0.into()) })
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Place {
    // Left, top, width and height in the window, in pixels.
    at: [i32; 4],
    // Left, top, right and bottom in the page, and the corners' diameter.
    holes: Vec<[i32; 5]>,
}

impl Place {
    pub fn new(bounds: Bounds<Pixels>, covers: &[Cover], scale: f32) -> Self {
        let pixels = |length: Pixels| (length.as_f32() * scale).round() as i32;
        let (left, top) = (pixels(bounds.left()), pixels(bounds.top()));
        let holes = (covers.iter())
            .filter(|cover| cover.bounds.intersects(&bounds))
            .map(|cover| {
                let hole = cover.bounds;
                [
                    pixels(hole.left()) - left,
                    pixels(hole.top()) - top,
                    pixels(hole.right()) - left,
                    pixels(hole.bottom()) - top,
                    (CORNER * 2. * scale).round() as i32,
                ]
            })
            .collect();
        let width = (pixels(bounds.right()) - left).max(0);
        let height = (pixels(bounds.bottom()) - top).max(0);
        Self {
            at: [left, top, width, height],
            holes,
        }
    }
}

pub struct Native {
    view: WebView,
    hwnd: HWND,
    placed: Option<Place>,
}

thread_local! {
    static BUILDING: Cell<usize> = const { Cell::new(0) };
}

// Awaited by a foreground task, which holds no borrow of the app: WebView2 needs its messages
// pumped, and wry's blocking build does that inside GPUI's update, which panics.
pub async fn build(
    parent: Option<Parent>,
    html: SharedString,
    dark: bool,
    events: UnboundedSender<Event>,
) -> Result<Native, String> {
    build_with(parent, html, dark, NO_RTC.into(), events).await
}

async fn build_with(
    parent: Option<Parent>,
    html: SharedString,
    dark: bool,
    script: String,
    events: UnboundedSender<Event>,
) -> Result<Native, String> {
    let parent = parent.ok_or("the window has no handle")?;
    BUILDING.set(BUILDING.get() + 1);
    let built = start(parent, html, dark, script, events).await;
    BUILDING.set(BUILDING.get() - 1);
    if built.is_err() && BUILDING.get() == 0 {
        remove_leftovers(parent.hwnd());
    }
    built
}

async fn start(
    parent: Parent,
    html: SharedString,
    dark: bool,
    script: String,
    events: UnboundedSender<Event>,
) -> Result<Native, String> {
    let mut context = WebContext::new(Some(paths::webview_dir().to_owned()));
    let loaded = events.clone();
    let view = WebViewBuilder::new_with_web_context(&mut context)
        .with_visible(false)
        .with_focused(false)
        .with_incognito(true)
        .with_theme(if dark { Theme::Dark } else { Theme::Light })
        .with_devtools(cfg!(debug_assertions))
        .with_browser_accelerator_keys(false)
        .with_initialization_script(script)
        .with_custom_protocol(SCHEME.into(), move |_, request| {
            let (status, body) = match request.uri().path() {
                "/" => (200, html.as_bytes().to_vec()),
                _ => (404, Vec::new()),
            };
            Response::builder()
                .status(status)
                .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
                .header(header::CONTENT_SECURITY_POLICY, POLICY)
                .header(header::CACHE_CONTROL, "no-store")
                .body(Cow::Owned(body))
                .unwrap_or_default()
        })
        .with_url(format!("{SCHEME}://localhost/"))
        .with_navigation_handler(|url| url.starts_with(ORIGIN))
        .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
        .with_download_started_handler(|_, _| false)
        .with_on_page_load_handler(move |event, _| {
            if matches!(event, PageLoadEvent::Finished) {
                loaded.unbounded_send(Event::Loaded).ok();
            }
        })
        .build_as_child_async(&parent)
        .await
        .map_err(|error| error.to_string())?;
    let hwnd = listen(&view, parent.hwnd() as isize, events).map_err(|error| error.to_string())?;
    Ok(Native {
        view,
        hwnd,
        placed: None,
    })
}

/// A PNG of the top of a page, and the web view it's from.
pub async fn picture(
    parent: Option<Parent>,
    html: SharedString,
    dark: bool,
    scale: f32,
    timers: &BackgroundExecutor,
) -> Result<(Native, Result<Vec<u8>, String>), String> {
    let (events, mut received) = futures::channel::mpsc::unbounded();
    let script = format!("{NO_RTC}{POSE}");
    let native = build_with(parent, html, dark, script, events).await?;
    let pose = async {
        native.pose(scale).map_err(|error| error.to_string())?;
        while !matches!(received.next().await, Some(Event::Loaded)) {}
        timers.timer(POSE_SETTLE).await;
        native.screenshot().await
    };
    let png = match select(pin!(pose), pin!(timers.timer(POSE_TIMEOUT))).await {
        Either::Left((png, _)) => png,
        Either::Right(_) => Err("it took too long".into()),
    };
    Ok((native, png))
}

// What wry doesn't tell: focus, the app's shortcuts, and whether the user clicked a link.
fn listen(
    view: &WebView,
    parent: isize,
    events: UnboundedSender<Event>,
) -> windows_core::Result<HWND> {
    let controller = view.controller();
    let webview = view.webview();
    let mut token = 0;
    let focused = events.clone();
    let clicked = events.clone();
    // SAFETY: COM calls on live objects, on the thread that made them.
    unsafe {
        controller.add_GotFocus(
            &FocusChangedEventHandler::create(Box::new(move |_, _| {
                focused.unbounded_send(Event::Focused).ok();
                Ok(())
            })),
            &mut token,
        )?;
        controller.add_AcceleratorKeyPressed(
            &AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let (mut kind, mut key, mut lparam) = (Default::default(), 0, 0);
                args.KeyEventKind(&mut kind)?;
                args.VirtualKey(&mut key)?;
                args.KeyEventLParam(&mut lparam)?;
                let message = match kind {
                    COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN => WM_KEYDOWN,
                    COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN => WM_SYSKEYDOWN,
                    _ => return Ok(()),
                };
                let held = |key: u16| GetKeyState(key as i32) < 0;
                if is_shortcut(key as u16, held(VK_CONTROL), held(VK_MENU), held(VK_SHIFT)) {
                    PostMessageW(parent as HWND, message, key as usize, lparam as isize);
                    args.SetHandled(true)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
        webview.add_NavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let (mut url, mut by_user) = (PWSTR::null(), BOOL::default());
                args.Uri(&mut url)?;
                args.IsUserInitiated(&mut by_user)?;
                follow(take_pwstr(url), by_user.as_bool(), &clicked);
                Ok(())
            })),
            &mut token,
        )?;
        webview.add_NewWindowRequested(
            &NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let (mut url, mut by_user) = (PWSTR::null(), BOOL::default());
                args.Uri(&mut url)?;
                args.IsUserInitiated(&mut by_user)?;
                follow(take_pwstr(url), by_user.as_bool(), &events);
                Ok(())
            })),
            &mut token,
        )?;
        let mut hwnd = Default::default();
        controller.ParentWindow(&mut hwnd)?;
        Ok(hwnd.0 as HWND)
    }
}

// Only a click opens the browser: a script could send what's in the page to any address.
fn follow(url: String, by_user: bool, events: &UnboundedSender<Event>) {
    let web = url.starts_with("https://") || url.starts_with("http://");
    if by_user && web && !url.starts_with(ORIGIN) {
        events.unbounded_send(Event::Link(url)).ok();
    }
}

// Whether a key pressed in a page is Kune's: a chord or a function key, unless it edits text.
fn is_shortcut(key: u16, ctrl: bool, alt: bool, shift: bool) -> bool {
    if (VK_F1..=VK_F24).contains(&key) {
        return true;
    }
    if [VK_CONTROL, VK_MENU, VK_SHIFT].contains(&key) {
        return false;
    }
    let edits = [
        VK_BACK, VK_DELETE, VK_INSERT, VK_LEFT, VK_RIGHT, VK_UP, VK_DOWN, VK_HOME, VK_END,
    ]
    .contains(&key)
        || (!shift && b"ACVXYZ".contains(&(key as u8)))
        || (shift && key == b'Z' as u16);
    // Both at once is AltGr, which types.
    match (ctrl, alt) {
        (true, false) => !edits,
        (false, true) => true,
        _ => false,
    }
}

impl Native {
    // Whether that shows it again.
    pub fn place(&mut self, place: Option<Place>) -> bool {
        if place == self.placed {
            return false;
        }
        let came_back = self.placed.is_none();
        match &place {
            Some(place) => {
                let [left, top, width, height] = place.at;
                if self.placed.as_ref().map(|placed| placed.at) != Some(place.at) {
                    let bounds = Rect {
                        position: PhysicalPosition::new(left, top).into(),
                        size: PhysicalSize::new(width, height).into(),
                    };
                    if let Err(error) = self.view.set_bounds(bounds) {
                        tracing::warn!("couldn't move a page: {error}");
                    }
                }
                self.cut(width, height, &place.holes);
                if self.placed.is_none() {
                    self.view.set_visible(true).ok();
                }
            }
            None => {
                self.view.set_visible(false).ok();
            }
        }
        self.placed = place;
        came_back
    }

    fn cut(&self, width: i32, height: i32, holes: &[[i32; 5]]) {
        // SAFETY: plain calls on our own child window; it owns the region once that's set.
        unsafe {
            if holes.is_empty() {
                SetWindowRgn(self.hwnd, null_mut(), 1);
                return;
            }
            let region = CreateRectRgn(0, 0, width, height);
            for [left, top, right, bottom, corner] in holes {
                // Its right and bottom edges are left out.
                let hole = CreateRoundRectRgn(*left, *top, right + 1, bottom + 1, *corner, *corner);
                CombineRgn(region, region, hole, RGN_DIFF);
                DeleteObject(hole);
            }
            SetWindowRgn(self.hwnd, region, 1);
        }
    }

    fn pose(&self, scale: f32) -> Result<(), Box<dyn std::error::Error>> {
        let (width, height) = POSE_SIZE;
        let pixels = |length: f32| (length * scale).round() as i32;
        let webview = self.view.webview();
        // SAFETY: a COM call on a live object, on the thread that made it.
        unsafe { webview.cast::<ICoreWebView2_8>()?.SetIsMuted(true) }?;
        Ok(self.wait_aside(pixels(width), pixels(height))?)
    }

    // Out of the window's sight, but shown: WebView2 doesn't draw a hidden page.
    fn wait_aside(&self, width: i32, height: i32) -> wry::Result<()> {
        self.view.set_bounds(Rect {
            position: PhysicalPosition::new(-2 * width, 0).into(),
            size: PhysicalSize::new(width, height).into(),
        })?;
        self.view.set_visible(true)
    }

    // Draws it where it can't be seen, for `place` to show once it's `painted`.
    pub fn prepare(&self, place: Place) {
        let [_, _, width, height] = place.at;
        if let Err(error) = self.wait_aside(width, height) {
            tracing::warn!("couldn't prepare a page: {error}");
        }
    }

    // Done once it has drawn itself. Until then its window is white.
    pub fn painted(&self) -> impl Future<Output = ()> + use<> {
        let script = "new Promise(done => \
            requestAnimationFrame(() => requestAnimationFrame(() => done(0))))";
        let drawn = self.call(
            "Runtime.evaluate",
            serde_json::json!({ "expression": script, "awaitPromise": true }),
        );
        async move {
            drawn.await.ok();
        }
    }

    // It's no longer wanted on screen, though `place` never put it there.
    pub fn put_away(&self) {
        if self.placed.is_none() {
            self.view.set_visible(false).ok();
        }
    }

    // Stops its scripts and gives back memory, until it's shown again. Only a hidden page can.
    pub fn suspend(&self) {
        let done = TrySuspendCompletedHandler::create(Box::new(|_, _| Ok(())));
        // SAFETY: a COM call on a live object, on the thread that made it.
        let asked = unsafe {
            (self.view.webview().cast::<ICoreWebView2_3>())
                .and_then(|webview| webview.TrySuspend(&done))
        };
        if let Err(error) = asked {
            tracing::debug!("couldn't suspend a page: {error}");
        }
    }

    fn call(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> impl Future<Output = Result<serde_json::Value, String>> + use<> {
        let (answer, answered) = futures::channel::oneshot::channel();
        let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(
            move |result, json: String| {
                answer.send(result.map(|_| json)).ok();
                Ok(())
            },
        ));
        let (method, params) = (HSTRING::from(method), HSTRING::from(params.to_string()));
        // SAFETY: a COM call on a live object, on the thread that made it.
        let asked =
            unsafe { (self.view.webview()).CallDevToolsProtocolMethod(&method, &params, &done) };
        async move {
            asked.map_err(|error| error.to_string())?;
            let json = (answered.await.map_err(|_| "the page is gone")?)
                .map_err(|error| error.to_string())?;
            serde_json::from_str(&json).map_err(|error| error.to_string())
        }
    }

    async fn screenshot(&self) -> Result<Vec<u8>, String> {
        let format = serde_json::json!({ "format": "png" });
        let shot = self.call("Page.captureScreenshot", format).await?;
        (shot["data"].as_str())
            .and_then(|data| BASE64_STANDARD.decode(data).ok())
            .ok_or_else(|| "it isn't a picture".into())
    }

    pub fn focus(&self) {
        if self.placed.is_some() && !self.has_keys() {
            self.view.focus().ok();
        }
    }

    pub fn unfocus(&self) {
        if self.has_keys() {
            self.view.focus_parent().ok();
        }
    }

    fn has_keys(&self) -> bool {
        // SAFETY: both only read.
        unsafe {
            let focus = GetFocus();
            !focus.is_null() && (focus == self.hwnd || IsChild(self.hwnd, focus) != 0)
        }
    }
}

// A build that fails leaves its empty window over the app, where it takes the clicks.
fn remove_leftovers(parent: HWND) {
    let class: Vec<u16> = "WRY_WEBVIEW\0".encode_utf16().collect();
    let mut after = null_mut();
    // SAFETY: only windows wry made as our children, with no page in them.
    unsafe {
        loop {
            let found = FindWindowExW(parent, after, class.as_ptr(), std::ptr::null());
            if found.is_null() {
                return;
            }
            if GetWindow(found, GW_CHILD).is_null() {
                DestroyWindow(found);
            } else {
                after = found;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::{point, px, size};

    use super::*;

    fn bounds(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    #[test]
    fn cuts_out_only_what_lies_over_it() {
        let cover = |bounds| Cover {
            bounds,
            whole: false,
        };
        let covers = [
            cover(bounds(90., 40., 50., 30.)),
            cover(bounds(0., 0., 20., 20.)),
        ];
        let place = Place::new(bounds(100., 50., 200., 300.), &covers, 1.5);
        assert_eq!(place.at, [150, 75, 300, 450]);
        assert_eq!(place.holes, [[-15, -15, 60, 30, 24]]);
    }

    #[test]
    fn shortcuts_go_to_the_app_and_editing_stays() {
        let ctrl = |key: u8| is_shortcut(key as u16, true, false, false);
        assert!(ctrl(b'K') && ctrl(b'W') && ctrl(b'1'));
        assert!(!ctrl(b'C') && !ctrl(b'V') && !ctrl(b'Z'));
        assert!(!is_shortcut(VK_LEFT, true, false, false));
        assert!(is_shortcut(VK_F1, false, false, false));
        // AltGr, a plain arrow, ctrl on its own.
        assert!(!is_shortcut(b'E' as u16, true, true, false));
        assert!(!is_shortcut(VK_DOWN, false, false, false));
        assert!(!is_shortcut(VK_CONTROL, true, false, false));
    }

    #[test]
    fn only_a_click_leaves_the_page() {
        let (events, mut received) = futures::channel::mpsc::unbounded();
        follow("https://a.b/".into(), false, &events);
        follow("file:///c:/".into(), true, &events);
        follow(ORIGIN.into(), true, &events);
        assert!(received.try_recv().is_err());
        follow("https://a.b/".into(), true, &events);
        assert!(matches!(received.try_recv(), Ok(Event::Link(url)) if url == "https://a.b/"));
    }
}
