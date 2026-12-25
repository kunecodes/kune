mod resize_handles;
mod taskbar_badge;
mod title_bar;
mod window_controls;
mod window_options;
mod window_state;

pub use resize_handles::resize_handles;
pub use taskbar_badge::TaskbarBadge;
pub use title_bar::{TITLE_BAR_HEIGHT, TitleBar};
pub use window_options::window_options;
pub use window_state::{persist_window_state, restore_window_bounds, window_state};

pub(crate) const MAC: bool = cfg!(target_os = "macos");
pub(crate) const WINDOWS: bool = cfg!(target_os = "windows");
