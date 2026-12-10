mod theme;

pub use theme::{ActiveTheme, Theme, ThemeColors};

pub fn init(cx: &mut gpui::App) {
    theme::init(cx);
}
