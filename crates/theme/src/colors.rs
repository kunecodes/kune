use gpui::{Hsla, Rgba};
use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    Ui,
    Syntax,
    Terminal,
}

// One color of a theme, by its name in the theme's file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ColorKey {
    pub part: Part,
    pub name: &'static str,
}

impl ColorKey {
    pub const fn ui(name: &'static str) -> Self {
        Self {
            part: Part::Ui,
            name,
        }
    }
}

macro_rules! colors {
    ($struct:ident { $($field:ident: $name:literal),* $(,)? }) => {
        #[derive(Clone, Debug, PartialEq, Deserialize)]
        pub struct $struct {
            $(#[serde(rename = $name)] pub $field: Hsla,)*
        }

        impl $struct {
            pub const NAMES: &[&str] = &[$($name),*];

            pub fn get(&self, name: &str) -> Option<Hsla> {
                match name {
                    $($name => Some(self.$field),)*
                    _ => None,
                }
            }

            pub(crate) fn get_mut(&mut self, name: &str) -> Option<&mut Hsla> {
                match name {
                    $($name => Some(&mut self.$field),)*
                    _ => None,
                }
            }
        }
    };
}

colors!(ThemeColors {
    bg: "bg",
    surface: "surface",
    raised: "raised",
    hover: "hover",
    border: "border",
    text: "text",
    muted: "muted",
    accent: "accent",
    accent_fg: "accentFg",
    success: "success",
    danger: "danger",
    warning: "warning",
    info: "info",
});

colors!(SyntaxColors {
    comment: "comment",
    keyword: "keyword",
    string: "string",
    number: "number",
    constant: "constant",
    function: "function",
    r#type: "type",
    tag: "tag",
    attribute: "attribute",
    property: "property",
    inserted: "inserted",
    deleted: "deleted",
});

// The 16 colors programs in a terminal pick by number.
colors!(TerminalColors {
    black: "black",
    red: "red",
    green: "green",
    yellow: "yellow",
    blue: "blue",
    magenta: "magenta",
    cyan: "cyan",
    white: "white",
    bright_black: "brightBlack",
    bright_red: "brightRed",
    bright_green: "brightGreen",
    bright_yellow: "brightYellow",
    bright_blue: "brightBlue",
    bright_magenta: "brightMagenta",
    bright_cyan: "brightCyan",
    bright_white: "brightWhite",
});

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

pub fn hex(color: Hsla) -> String {
    let [r, g, b] = channels(color).map(|part| (part * 255.).round() as u8);
    format!("#{r:02x}{g:02x}{b:02x}")
}

// With or without the `#`. Always opaque: colors are laid over each other as if they were.
pub fn parse_hex(text: &str) -> Option<Hsla> {
    let digits = text.trim().trim_start_matches('#');
    let mut color = Rgba::try_from(format!("#{digits}").as_str()).ok()?;
    color.a = 1.;
    Some(color.into())
}

pub(crate) fn channels(color: Hsla) -> [f32; 3] {
    let Rgba { r, g, b, .. } = color.into();
    [r, g, b]
}

// WCAG's contrast ratio, from 1 to 21.
pub fn contrast(a: Hsla, b: Hsla) -> f32 {
    let luminance = |color| {
        let [r, g, b] = channels(color).map(|part| match part <= 0.03928 {
            true => part / 12.92,
            false => ((part + 0.055) / 1.055).powf(2.4),
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b
    };
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}
