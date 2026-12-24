use gpui::{App, Global, Hsla};
use serde::Deserialize;
use settings::{Settings, SyncedSettings};

const THEMES: &[(&str, &str)] = &[
    ("dark", include_str!("../../../assets/themes/dark.json")),
    ("light", include_str!("../../../assets/themes/light.json")),
];
const DEFAULT: &str = "dark";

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
pub struct SyntaxColors {
    pub comment: Hsla,
    pub keyword: Hsla,
    pub string: Hsla,
    pub number: Hsla,
    pub constant: Hsla,
    pub function: Hsla,
    pub r#type: Hsla,
    pub tag: Hsla,
    pub attribute: Hsla,
    pub property: Hsla,
    pub inserted: Hsla,
    pub deleted: Hsla,
}

// The 16 colors programs in a terminal pick by number.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalColors {
    pub black: Hsla,
    pub red: Hsla,
    pub green: Hsla,
    pub yellow: Hsla,
    pub blue: Hsla,
    pub magenta: Hsla,
    pub cyan: Hsla,
    pub white: Hsla,
    pub bright_black: Hsla,
    pub bright_red: Hsla,
    pub bright_green: Hsla,
    pub bright_yellow: Hsla,
    pub bright_blue: Hsla,
    pub bright_magenta: Hsla,
    pub bright_cyan: Hsla,
    pub bright_white: Hsla,
}

impl TerminalColors {
    pub fn ansi(&self) -> [Hsla; 16] {
        [
            self.black,
            self.red,
            self.green,
            self.yellow,
            self.blue,
            self.magenta,
            self.cyan,
            self.white,
            self.bright_black,
            self.bright_red,
            self.bright_green,
            self.bright_yellow,
            self.bright_blue,
            self.bright_magenta,
            self.bright_cyan,
            self.bright_white,
        ]
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct Theme {
    pub name: String,
    pub colors: ThemeColors,
    pub syntax: SyntaxColors,
    pub terminal: TerminalColors,
}

impl Global for Theme {}

impl Theme {
    pub fn dark() -> Self {
        Self::builtin(DEFAULT).expect("missing built-in theme: dark")
    }

    pub fn is_light(&self) -> bool {
        self.colors.bg.l > 0.5
    }

    /// The built-in theme `assets/themes/<name>.json`, if there is one.
    pub fn builtin(name: &str) -> Option<Self> {
        let (_, json) = THEMES.iter().find(|(stem, _)| *stem == name)?;
        Some(
            serde_json::from_str(json)
                .unwrap_or_else(|e| panic!("invalid built-in theme {name}: {e}")),
        )
    }
}

pub fn builtin_names() -> impl Iterator<Item = &'static str> {
    THEMES.iter().map(|(stem, _)| *stem)
}

pub trait ActiveTheme {
    fn theme(&self) -> &Theme;
}

impl ActiveTheme for App {
    fn theme(&self) -> &Theme {
        self.global::<Theme>()
    }
}

/// Call after `settings::init`.
pub fn init(cx: &mut App) {
    let mut active = cx.settings().theme.clone();
    cx.set_global(resolve(&active));
    cx.observe_global::<SyncedSettings>(move |cx| {
        if cx.settings().theme == active {
            return;
        }
        active = cx.settings().theme.clone();
        cx.set_global(resolve(&active));
        cx.refresh_windows();
    })
    .detach();
    #[cfg(debug_assertions)]
    watch(cx);
}

fn resolve(name: &str) -> Theme {
    Theme::builtin(name).unwrap_or_else(|| {
        tracing::warn!("unknown theme {name:?}, using {DEFAULT:?}");
        Theme::dark()
    })
}

#[cfg(debug_assertions)]
fn watch(cx: &mut App) {
    use std::{fs, path::PathBuf, time::Duration};

    const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/themes");
    let path = |name: &str| PathBuf::from(DIR).join(format!("{name}.json"));
    let modified = |path: &PathBuf| fs::metadata(path).and_then(|m| m.modified()).ok();

    let name = cx.settings().theme.clone();
    let mut last = (modified(&path(&name)), name);
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(250))
                .await;
            let name = cx.update(|cx| cx.settings().theme.clone());
            let file = path(&name);
            let now = (modified(&file), name);
            if now == last {
                continue;
            }
            last = now;
            if last.0.is_none() {
                continue;
            }
            let parsed = fs::read_to_string(&file)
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
    fn builtin_themes_parse() {
        for (name, _) in THEMES {
            Theme::builtin(name);
        }
    }

    #[test]
    fn light_theme_is_light() {
        assert!(Theme::builtin("light").unwrap().is_light());
        assert!(!Theme::dark().is_light());
    }
}
