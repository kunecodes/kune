use std::{fs, io, rc::Rc, time::Duration};

use gpui::{
    App, Bounds, Context, DisplayId, Global, PlatformDisplay, Size, Task, Window, WindowBounds,
    point, px, size,
};
use serde::{Deserialize, Serialize};

const SAVE_DELAY: Duration = Duration::from_millis(500);

/// Registers the quit hook that flushes a pending save. Call once at startup.
pub fn init(cx: &mut App) {
    cx.set_global(Store::default());
    cx.on_app_quit(|cx| {
        if let Some(state) = cx.global_mut::<Store>().flush() {
            save(&state);
        }
        async {}
    })
    .detach();
}

/// Where to open the main window: the saved bounds when the display they were saved on is still
/// connected and arranged the same way, otherwise `default_size` (or the saved size) centered.
pub fn restore_window_bounds(
    default_size: Size<gpui::Pixels>,
    cx: &App,
) -> (WindowBounds, Option<DisplayId>) {
    let Some(saved) = load() else {
        return (WindowBounds::centered(None, default_size, cx), None);
    };

    let displays = cx.displays();
    let saved_display = saved.display.as_ref().and_then(|saved| {
        displays
            .iter()
            .find(|display| {
                display
                    .uuid()
                    .is_ok_and(|uuid| uuid.to_string() == saved.uuid)
            })
            .map(|display| (display, saved))
    });

    // Bounds are in the platform's own coordinates, so they're only valid if the display hasn't
    // moved or changed resolution since they were saved.
    if let Some((display, saved_display)) = saved_display
        && display.bounds() == saved_display.bounds.into()
    {
        return (saved.mode.with(saved.bounds.into()), Some(display.id()));
    }

    let display = saved_display
        .map(|(display, _)| display.clone())
        .or_else(|| cx.primary_display());
    let display_id = display.as_ref().map(|display| display.id());
    let size = match &display {
        Some(display) => Bounds::from(saved.bounds)
            .size
            .min(&display.visible_bounds().size),
        None => Bounds::from(saved.bounds).size,
    };
    (
        saved.mode.with(Bounds::centered(display_id, size, cx)),
        display_id,
    )
}

/// Saves the window's bounds, mode and display whenever they change, debounced.
pub fn persist_window_state<V: 'static>(window: &mut Window, cx: &mut Context<V>) {
    cx.observe_window_bounds(window, |_, window, cx| {
        let Some(state) = snapshot(window, cx) else {
            return;
        };
        let timer = cx.background_executor().timer(SAVE_DELAY);
        // On the main thread so it can't race the quit flush.
        let task = cx.spawn({
            let state = state.clone();
            async move |_, _| {
                timer.await;
                save(&state);
            }
        });
        let store = cx.global_mut::<Store>();
        store.pending = Some(state);
        store.task = Some(task);
    })
    .detach();
}

#[derive(Default)]
struct Store {
    pending: Option<SavedWindow>,
    task: Option<Task<()>>,
}

impl Global for Store {}

impl Store {
    fn flush(&mut self) -> Option<SavedWindow> {
        self.task = None;
        self.pending.take()
    }
}

fn snapshot(window: &Window, cx: &App) -> Option<SavedWindow> {
    let (mode, bounds) = match window.window_bounds() {
        WindowBounds::Windowed(bounds) => (Mode::Windowed, bounds),
        WindowBounds::Maximized(bounds) => (Mode::Maximized, bounds),
        WindowBounds::Fullscreen(bounds) => (Mode::Fullscreen, bounds),
    };
    if bounds.size.width <= px(0.) || bounds.size.height <= px(0.) {
        return None;
    }
    let display = window
        .display(cx)
        .and_then(|display| saved_display(&display));
    Some(SavedWindow {
        mode,
        bounds: bounds.into(),
        display,
    })
}

fn saved_display(display: &Rc<dyn PlatformDisplay>) -> Option<SavedDisplay> {
    let uuid = display.uuid().ok()?.to_string();
    Some(SavedDisplay {
        uuid,
        bounds: display.bounds().into(),
    })
}

fn load() -> Option<SavedWindow> {
    let path = paths::window_state_file();
    let json = match fs::read(path) {
        Ok(json) => json,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return None,
        Err(err) => {
            tracing::warn!("failed to read {}: {err}", path.display());
            return None;
        }
    };
    serde_json::from_slice(&json)
        .inspect_err(|err| tracing::warn!("failed to parse {}: {err}", path.display()))
        .ok()
}

fn save(state: &SavedWindow) {
    let path = paths::window_state_file();
    let tmp = path.with_extension("json.tmp");
    let result = serde_json::to_vec_pretty(state)
        .map_err(io::Error::other)
        .and_then(|json| fs::write(&tmp, json))
        .and_then(|()| fs::rename(&tmp, path));
    if let Err(err) = result {
        tracing::warn!("failed to save {}: {err}", path.display());
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct SavedWindow {
    mode: Mode,
    bounds: Rect,
    display: Option<SavedDisplay>,
}

#[derive(Clone, Serialize, Deserialize)]
struct SavedDisplay {
    uuid: String,
    bounds: Rect,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Mode {
    Windowed,
    Maximized,
    Fullscreen,
}

impl Mode {
    fn with(self, bounds: Bounds<gpui::Pixels>) -> WindowBounds {
        match self {
            Mode::Windowed => WindowBounds::Windowed(bounds),
            Mode::Maximized => WindowBounds::Maximized(bounds),
            Mode::Fullscreen => WindowBounds::Fullscreen(bounds),
        }
    }
}

#[derive(Clone, Copy, Serialize, Deserialize)]
struct Rect {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

impl From<Bounds<gpui::Pixels>> for Rect {
    fn from(bounds: Bounds<gpui::Pixels>) -> Self {
        Self {
            x: bounds.origin.x.as_f32(),
            y: bounds.origin.y.as_f32(),
            width: bounds.size.width.as_f32(),
            height: bounds.size.height.as_f32(),
        }
    }
}

impl From<Rect> for Bounds<gpui::Pixels> {
    fn from(rect: Rect) -> Self {
        Bounds::new(
            point(px(rect.x), px(rect.y)),
            size(px(rect.width), px(rect.height)),
        )
    }
}
