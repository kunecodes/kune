#[cfg(windows)]
mod native;
mod offline;
mod picture;

use std::{
    cell::{Cell, RefCell},
    io::Write as _,
    rc::{Rc, Weak},
    time::Instant,
};

use gpui::{
    App, Bounds, Context, ElementId, FocusHandle, Focusable, Global, InteractiveElement,
    IntoElement, ParentElement, Pixels, Render, SharedString, Styled, WeakEntity, Window, canvas,
    div, prelude::FluentBuilder, px,
};
#[cfg(windows)]
use gpui::{Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput, Point};
#[cfg(windows)]
use native::Place;
pub use picture::{PICTURE_WIDTH, PagePicture};
use theme::ActiveTheme;
use ui::{
    Button, ButtonVariant, Color, IconName, Side, Spinner, Text, TextSize, Tooltip, TooltipExt,
};

/// Whether pages can be shown inside the app here; elsewhere they open in the browser.
pub const EMBEDS: bool = cfg!(windows);

// Each is a browser tab's worth of memory. More than these are suspended: they keep what's in
// them, but don't run while they're hidden.
#[cfg(windows)]
const MAX_AWAKE: usize = 4;
#[cfg(windows)]
const MAX_LIVE: usize = 16;
// A page that isn't done is shown anyway: it may be waiting on a dialog of its own.
#[cfg(windows)]
const LOAD_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);
// Keeps the sidebar's resize handle free, half of which lies over its content.
const HANDLE_ROOM: Pixels = px(4.);
const TOOLBAR_HEIGHT: Pixels = px(36.);

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Page {
    /// The same for the same page, so it opens once.
    pub key: SharedString,
    pub title: SharedString,
    pub html: SharedString,
}

/// Opens it in the browser, from a file, where it has no network either.
pub fn open_in_browser(page: &Page, cx: &mut App) {
    let page = page.clone();
    let written = cx.background_executor().spawn(async move {
        let mut file = (tempfile::Builder::new().prefix("kune-page-"))
            .suffix(".html")
            .tempfile()?;
        file.write_all(offline::standalone(&page.title, &page.html).as_bytes())?;
        file.into_temp_path().keep().map_err(std::io::Error::from)
    });
    cx.spawn(async move |cx| match written.await {
        Ok(path) => cx.update(|cx| cx.open_with_system(&path)),
        Err(error) => tracing::warn!("couldn't write a page for the browser: {error}"),
    })
    .detach();
}

enum State {
    // Until it's shown, and again once it made room for others.
    Idle,
    #[cfg(windows)]
    Building,
    #[cfg(windows)]
    Live(native::Native),
    Failed(SharedString),
}

pub struct HtmlPage {
    page: Page,
    state: State,
    loaded: bool,
    shown_at: Instant,
    // In element state, so it's gone when the page is no longer drawn.
    place: Rc<RefCell<Weak<Cell<Bounds<Pixels>>>>>,
    focus_handle: FocusHandle,
}

#[derive(Default)]
struct Pages {
    made: RefCell<Vec<WeakEntity<HtmlPage>>>,
    // The key of the one on screen.
    open: RefCell<Option<SharedString>>,
}

impl Global for Pages {}

/// Without it pages stay blank: a test's window can't hold one.
pub fn init(cx: &mut App) {
    cx.set_global(Pages::default());
    picture::init(cx);
}

/// Whether it's the page on screen, as of the last frame. When that changes the window is drawn
/// again, so it can be read while rendering.
pub fn is_open(key: &SharedString, cx: &App) -> bool {
    (cx.try_global::<Pages>()).is_some_and(|pages| pages.open.borrow().as_ref() == Some(key))
}

impl Focusable for HtmlPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl HtmlPage {
    pub fn new(page: Page, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        cx.on_focus(&focus_handle, window, |this, _, _| this.take_keys())
            .detach();
        cx.on_blur(&focus_handle, window, |this, window, _| {
            // Another window's focus is not ours to take back.
            if window.is_window_active() {
                this.give_keys_back();
            }
        })
        .detach();
        if let Some(pages) = cx.try_global::<Pages>() {
            pages.made.borrow_mut().push(cx.weak_entity());
        }
        Self {
            page,
            state: State::Idle,
            loaded: false,
            shown_at: Instant::now(),
            place: Rc::default(),
            focus_handle,
        }
    }

