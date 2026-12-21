use alacritty_terminal::{
    term::color::Colors,
    vte::ansi::{Color, NamedColor, Rgb},
};
use gpui::{Hsla, Rgba, rgb};
use theme::Theme;

const DIM: f32 = 0.65;
// WCAG's least for text.
const READABLE: f64 = 4.5;

pub(crate) struct Palette {
    ansi: [Hsla; 16],
    pub text: Hsla,
    pub background: Hsla,
    pub selection: Hsla,
}

impl Palette {
    pub fn new(theme: &Theme) -> Self {
        Self {
            ansi: theme.terminal.ansi(),
            text: theme.colors.text,
            background: theme.colors.bg,
            selection: theme.colors.info.opacity(0.3),
        }
    }

    // `set` has the colors the program changed.
    pub fn resolve(&self, color: Color, set: &Colors) -> Hsla {
        match color {
            Color::Spec(color) => from_rgb(color),
            Color::Indexed(index) => self.indexed(index.into(), set),
            Color::Named(name) => self.indexed(name as usize, set),
        }
    }

    pub fn indexed(&self, index: usize, set: &Colors) -> Hsla {
        if let Some(color) = set[index] {
            return from_rgb(color);
        }
        const CURSOR: usize = NamedColor::Cursor as usize;
        const BACKGROUND: usize = NamedColor::Background as usize;
        const DIM_BLACK: usize = NamedColor::DimBlack as usize;
        const DIM_WHITE: usize = NamedColor::DimWhite as usize;
        const DIM_FOREGROUND: usize = NamedColor::DimForeground as usize;
        match index {
            0..16 => self.ansi[index],
            16..232 => {
                let level = |step: usize| match (index - 16) / step % 6 {
                    0 => 0,
                    level => 55 + 40 * level as u8,
                };
                from_rgb(Rgb {
                    r: level(36),
                    g: level(6),
                    b: level(1),
                })
            }
            232..=255 => {
                let level = 8 + 10 * (index - 232) as u8;
                from_rgb(Rgb {
                    r: level,
                    g: level,
                    b: level,
                })
            }
            BACKGROUND => self.background,
            DIM_BLACK..=DIM_WHITE => dim(self.ansi[index - DIM_BLACK]),
            DIM_FOREGROUND => dim(self.text),
            CURSOR => self.text,
            _ => self.text,
        }
    }

    pub fn rgb(&self, index: usize, set: &Colors) -> Rgb {
        to_rgb(self.indexed(index, set))
    }
}

// Programs put the default text color on the 16 colors, which are light enough here to read as
// text themselves: PowerShell lists folders in white on blue.
pub(crate) fn is_ansi(color: Color) -> bool {
    match color {
        Color::Named(name) => (name as usize) < 16,
        Color::Indexed(index) => index < 16,
        Color::Spec(_) => false,
    }
}

impl Palette {
    // `text`, or whichever of the theme's text and background shows better on `fill` if it
    // hardly does.
    pub fn readable(&self, text: Hsla, fill: Hsla) -> Hsla {
        let contrast = |color: Hsla| to_rgb(color).contrast(to_rgb(fill));
        if contrast(text) >= READABLE {
            text
        } else if contrast(self.text) > contrast(self.background) {
            self.text
        } else {
            self.background
        }
    }
}

pub(crate) fn dim(color: Hsla) -> Hsla {
    color.opacity(DIM)
}

fn to_rgb(color: Hsla) -> Rgb {
    let color = Rgba::from(color);
    let byte = |channel: f32| (channel * 255.).round() as u8;
    Rgb {
        r: byte(color.r),
        g: byte(color.g),
        b: byte(color.b),
    }
}

fn from_rgb(Rgb { r, g, b }: Rgb) -> Hsla {
    rgb(u32::from_be_bytes([0, r, g, b])).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_xterms_table_and_the_programs_changes() {
        let palette = Palette::new(&Theme::dark());
        let mut set = Colors::default();
        let color = |index, set: &Colors| {
            let Rgb { r, g, b } = palette.rgb(index, set);
            (r, g, b)
        };
        assert_eq!(color(16, &set), (0, 0, 0));
        assert_eq!(color(67, &set), (95, 135, 175));
        assert_eq!(color(231, &set), (255, 255, 255));
        assert_eq!(color(232, &set), (8, 8, 8));
        assert_eq!(color(255, &set), (238, 238, 238));
        set[1] = Some(Rgb { r: 1, g: 2, b: 3 });
        assert_eq!(color(1, &set), (1, 2, 3));
    }

    #[test]
    fn text_stays_readable_on_the_themes_colors() {
        for theme in ["dark", "light"] {
            let palette = Palette::new(&Theme::builtin(theme).unwrap());
            for (index, fill) in palette.ansi.into_iter().enumerate() {
                let text = palette.readable(palette.text, fill);
                let contrast = to_rgb(text).contrast(to_rgb(fill));
                assert!(contrast >= 4., "{theme} {index}: {contrast:.2}");
            }
        }
    }
}
