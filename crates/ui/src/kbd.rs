use gpui::{
    App, Font, FontWeight, InteractiveElement, IntoElement, ParentElement, Pixels, RenderOnce,
    SharedString, Styled, TextRun, Window, div, prelude::FluentBuilder, px,
};
use theme::ActiveTheme;

use crate::{Icon, IconName, IconSize};

// Between outlined keycaps, and between chords of them.
const KEY_GAP: Pixels = px(2.);
const CHORD_GAP: Pixels = px(6.);
const ICON_GAP: Pixels = px(4.);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KbdSize {
    XSmall,
    #[default]
    Small,
}

impl KbdSize {
    /// Height, text size, horizontal padding and corner radius.
    fn metrics(self) -> (Pixels, Pixels, Pixels, Pixels) {
        match self {
            KbdSize::XSmall => (px(16.), px(10.), px(3.), px(3.)),
            KbdSize::Small => (px(20.), px(11.), px(5.), px(4.)),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KbdVariant {
    /// A bordered keycap.
    #[default]
    Outline,
    /// A roomier keycap with an even border, and the key's icon before its name if it has
    /// one (`Tab`).
    Flat,
    /// Just the key names, for dense places like menus.
    Ghost,
}

#[derive(Clone, IntoElement)]
pub struct Kbd {
    keys: SharedString,
    size: KbdSize,
    variant: KbdVariant,
    platform_symbols: bool,
    hover_group: Option<SharedString>,
}

impl Kbd {
    pub fn new(keys: impl Into<SharedString>) -> Self {
        Self {
            keys: keys.into(),
            size: KbdSize::default(),
            variant: KbdVariant::default(),
            platform_symbols: true,
            hover_group: None,
        }
    }

    pub fn size(mut self, size: KbdSize) -> Self {
        self.size = size;
        self
    }

    pub fn variant(mut self, variant: KbdVariant) -> Self {
        self.variant = variant;
        self
    }

    /// `⌘⇧⌥⌃` and the like on macOS. Off, every platform spells keys out (`Cmd`, `Shift`).
    /// Default `true`.
    pub fn platform_symbols(mut self, symbols: bool) -> Self {
        self.platform_symbols = symbols;
        self
    }

    // Keycaps brighten while the group is hovered, for ones that take clicks.
    pub(crate) fn hover_group(mut self, group: impl Into<SharedString>) -> Self {
        self.hover_group = Some(group.into());
        self
    }

    fn padding(&self) -> Pixels {
        let (_, _, padding, _) = self.size.metrics();
        match self.variant {
            KbdVariant::Flat => padding + px(1.),
            _ => padding,
        }
    }

    // None for a key drawn as its macOS symbol, which is the same picture.
    fn icon(&self, label: &str) -> Option<IconName> {
        (self.variant == KbdVariant::Flat && label == "Tab").then_some(IconName::Tab)
    }

    // Of keycaps as they're drawn below, for text that leaves room for them.
    pub(crate) fn width(&self, font: &Font, window: &Window) -> Pixels {
        let (height, text, _, _) = self.size.metrics();
        let padding = self.padding();
        let mac = cfg!(target_os = "macos");
        let font = Font {
            weight: FontWeight::MEDIUM,
            ..font.clone()
        };
        let key_width = |key: &str| {
            let label = label(key, mac, self.platform_symbols);
            let icon = match self.icon(&label) {
                Some(_) => IconSize::XSmall.px() + ICON_GAP,
                None => px(0.),
            };
            let run = TextRun {
                len: label.len(),
                font: font.clone(),
                color: gpui::black(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let line = (window.text_system()).shape_line(label, text, &[run], None);
            (icon + line.width.ceil() + (padding + px(1.)) * 2.).max(height)
        };
        let chords = parse(&self.keys);
        let keys = (chords.iter()).map(|chord| {
            let keys: Pixels = chord.iter().map(|key| key_width(key)).sum();
            keys + KEY_GAP * (chord.len() - 1) as f32
        });
        keys.sum::<Pixels>() + CHORD_GAP * chords.len().saturating_sub(1) as f32
    }
}

impl RenderOnce for Kbd {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = &cx.theme().colors;
        let (height, text, _, radius) = self.size.metrics();
        let padding = self.padding();
        let mac = cfg!(target_os = "macos");
        let ghost = self.variant == KbdVariant::Ghost;

        let symbols = self.platform_symbols;
        let chords = parse(&self.keys).into_iter().map(|chord| {
            let labels = chord.into_iter().map(|key| label(key, mac, symbols));
            if ghost {
                // macOS writes symbol shortcuts run together (⌘⇧N); words need a separator.
                let separator = if mac && symbols { "" } else { "+" };
                let text = labels.collect::<Vec<_>>().join(separator);
                return div().flex().items_center().h(height).child(text);
            }
            div()
                .flex()
                .items_center()
                .gap(KEY_GAP)
                .children(labels.map(|label| {
                    let icon = self.icon(&label);
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .gap(ICON_GAP)
                        .h(height)
                        .min_w(height)
                        .px(padding)
                        .rounded(radius)
                        .border_1()
                        .when(self.variant == KbdVariant::Outline, |key| key.border_b_2())
                        .border_color(colors.border)
                        .bg(colors.raised)
                        .when_some(self.hover_group.clone(), |key, group| {
                            key.group_hover(group, |key| key.text_color(colors.text))
                        })
                        .children(icon.map(|icon| {
                            Icon::new(icon)
                                .icon_size(IconSize::XSmall)
                                .text_color(colors.muted)
                                .when_some(self.hover_group.clone(), |icon, group| {
                                    icon.group_hover(group, |icon| icon.text_color(colors.text))
                                })
                        }))
                        .child(label)
                }))
        });

        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(if ghost { px(4.) } else { CHORD_GAP })
            .text_size(text)
            .font_weight(FontWeight::MEDIUM)
            .text_color(colors.muted)
            .whitespace_nowrap()
            .children(chords)
    }
}

pub fn keys_text(keys: &str) -> String {
    let mac = cfg!(target_os = "macos");
    parse(keys)
        .into_iter()
        .map(|chord| {
            chord
                .into_iter()
                .map(|key| label(key, mac, true).to_string())
                .collect::<Vec<_>>()
                .join("+")
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// A `-` key is written as an empty segment (`"ctrl--"`).
fn parse(keys: &str) -> Vec<Vec<&str>> {
    keys.split_whitespace()
        .map(|chord| {
            let mut keys = Vec::new();
            let mut rest = chord;
            while let Some(ix) = rest.find('-') {
                let (key, tail) = (&rest[..ix], &rest[ix + 1..]);
                if key.is_empty() {
                    keys.push("-");
                    rest = tail.strip_prefix('-').unwrap_or(tail);
                    continue;
                }
                keys.push(key);
                rest = tail;
            }
            if !rest.is_empty() {
                keys.push(rest);
            }
            keys
        })
        .filter(|chord| !chord.is_empty())
        .collect()
}

fn label(key: &str, mac: bool, symbols: bool) -> SharedString {
    let key = key.to_lowercase();
    let key = match key.as_str() {
        "secondary" | "mod" if mac => "cmd",
        "secondary" | "mod" => "ctrl",
        "control" => "ctrl",
        "option" => "alt",
        "command" | "super" | "win" | "meta" => "cmd",
        "esc" => "escape",
        "return" => "enter",
        other => other,
    };
    let mac_symbols = mac && symbols;
    let name = match key {
        "cmd" if mac_symbols => "⌘",
        "shift" if mac_symbols => "⇧",
        "alt" if mac_symbols => "⌥",
        "ctrl" if mac_symbols => "⌃",
        "enter" if mac_symbols => "↩",
        "backspace" if mac_symbols => "⌫",
        "delete" if mac_symbols => "⌦",
        "tab" if mac_symbols => "⇥",
        "escape" if mac_symbols => "⎋",
        "cmd" if mac => "Cmd",
        "alt" if mac => "Option",
        "cmd" => "Win",
        "ctrl" => "Ctrl",
        "shift" => "Shift",
        "alt" => "Alt",
        "fn" => "Fn",
        "enter" => "Enter",
        "backspace" => "Backspace",
        "delete" => "Del",
        "tab" => "Tab",
        "escape" => "Esc",
        "space" => "Space",
        "left" => "←",
        "right" => "→",
        "up" => "↑",
        "down" => "↓",
        "pageup" => "PgUp",
        "pagedown" => "PgDn",
        "home" => "Home",
        "end" => "End",
        "insert" => "Ins",
        other => {
            let mut chars = other.chars();
            return match chars.next() {
                Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()).into(),
                None => SharedString::default(),
            };
        }
    };
    name.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_chords_and_dash_keys() {
        assert_eq!(parse("ctrl-shift-n"), vec![vec!["ctrl", "shift", "n"]]);
        assert_eq!(
            parse("cmd-k cmd-s"),
            vec![vec!["cmd", "k"], vec!["cmd", "s"]]
        );
        assert_eq!(parse("ctrl--"), vec![vec!["ctrl", "-"]]);
        assert_eq!(parse("-"), vec![vec!["-"]]);
        assert_eq!(parse("  f5  "), vec![vec!["f5"]]);
    }

    #[test]
    #[cfg(not(target_os = "macos"))]
    fn plain_text_joins_with_plus() {
        assert_eq!(keys_text("secondary-shift-n"), "Ctrl+Shift+N");
        assert_eq!(keys_text("ctrl-k ctrl-s"), "Ctrl+K Ctrl+S");
    }

    #[test]
    fn only_a_spelled_out_tab_gets_an_icon() {
        let kbd = Kbd::new("tab").variant(KbdVariant::Flat);
        assert_eq!(kbd.icon(&label("tab", false, true)), Some(IconName::Tab));
        assert_eq!(kbd.icon(&label("tab", true, true)), None);
        assert_eq!(kbd.icon(&label("enter", false, true)), None);
        assert_eq!(Kbd::new("tab").icon("Tab"), None);
    }

    #[test]
    fn labels_per_platform() {
        assert_eq!(label("cmd", true, true), "⌘");
        assert_eq!(label("secondary", true, true), "⌘");
        assert_eq!(label("secondary", false, true), "Ctrl");
        assert_eq!(label("alt", true, false), "Option");
        assert_eq!(label("alt", false, true), "Alt");
        assert_eq!(label("enter", false, true), "Enter");
        assert_eq!(label("k", false, true), "K");
        assert_eq!(label("f12", false, true), "F12");
        assert_eq!(label("left", false, true), "←");
    }
}
