use gpui::{TitlebarOptions, WindowDecorations, WindowOptions, point, px};

use crate::TITLE_BAR_HEIGHT;

// Matches the vertical inset ((40 - 14) / 2); three 14px buttons 9px apart end at x = 73.
const TRAFFIC_LIGHT_X: f32 = 13.;
const TRAFFIC_LIGHT_SIZE: f32 = 14.;
// Centered by the math above they still look 1px high next to the title bar's icons.
const TRAFFIC_LIGHT_NUDGE_Y: f32 = 1.;

/// Window options for a window whose title bar is drawn by [`crate::TitleBar`].
pub fn window_options() -> WindowOptions {
    WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some("Kune".into()),
            appears_transparent: true,
            traffic_light_position: Some(point(
                px(TRAFFIC_LIGHT_X),
                (TITLE_BAR_HEIGHT - px(TRAFFIC_LIGHT_SIZE)) / 2. + px(TRAFFIC_LIGHT_NUDGE_Y),
            )),
        }),
        // Otherwise AppKit drags the window from anywhere in the top ~28px, controls included.
        app_owns_titlebar_drag: true,
        // Only read on Linux; without it KDE stacks its own title bar above ours.
        window_decorations: Some(WindowDecorations::Client),
        ..Default::default()
    }
}
