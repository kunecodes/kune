use gpui::{
    App, AppContext, Bounds, Context, Div, IntoElement, ParentElement, Pixels, Point, Render,
    RenderOnce, SharedString, Size, Stateful, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, px,
};
use theme::ActiveTheme;

use crate::{
    Anchor, Color, Placement, Side, Text, TextSize,
    animation::{fade_in, slide_in},
    kbd::keys_text,
};

/// A tooltip anchored to its control: 4px off `side`, centred on it, flipped or shifted to stay
/// 8px inside the window. Attach with [`TooltipExt::with_tooltip`]; render it directly to get the
/// bubble alone.
#[derive(Clone, IntoElement)]
pub struct Tooltip {
    title: SharedString,
    meta: Option<SharedString>,
    keybinding: Option<SharedString>,
    side: Side,
}

impl Tooltip {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            meta: None,
            keybinding: None,
            side: Side::default(),
        }
    }

    pub fn meta(mut self, meta: impl Into<SharedString>) -> Self {
        self.meta = Some(meta.into());
        self
    }

    /// Shown muted after the title as plain text (`"ctrl-shift-n"` reads "Ctrl+Shift+N").
    pub fn keybinding(mut self, keybinding: impl Into<SharedString>) -> Self {
        self.keybinding = Some(keybinding.into());
        self
    }

    pub fn side(mut self, side: Side) -> Self {
        self.side = side;
        self
    }
}

impl RenderOnce for Tooltip {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = &cx.theme().colors;
        // GPUI lays tooltips out at their minimum width, where wrapped text would break at
        // every word.
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(2.))
            .px(px(8.))
            .py(px(5.))
            .rounded(px(6.))
            .bg(colors.raised)
            .border_1()
            .border_color(colors.border)
            .shadow_md()
            .whitespace_nowrap()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(Text::new(self.title).size(TextSize::Small))
                    .children(self.keybinding.map(|keys| {
                        Text::new(keys_text(&keys))
                            .size(TextSize::Small)
                            .color(Color::Muted)
                    })),
            )
            .when_some(self.meta, |this, meta| {
                this.child(Text::new(meta).size(TextSize::XSmall).color(Color::Muted))
            })
    }
}

pub trait TooltipExt: Sized {
    fn with_tooltip(self, tooltip: Tooltip) -> Self;
}

impl TooltipExt for Stateful<Div> {
    fn with_tooltip(self, tooltip: Tooltip) -> Self {
        let anchor = Anchor::new();
        self.child(anchor.probe()).tooltip(move |window, cx| {
            let view = TooltipView {
                tooltip: tooltip.clone(),
                anchor: anchor.clone(),
                pointer: window.mouse_position(),
            };
            cx.new(|_| view).into()
        })
    }
}

struct TooltipView {
    tooltip: Tooltip,
    anchor: Anchor,
    pointer: Point<Pixels>,
}

impl Render for TooltipView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let target = self
            .anchor
            .bounds()
            .unwrap_or_else(|| Bounds::new(self.pointer, Size::default()));
        let bubble = fade_in(div().child(self.tooltip.clone()), "tooltip-fade");
        slide_in(
            Placement::new(target, bubble).side(self.tooltip.side),
            "tooltip-slide",
        )
    }
}
