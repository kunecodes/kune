use std::rc::Rc;

use gpui::{App, Bounds, Context, DisplayId, PlatformDisplay, Size, Window, WindowBounds, px};
use settings::{DisplayState, Settings, WindowMode, WindowState};

/// Where to open the main window: the saved bounds when the display they were saved on is still
/// connected and arranged the same way, otherwise `default_size` (or the saved size) centered.
pub fn restore_window_bounds(
    default_size: Size<gpui::Pixels>,
    cx: &App,
) -> (WindowBounds, Option<DisplayId>) {
    let Some(saved) = cx.device_settings().window.clone() else {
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
        return (
            with_mode(saved.mode, saved.bounds.into()),
            Some(display.id()),
        );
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
        with_mode(saved.mode, Bounds::centered(display_id, size, cx)),
        display_id,
    )
}

/// Saves the window's bounds, mode and display to the device settings whenever they change.
pub fn persist_window_state<V: 'static>(window: &mut Window, cx: &mut Context<V>) {
    cx.observe_window_bounds(window, |_, window, cx| {
        if let Some(state) = snapshot(window, cx) {
            cx.update_device_settings(|settings| settings.window = Some(state));
        }
    })
    .detach();
}

fn snapshot(window: &Window, cx: &App) -> Option<WindowState> {
    let (mode, bounds) = match window.window_bounds() {
        WindowBounds::Windowed(bounds) => (WindowMode::Windowed, bounds),
        WindowBounds::Maximized(bounds) => (WindowMode::Maximized, bounds),
        WindowBounds::Fullscreen(bounds) => (WindowMode::Fullscreen, bounds),
    };
    if bounds.size.width <= px(0.) || bounds.size.height <= px(0.) {
        return None;
    }
    let display = window
        .display(cx)
        .and_then(|display| display_state(&display));
    Some(WindowState {
        mode,
        bounds: bounds.into(),
        display,
    })
}

fn display_state(display: &Rc<dyn PlatformDisplay>) -> Option<DisplayState> {
    let uuid = display.uuid().ok()?.to_string();
    Some(DisplayState {
        uuid,
        bounds: display.bounds().into(),
    })
}

fn with_mode(mode: WindowMode, bounds: Bounds<gpui::Pixels>) -> WindowBounds {
    match mode {
        WindowMode::Windowed => WindowBounds::Windowed(bounds),
        WindowMode::Maximized => WindowBounds::Maximized(bounds),
        WindowMode::Fullscreen => WindowBounds::Fullscreen(bounds),
    }
}
