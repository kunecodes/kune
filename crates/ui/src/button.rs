use std::mem;

use gpui::{
    AnyElement, App, ClickEvent, Div, ElementId, FontWeight, Hsla, InteractiveElement,
    Interactivity, IntoElement, ParentElement, Pixels, Refineable, RenderOnce, SharedString,
    Stateful, StatefulInteractiveElement, StyleRefinement, Styled, Window, div,
    prelude::FluentBuilder, px, transparent_black,
};
use theme::{ActiveTheme, ThemeColors};

use crate::{
    Icon, IconName, IconSize, Tooltip, TooltipExt, kbd::keys_text, spinner::spinning_icon,
};

const GROUP: &str = "ui-button";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ButtonVariant {
    #[default]
    Default,
    Accent,
    Destructive,
    Outline,
    Ghost,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ButtonSize {
    XSmall,
    Small,
    #[default]
    Medium,
    Large,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum IconPosition {
    #[default]
    Start,
    End,
}

struct Metrics {
    height: Pixels,
    padding_x: Pixels,
    gap: Pixels,
    radius: Pixels,
    text: Pixels,
    icon: IconSize,
}

impl ButtonSize {
    fn metrics(self) -> Metrics {
        let (height, padding_x, gap, radius, text, icon) = match self {
            ButtonSize::XSmall => (20., 6., 4., 4., 12., IconSize::XSmall),
            ButtonSize::Small => (24., 8., 4., 5., 12., IconSize::Small),
            ButtonSize::Medium => (28., 10., 6., 6., 13., IconSize::Medium),
            ButtonSize::Large => (32., 12., 6., 7., 14., IconSize::Large),
        };
        Metrics {
            height: px(height),
            padding_x: px(padding_x),
            gap: px(gap),
            radius: px(radius),
            text: px(text),
            icon,
        }
    }
}

struct Colors {
    bg: Hsla,
    fg: Hsla,
    border: Option<Hsla>,
    hover_bg: Hsla,
    hover_fg: Hsla,
    active_bg: Hsla,
    selected_bg: Hsla,
}

impl ButtonVariant {
    fn colors(self, c: &ThemeColors) -> Colors {
        let subtle = |bg: Hsla, fg: Hsla, border: Option<Hsla>| Colors {
            bg,
            fg,
            border,
            hover_bg: c.hover,
            hover_fg: c.text,
            active_bg: c.border,
            selected_bg: c.hover,
        };
        match self {
            ButtonVariant::Default => subtle(c.raised, c.text, None),
            ButtonVariant::Accent => Colors {
                bg: c.accent,
                fg: c.accent_fg,
                border: None,
                hover_bg: c.accent.opacity(0.9),
                hover_fg: c.accent_fg,
                active_bg: c.accent.opacity(0.8),
                selected_bg: c.accent.opacity(0.75),
            },
            ButtonVariant::Destructive => Colors {
                bg: c.danger.opacity(0.15),
                fg: c.danger,
                border: None,
                hover_bg: c.danger.opacity(0.25),
                hover_fg: c.danger,
                active_bg: c.danger.opacity(0.35),
                selected_bg: c.danger.opacity(0.25),
            },
            ButtonVariant::Outline => subtle(transparent_black(), c.text, Some(c.border)),
            ButtonVariant::Ghost => subtle(transparent_black(), c.muted, None),
        }
    }
}

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
type DrawIcon = Box<dyn FnOnce(&dyn Fn(IconName) -> Icon) -> AnyElement>;

#[derive(IntoElement)]
pub struct Button {
    base: Stateful<Div>,
    label: Option<SharedString>,
    variant: ButtonVariant,
    size: ButtonSize,
    icon: Option<IconName>,
    draw_icon: Option<DrawIcon>,
    icon_position: IconPosition,
    keybinding: Option<SharedString>,
    disabled: bool,
    loading: bool,
    selected: bool,
    full_width: bool,
    on_click: Option<ClickHandler>,
}

impl Button {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            base: div().id(id),
            label: None,
            variant: ButtonVariant::default(),
            size: ButtonSize::default(),
            icon: None,
            draw_icon: None,
            icon_position: IconPosition::default(),
            keybinding: None,
            disabled: false,
            loading: false,
            selected: false,
            full_width: false,
            on_click: None,
        }
    }

    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn variant(mut self, variant: ButtonVariant) -> Self {
        self.variant = variant;
        self
    }

    pub fn size(mut self, size: ButtonSize) -> Self {
        self.size = size;
        self
    }

    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    // For an icon that's more than one: `draw` gets a function that makes icons in the button's
    // size and colors.
    pub(crate) fn icon_with(
        mut self,
        draw: impl FnOnce(&dyn Fn(IconName) -> Icon) -> AnyElement + 'static,
    ) -> Self {
        self.draw_icon = Some(Box::new(draw));
        self
    }

    pub fn icon_position(mut self, position: IconPosition) -> Self {
        self.icon_position = position;
        self
    }

    /// Shows the key after the label. It doesn't bind it.
    pub fn keybinding(mut self, keys: &str) -> Self {
        self.keybinding = Some(keys_text(keys).into());
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Shows a spinner in place of the icon (or before the label) and ignores clicks.
    pub fn loading(mut self, loading: bool) -> Self {
        self.loading = loading;
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn full_width(mut self, full_width: bool) -> Self {
        self.full_width = full_width;
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }
}

impl Styled for Button {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl InteractiveElement for Button {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}

impl StatefulInteractiveElement for Button {}

impl RenderOnce for Button {
    fn render(mut self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let m = self.size.metrics();
        let c = self.variant.colors(&cx.theme().colors);
        let enabled = !self.disabled && !self.loading;
        let (bg, fg) = if self.selected {
            (c.selected_bg, c.hover_fg)
        } else {
            (c.bg, c.fg)
        };

        // An svg doesn't inherit text color, so the icon tracks the button's hover itself.
        let tinted = |name| {
            Icon::new(name)
                .icon_size(m.icon)
                .text_color(fg)
                .when(enabled, |icon| {
                    icon.group_hover(GROUP, move |style| style.text_color(c.hover_fg))
                })
        };
        let icon = if self.loading {
            Some(spinning_icon(m.icon).text_color(fg).into_any_element())
        } else if let Some(draw) = self.draw_icon {
            Some(draw(&tinted))
        } else {
            self.icon.map(|name| tinted(name).into_any_element())
        };
        let position = match self.icon {
            Some(_) => self.icon_position,
            None => IconPosition::Start,
        };
        let (start_icon, end_icon) = match position {
            IconPosition::Start => (icon, None),
            IconPosition::End => (None, icon),
        };

        // Tinted with the label's color, so it reads on every variant.
        let keybinding = self.keybinding.map(|keys| {
            div()
                .ml(px(2.))
                .mr(px(-4.))
                .px(px(5.))
                .rounded(px(4.))
                .bg(fg.opacity(0.13))
                .text_size(px(11.))
                .line_height(px(16.))
                .child(keys)
        });

        // Styles set by the caller through `Styled` win over the button's own.
        let overrides = mem::take(self.base.style());
        let mut base = self
            .base
            .group(GROUP)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(m.gap)
            .h(m.height)
            .rounded(m.radius)
            .bg(bg)
            .text_color(fg)
            .text_size(m.text)
            .font_weight(FontWeight::MEDIUM)
            .whitespace_nowrap()
            .map(|this| match self.label {
                Some(_) => this.px(m.padding_x),
                None => this.w(m.height),
            })
            .when(self.full_width, |this| this.w_full())
            .when_some(c.border, |this, border| {
                this.border_1().border_color(border)
            })
            .when(self.disabled || self.loading, |this| this.opacity(0.5))
            .when(enabled, |this| {
                this.cursor_pointer()
                    .hover(move |style| style.bg(c.hover_bg).text_color(c.hover_fg))
                    .active(move |style| style.bg(c.active_bg))
            })
            .when_some(self.on_click.filter(|_| enabled), |this, handler| {
                this.on_click(handler)
            });
        base.style().refine(&overrides);

        base.children(start_icon)
            .children(self.label)
            .children(keybinding)
            .children(end_icon)
    }
}

impl TooltipExt for Button {
    fn with_tooltip(mut self, tooltip: Tooltip) -> Self {
        self.base = self.base.with_tooltip(tooltip);
        self
    }
}
