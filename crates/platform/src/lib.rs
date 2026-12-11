mod resize_handles;
mod title_bar;
mod window_controls;
mod window_options;
mod window_state;

pub use resize_handles::resize_handles;
pub use title_bar::{TITLE_BAR_HEIGHT, TitleBar};
pub use window_options::window_options;
pub use window_state::{persist_window_state, restore_window_bounds};

pub fn init(cx: &mut gpui::App) {
    window_state::init(cx);
}

pub(crate) const MAC: bool = cfg!(target_os = "macos");
pub(crate) const WINDOWS: bool = cfg!(target_os = "windows");