    pub fn page(&self) -> &Page {
        &self.page
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.state = State::Idle;
        self.loaded = false;
        cx.notify();
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex_none()
            .h(TOOLBAR_HEIGHT)
            .flex()
            .items_center()
            .gap(px(2.))
            .pl(px(12.))
            .pr(px(6.))
            .border_b_1()
            .border_color(cx.theme().colors.border)
            .child(
                div().flex_1().min_w_0().child(
                    Text::new(self.page.title.clone())
                        .size(TextSize::Small)
                        .color(Color::Muted)
                        .truncate(true),
                ),
            )
            .child(
                Button::new("page-reload")
                    .icon(IconName::Refresh)
                    .variant(ButtonVariant::Ghost)
                    .with_tooltip(Tooltip::new("Reload").side(Side::Top))
                    .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
            )
            .child(
                Button::new("page-browser")
                    .icon(IconName::OpenNewTab)
                    .variant(ButtonVariant::Ghost)
                    .with_tooltip(Tooltip::new("Open in browser").side(Side::Top))
                    .on_click(cx.listener(|this, _, _, cx| open_in_browser(&this.page, cx))),
            )
    }

    // Where the page goes, which `sync` reads once the frame is drawn.
    fn place(&self) -> impl IntoElement + use<> {
        let place = self.place.clone();
        canvas(
            move |bounds, window, _| {
                window.with_global_id(ElementId::from("html-page-place"), |id, window| {
                    window.with_element_state(id, |cell: Option<Rc<Cell<Bounds<Pixels>>>>, _| {
                        let cell = cell.unwrap_or_default();
                        cell.set(bounds);
                        *place.borrow_mut() = Rc::downgrade(&cell);
                        ((), cell)
                    })
                })
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
        .left(HANDLE_ROOM)
    }
}

impl Render for HtmlPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if matches!(self.state, State::Idle) && cx.has_global::<Pages>() {
            self.build(window, cx);
        }
        let failed = match &self.state {
            State::Failed(why) => Some(why.clone()),
            _ => None,
        };
        let waiting = failed.is_none() && !self.loaded;
        div()
            .id("html-page")
            .track_focus(&self.focus_handle)
            .size_full()
            .flex()
            .flex_col()
            .child(self.toolbar(cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(12.))
                    .p(px(16.))
                    .child(self.place())
                    .when(waiting, |this| this.child(Spinner::new()))
                    .when_some(failed, |this, why| {
                        this.child(Text::new(why).size(TextSize::Small).color(Color::Muted))
                            .child(
                                Button::new("page-failed-browser")
                                    .label("Open in browser")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        open_in_browser(&this.page, cx)
                                    })),
                            )
                    }),
            )
    }
}

#[cfg(not(windows))]
impl HtmlPage {
    fn build(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.state = State::Failed("Pages can't be shown here yet".into());
    }

    fn take_keys(&self) {}

    fn give_keys_back(&self) {}
}

#[cfg(not(windows))]
pub fn sync(_: bool, _: &mut Window, _: &mut App) {}

