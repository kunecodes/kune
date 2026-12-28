use gpui::{App, Hsla};
use theme::ActiveTheme;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Color {
    #[default]
    Default,
    // A shade under the text, for what a row is about.
    Soft,
    Muted,
    // Under muted: notes at a row's end.
    Faint,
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
            Color::Soft => colors.text.opacity(0.82),
            Color::Muted => colors.muted,
            Color::Faint => colors.muted.opacity(0.7),
            Color::Accent => colors.accent,
            Color::Success => colors.success,
            Color::Warning => colors.warning,
            Color::Danger => colors.danger,
            Color::Info => colors.info,
        }
    }
}
