use std::collections::BTreeMap;

use gpui::{Hsla, Rgba};
use serde::{Deserialize, Serialize};

use crate::{
    ColorKey, Part, Theme,
    colors::{channels, contrast, hex, parse_hex},
};

type Colors = BTreeMap<String, String>;

#[derive(Debug, thiserror::Error)]
pub enum ThemeError {
    #[error("It isn't valid JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("“{value}” in {part}.{name} isn't a color like #1a2b3c")]
    Color {
        part: &'static str,
        name: String,
        value: String,
    },
    #[error("There's no theme “{0}” to start from")]
    Base(String),
    #[error("It has no colors")]
    Empty,
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

// A theme as its file has it: only what differs from its base.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeFile {
    pub name: String,
    // A built-in theme's ID. Without one, the Kune theme that suits the background.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub colors: Colors,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub syntax: Colors,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub terminal: Colors,
    // Kept as they are, e.g. its author.
    #[serde(flatten)]
    pub other: BTreeMap<String, serde_json::Value>,
}

const PARTS: [Part; 3] = [Part::Ui, Part::Syntax, Part::Terminal];

fn part_name(part: Part) -> &'static str {
    match part {
        Part::Ui => "colors",
        Part::Syntax => "syntax",
        Part::Terminal => "terminal",
    }
}

impl ThemeFile {
    pub fn parse(json: &str) -> Result<Self, ThemeError> {
        Ok(serde_json::from_str(json)?)
    }

    pub(crate) fn based_on(id: &str, name: String) -> Self {
        Self {
            name,
            base: Some(id.to_owned()),
            ..Self::default()
        }
    }

    // Every color written out.
    pub(crate) fn whole(theme: &Theme) -> Self {
        let mut file = Self {
            name: theme.name.clone(),
            ..Self::default()
        };
        for part in PARTS {
            for key in Theme::keys(part) {
                file.set(key, Some(theme.color(key)));
            }
        }
        file
    }

    fn part(&self, part: Part) -> &Colors {
        match part {
            Part::Ui => &self.colors,
            Part::Syntax => &self.syntax,
            Part::Terminal => &self.terminal,
        }
    }

    pub fn sets(&self, key: ColorKey) -> bool {
        self.part(key.part).contains_key(key.name)
    }

    pub fn set(&mut self, key: ColorKey, color: Option<Hsla>) {
        let colors = match key.part {
            Part::Ui => &mut self.colors,
            Part::Syntax => &mut self.syntax,
            Part::Terminal => &mut self.terminal,
        };
        match color {
            Some(color) => colors.insert(key.name.to_owned(), hex(color)),
            None => colors.remove(key.name),
        };
    }

    pub fn base_id(&self) -> &str {
        if let Some(base) = &self.base {
            return base;
        }
        let bg = self.colors.get("bg").and_then(|bg| parse_hex(bg));
        match bg.is_some_and(|bg| bg.l > 0.5) {
            true => "light",
            false => "dark",
        }
    }

    pub fn resolve(&self) -> Result<Theme, ThemeError> {
        let base = self.base_id();
        let base = Theme::builtin(base).ok_or_else(|| ThemeError::Base(base.to_owned()))?;
        let mut theme = base.clone();
        theme.name = self.name.clone();
        for part in PARTS {
            for (name, value) in self.part(part) {
                let color = parse_hex(value).ok_or_else(|| ThemeError::Color {
                    part: part_name(part),
                    name: name.clone(),
                    value: value.clone(),
                })?;
                match theme.color_mut(part, name) {
                    Some(slot) => *slot = color,
                    // A newer version's, or a typo.
                    None => tracing::warn!("no color {}.{name} in themes", part_name(part)),
                }
            }
        }
        self.fill_in(&base, &mut theme);
        Ok(theme)
    }

    // What the file leaves out keeps its place between the background and the text, as in the
    // base, so a few colors make a whole theme.
    fn fill_in(&self, base: &Theme, theme: &mut Theme) {
        let sets = |name| self.sets(ColorKey::ui(name));
        let (bg, text) = (theme.colors.bg, theme.colors.text);
        let ground = sets("bg") || sets("text");
        if ground {
            for name in ["surface", "raised", "hover", "border", "muted"] {
                let key = ColorKey::ui(name);
                if self.sets(key) {
                    continue;
                }
                let share = share(base.color(key), base.colors.bg, base.colors.text);
                if let Some(slot) = theme.color_mut(Part::Ui, name) {
                    *slot = mix(bg, text, share);
                }
            }
        }
        if (ground || sets("accent")) && !sets("accentFg") {
            let accent = theme.colors.accent;
            theme.colors.accent_fg = match contrast(bg, accent) >= contrast(text, accent) {
                true => bg,
                false => text,
            };
        }
    }
}

// How far `color` is on the way from one color to the other.
fn share(color: Hsla, from: Hsla, to: Hsla) -> f32 {
    let (color, from, to) = (channels(color), channels(from), channels(to));
    let along = |a: [f32; 3], b: [f32; 3]| -> f32 {
        (0..3).map(|i| (a[i] - from[i]) * (b[i] - from[i])).sum()
    };
    let whole = along(to, to);
    match whole > 0. {
        true => (along(color, to) / whole).clamp(0., 1.),
        false => 0.,
    }
}

fn mix(from: Hsla, to: Hsla, share: f32) -> Hsla {
    let (from, to) = (channels(from), channels(to));
    let [r, g, b] = [0, 1, 2].map(|i| from[i] + (to[i] - from[i]) * share);
    Rgba { r, g, b, a: 1. }.into()
}