#[cfg(windows)]
impl HtmlPage {
    fn build(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use futures::{FutureExt as _, StreamExt as _};

        self.state = State::Building;
        let dark = cx.theme().colors.bg.l < 0.5;
        let (events, mut received) = futures::channel::mpsc::unbounded();
        let html = self.page.html.clone();
        // Detached, as dropping it halfway would leave wry's child window behind.
        cx.spawn_in(window, async move |this, cx| {
            let Ok(parent) = cx.update(|window, _| native::Parent::of(window)) else {
                return;
            };
            let built = native::build(parent, html, dark, events).await;
            let place = this.update_in(cx, |this, window, _| {
                (this.drawn_at()).map(|bounds| Place::new(bounds, &[], window.scale_factor()))
            });
            // Not in an update: showing it pumps messages, some of which are GPUI's.
            if let (Ok(native), Ok(Some(place))) = (&built, place) {
                native.prepare(place);
            }
            let kept = this.update_in(cx, |this, _, cx| {
                match built {
                    Ok(native) => this.state = State::Live(native),
                    Err(error) => {
                        tracing::warn!("couldn't show a page: {error}");
                        this.state = State::Failed("The page couldn't be shown".into());
                    }
                }
                cx.notify();
            });
            if kept.is_err() {
                return;
            }
            let mut late = std::pin::pin!(cx.background_executor().timer(LOAD_TIMEOUT).fuse());
            // Ends with the page: the handlers holding the sender go with it.
            loop {
                let event = futures::select! {
                    event = received.next() => event,
                    _ = late => Some(native::Event::Loaded),
                };
                let Some(event) = event else {
                    return;
                };
                if matches!(event, native::Event::Loaded) {
                    let painted = this.read_with(cx, |this, _| match &this.state {
                        State::Live(native) if !this.loaded => Some(native.painted()),
                        _ => None,
                    });
                    if let Ok(Some(painted)) = painted {
                        let mut painted = std::pin::pin!(painted.fuse());
                        futures::select! {
                            _ = painted => {}
                            _ = late => {}
                        }
                    }
                }
                let handled = this.update_in(cx, |this, window, cx| match event {
                    native::Event::Loaded => {
                        this.loaded = true;
                        if let (State::Live(native), None) = (&this.state, this.drawn_at()) {
                            native.put_away();
                        }
                        cx.notify();
                    }
                    native::Event::Focused => {
                        window.focus(&this.focus_handle, cx);
                        this.pass_click(window, cx);
                    }
                    native::Event::Link(url) => cx.open_url(&url),
                });
                if handled.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    fn take_keys(&self) {
        if let State::Live(native) = &self.state {
            native.focus();
        }
    }

    fn give_keys_back(&self) {
        if let State::Live(native) = &self.state {
            native.unfocus();
        }
    }

    // GPUI doesn't see clicks in the page, and an open menu closes on one outside it.
    fn pass_click(&self, window: &mut Window, cx: &mut Context<Self>) {
        let covers = ui::covers(window);
        let Some(position) = (self.drawn_at()).and_then(|bounds| free_point(bounds, &covers))
        else {
            return;
        };
        window.defer(cx, move |window, cx| {
            let down = MouseDownEvent {
                button: MouseButton::Left,
                position,
                modifiers: Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            };
            let up = MouseUpEvent {
                button: MouseButton::Left,
                position,
                modifiers: Modifiers::default(),
                click_count: 1,
            };
            window.dispatch_event(PlatformInput::MouseDown(down), cx);
            window.dispatch_event(PlatformInput::MouseUp(up), cx);
        });
    }

    fn drawn_at(&self) -> Option<Bounds<Pixels>> {
        Some(self.place.borrow().upgrade()?.get())
    }
}

#[cfg(windows)]
fn free_point(bounds: Bounds<Pixels>, covers: &[ui::Cover]) -> Option<Point<Pixels>> {
    let inside = bounds.inset(px(8.));
    [
        inside.center(),
        inside.bottom_right(),
        inside.bottom_left(),
        inside.top_right(),
        inside.origin,
    ]
    .into_iter()
    .find(|point| !covers.iter().any(|cover| cover.bounds.contains(point)))
}

// Suspends the ones shown longest ago, and past that many has them start over when next shown.
#[cfg(windows)]
fn make_room(newest: &SharedString, cx: &mut App) {
    let newest = newest.clone();
    cx.defer(move |cx| {
        let mut live: Vec<_> = pages(cx)
            .into_iter()
            .filter(|page| {
                let page = page.read(cx);
                matches!(page.state, State::Live(_)) && page.page.key != newest
            })
            .collect();
        live.sort_by_key(|page| std::cmp::Reverse(page.read(cx).shown_at));
        for (ix, page) in live.into_iter().enumerate().skip(MAX_AWAKE - 1) {
            page.update(cx, |page, _| match &page.state {
                State::Live(native) if ix < MAX_LIVE - 1 => native.suspend(),
                _ => {
                    page.state = State::Idle;
                    page.loaded = false;
                }
            });
        }
    });
}

#[cfg(windows)]
fn pages(cx: &App) -> Vec<gpui::Entity<HtmlPage>> {
    let Some(pages) = cx.try_global::<Pages>() else {
        return Vec::new();
    };
    let mut pages = pages.made.borrow_mut();
    pages.retain(|page| page.upgrade().is_some());
    pages.iter().filter_map(WeakEntity::upgrade).collect()
}

// The chat marks the card of the page that's open, and is drawn before the page is.
#[cfg(windows)]
fn note_open(pages: &[gpui::Entity<HtmlPage>], window: &mut Window, cx: &App) {
    let open = (pages.iter().map(|page| page.read(cx)))
        .find(|page| page.drawn_at().is_some())
        .map(|page| page.page.key.clone());
    let Some(global) = cx.try_global::<Pages>() else {
        return;
    };
    if global.open.replace(open.clone()) != open {
        window.refresh();
    }
}

/// Puts the pages' own windows where they were just drawn, and hides the rest. GPUI can't draw
/// over them, so what floats over a page is cut out of it. Call it after each frame.
#[cfg(windows)]
pub fn sync(hidden: bool, window: &mut Window, cx: &mut App) {
    let pages = pages(cx);
    note_open(&pages, window, cx);
    if pages.is_empty() {
        return;
    }
    let covers = ui::covers(window);
    let hidden = hidden || covers.iter().any(|cover| cover.whole);
    let scale = window.scale_factor();
    for page in pages {
        page.update(cx, |page, cx| {
            let place = (page.drawn_at()).filter(|_| !hidden && page.loaded);
            if place.is_some() {
                page.shown_at = Instant::now();
            }
            let State::Live(native) = &mut page.state else {
                return;
            };
            let came_back = native.place(place.map(|bounds| Place::new(bounds, &covers, scale)));
            // A hidden page can't take the focus when GPUI gives it.
            if came_back {
                make_room(&page.page.key, cx);
            }
            if came_back && page.focus_handle.is_focused(window) && window.is_window_active() {
                page.take_keys();
            }
        });
    }
}
