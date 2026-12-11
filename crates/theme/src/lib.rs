use gpui::{App, Global, Hsla};
use serde::Deserialize;

const DARK: &str = include_str!("../../../assets/themes/dark.json");

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThemeColors {
    pub bg: Hsla,
    pub surface: Hsla,
    pub raised: Hsla,
    pub hover: Hsla,
    pub border: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub accent: Hsla,
    pub accent_fg: Hsla,
    pub success: Hsla,
    pub danger: Hsla,
    pub warning: Hsla,
    pub info: Hsla,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Theme {
    pub name: String,
    pub colors: ThemeColors,
}

impl Global for Theme {}

impl Theme {
    pub fn dark() -> Self {
        serde_json::from_str(DARK).expect("invalid built-in theme: dark.json")
    }
}

pub trait ActiveTheme {
    fn theme(&self) -> &Theme;
}

impl ActiveTheme for App {
    fn theme(&self) -> &Theme {
        self.global::<Theme>()
    }
}

pub fn init(cx: &mut App) {
    cx.set_global(Theme::dark());
    #[cfg(debug_assertions)]
    watch(cx);
}

#[cfg(debug_assertions)]
fn watch(cx: &mut App) {
    use std::{fs, time::Duration};

    const PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/themes/dark.json");
    let modified = || fs::metadata(PATH).and_then(|m| m.modified()).ok();

    cx.spawn(async move |cx| {
        let mut last = modified();
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(250))
                .await;
            let now = modified();
            if now == last {
                continue;
            }
            last = now;
            let parsed = fs::read_to_string(PATH)
                .map_err(|e| e.to_string())
                .and_then(|json| serde_json::from_str::<Theme>(&json).map_err(|e| e.to_string()));
            match parsed {
                Ok(theme) => cx.update(|cx| {
                    cx.set_global(theme);
                    cx.refresh_windows();
                }),
                Err(e) => tracing::warn!("theme reload failed: {e}"),
            }
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_theme_parses() {
        Theme::dark();
    }
}
