mod resize_handles;
mod title_bar;
mod window_controls;
mod window_options;

pub use resize_handles::resize_handles;
pub use title_bar::{TITLE_BAR_HEIGHT, TitleBar};
pub use window_options::window_options;

pub(crate) const MAC: bool = cfg!(target_os = "macos");
pub(crate) const WINDOWS: bool = cfg!(target_os = "windows");
