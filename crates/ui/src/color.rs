use gpui::{App, Hsla};
use theme::ActiveTheme;

/// A theme color by role, resolved against the active theme at render time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Color {
    #[default]
    Default,
    Muted,
    Accent,
    Success,
    Warning,
    Danger,
    Info,
}

impl Color {
    pub fn hsla(self, cx: &App) -> Hsla {
        let colors = &cx.theme().colors;
        match self {
            Color::Default => colors.text,
            Color::Muted => colors.muted,
            Color::Accent => colors.accent,
            Color::Success => colors.success,
            Color::Warning => colors.warning,
            Color::Danger => colors.danger,
            Color::Info => colors.info,
        }
    }
}
