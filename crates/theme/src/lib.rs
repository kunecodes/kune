mod colors;
mod file;
mod registry;

use std::sync::LazyLock;

use gpui::{App, Global, Hsla};
use serde::Deserialize;

pub use colors::{
    ColorKey, Part, SyntaxColors, TerminalColors, ThemeColors, contrast, hex, parse_hex,
};
pub use file::{ThemeError, ThemeFile};
pub use registry::{
    CustomTheme, Deleted, Themes, active_id, create, custom, delete, duplicate, edit, export, find,
    follow_system, guide, import, init, preview, restore, select, set_match_system,
};

macro_rules! builtin {
    ($($id:literal),* $(,)?) => {
        &[$(($id, include_str!(concat!("../../../assets/themes/", $id, ".json")))),*]
    };
}

// In the order they're listed.
const THEMES: &[(&str, &str)] = builtin![
    "dark",
    "black",
    "catppuccin-mocha",
    "tokyo-night",
    "gruvbox-dark",
    "rose-pine",
    "light",
    "sand",
    "catppuccin-latte",
    "rose-pine-dawn",
];
const DARK: &str = "dark";
const LIGHT: &str = "light";

static BUILTIN: LazyLock<Vec<(&'static str, Theme)>> = LazyLock::new(|| {
    (THEMES.iter())
        .map(|(id, json)| {
            let theme = serde_json::from_str(json)
                .unwrap_or_else(|e| panic!("invalid built-in theme {id}: {e}"));
            (*id, theme)
        })
        .collect()
});

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Theme {
    pub name: String,
    pub colors: ThemeColors,
    pub syntax: SyntaxColors,
    pub terminal: TerminalColors,
}

impl Global for Theme {}

impl Theme {
    pub fn dark() -> Self {
        Self::builtin(DARK).expect("missing built-in theme: dark")
    }

    pub fn is_light(&self) -> bool {
        self.colors.bg.l > 0.5
    }

    /// The built-in theme `assets/themes/<id>.json`, if there is one.
    pub fn builtin(id: &str) -> Option<Self> {
        let (_, theme) = BUILTIN.iter().find(|(stem, _)| *stem == id)?;
        Some(theme.clone())
    }

    pub fn keys(part: Part) -> impl Iterator<Item = ColorKey> {
        let names = match part {
            Part::Ui => ThemeColors::NAMES,
            Part::Syntax => SyntaxColors::NAMES,
            Part::Terminal => TerminalColors::NAMES,
        };
        names.iter().map(move |name| ColorKey { part, name })
    }

    pub fn color(&self, key: ColorKey) -> Hsla {
        match key.part {
            Part::Ui => self.colors.get(key.name),
            Part::Syntax => self.syntax.get(key.name),
            Part::Terminal => self.terminal.get(key.name),
        }
        .unwrap_or_default()
    }

    fn color_mut(&mut self, part: Part, name: &str) -> Option<&mut Hsla> {
        match part {
            Part::Ui => self.colors.get_mut(name),
            Part::Syntax => self.syntax.get_mut(name),
            Part::Terminal => self.terminal.get_mut(name),
        }
    }

    // Whether what's written in this color is hard to read on what's under it.
    pub fn is_faint(&self, key: ColorKey) -> bool {
        let colors = &self.colors;
        let (under, least) = match (key.part, key.name) {
            (Part::Ui, "text") => (colors.bg, 4.5),
            (Part::Ui, "accentFg") => (colors.accent, 4.5),
            (Part::Ui, "muted" | "success" | "danger" | "warning" | "info") | (Part::Syntax, _) => {
                (colors.bg, 3.)
            }
            _ => return false,
        };
        contrast(self.color(key), under) < least
    }
}

pub fn builtins() -> impl Iterator<Item = (&'static str, &'static Theme)> {
    BUILTIN.iter().map(|(id, theme)| (*id, theme))
}

pub trait ActiveTheme {
    fn theme(&self) -> &Theme;
}

impl ActiveTheme for App {
    fn theme(&self) -> &Theme {
        self.global::<Theme>()
    }
}

#[cfg(test)]
mod tests;
