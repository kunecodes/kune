use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    App, ClickEvent, ElementId, FontWeight, InteractiveElement, IntoElement, ParentElement, Pixels,
    SharedString, StatefulInteractiveElement, Styled, Window, canvas, div, ease_out_quint,
    prelude::FluentBuilder, px,
};
use theme::ActiveTheme;
use ui::{Icon, IconName, IconSize, Side, Spinner, Tooltip, TooltipExt};

pub(crate) const ROW: Pixels = px(32.);
pub(crate) const CONTROL: Pixels = px(28.);
pub(crate) const GAP: Pixels = px(4.);
pub(crate) const PADDING: Pixels = px(6.);
pub(crate) const FIELD_PADDING: Pixels = px(6.);
// Added around the field on one row, so its text sits a little off the paperclip.
pub(crate) const ROW_FIELD_INSET: Pixels = px(2.);
const FIELD_MIN: Pixels = px(128.);
const RADIUS_ROW: f32 = 23.;
const RADIUS_TALL: f32 = 14.;
const MORPH: Duration = Duration::from_millis(200);
const SEND_GAP: Pixels = px(4.);

const MODEL_PLACEHOLDER: &str = "Opus 4.7";
const EFFORT_PLACEHOLDER: &str = "High";

#[derive(Default)]
pub(crate) struct Shape {
    tall: bool,
    from: f32,
    since: Option<Instant>,
    deck: Rc<Cell<Pixels>>,
    controls: Rc<Cell<Pixels>>,
}

pub(crate) struct Frame {
    pub tall: bool,
    pub radius: Pixels,
    pub control_radius: Pixels,
}

impl Shape {
    // `line_width` is the text laid on one line, `None` once it holds a newline.
    pub(crate) fn frame(
        &mut self,
        line_width: Option<Pixels>,
        window: &mut Window,
        cx: &App,
    ) -> Frame {
        let tall = self.wants_tall(line_width);
        let now = Instant::now();
        if tall != self.tall {
            self.from = self.progress(now);
            self.tall = tall;
            self.since = Some(now);
        }
        let target = if self.tall { 1. } else { 0. };
        let progress = if cx.reduce_motion() {
            target
        } else {
            self.progress(now)
        };
        if progress == target {
            self.since = None;
        } else {
            window.request_animation_frame();
        }
        let radius = RADIUS_ROW + (RADIUS_TALL - RADIUS_ROW) * progress;
        // Concentric with the box: its radius less the padding and border.
        let control_radius = (radius - f32::from(PADDING) - 1.).min(f32::from(CONTROL) / 2.);
        Frame {
            tall: self.tall,
            radius: px(radius),
            control_radius: px(control_radius),
        }
    }

    fn wants_tall(&self, line_width: Option<Pixels>) -> bool {
        let Some(line_width) = line_width else {
            return true;
        };
        let deck = self.deck.get();
        // Not laid out yet: start on one row rather than flash two.
        if deck <= px(0.) {
            return false;
        }
        let field = deck - CONTROL - GAP * 2. - self.controls.get();
        let room = field - (FIELD_PADDING + ROW_FIELD_INSET) * 2.;
        field < FIELD_MIN || line_width > room
    }

    fn progress(&self, now: Instant) -> f32 {
        let target = if self.tall { 1. } else { 0. };
        let Some(since) = self.since else {
            return target;
        };
        let t = now.duration_since(since).as_secs_f32()
            / (MORPH.as_secs_f32() * (target - self.from).abs());
        if t.is_nan() || t >= 1. {
            return target;
        }
        self.from + (target - self.from) * ease_out_quint()(t)
    }

    pub(crate) fn measure_deck(&self) -> impl IntoElement {
        measure(self.deck.clone())
    }

    pub(crate) fn measure_controls(&self) -> impl IntoElement {
        measure(self.controls.clone())
    }
}

// Records the parent's width; a change draws again so the shape can follow.
fn measure(width: Rc<Cell<Pixels>>) -> impl IntoElement {
    canvas(
        move |bounds, window, _| {
            if width.replace(bounds.size.width) != bounds.size.width {
                window.request_animation_frame();
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

pub(crate) fn attach_button(radius: Pixels, cx: &App) -> impl IntoElement {
    let colors = &cx.theme().colors;
    let (hover, text) = (colors.hover, colors.text);
    div().flex_none().h(ROW).flex().items_center().child(
        div()
            .id("composer-attach")
            .group("composer-attach")
            .size(CONTROL)
            .flex()
            .items_center()
            .justify_center()
            .rounded(radius)
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .child(
                Icon::new(IconName::Paperclip)
                    .icon_size(IconSize::Medium)
                    .text_color(colors.muted)
                    .group_hover("composer-attach", move |style| style.text_color(text)),
            )
            .with_tooltip(Tooltip::new("Attach files").side(Side::Top)),
    )
}

pub(crate) fn model_trigger(radius: Pixels, cx: &App) -> impl IntoElement {
    let colors = &cx.theme().colors;
    let (hover, text) = (colors.hover, colors.text);
    div()
        .id("composer-model")
        .group("composer-model")
        .flex_none()
        .h(CONTROL)
        .px(px(8.))
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded(radius)
        .text_size(px(13.))
        .text_color(colors.muted)
        .whitespace_nowrap()
        .cursor_pointer()
        .hover(move |style| style.bg(hover).text_color(text))
        .child(
            div()
                .font_weight(FontWeight::MEDIUM)
                .text_color(text)
                .child(MODEL_PLACEHOLDER),
        )
        .child(EFFORT_PLACEHOLDER)
        .child(
            Icon::new(IconName::ChevronDown)
                .icon_size(IconSize::XSmall)
                .text_color(colors.muted)
                .group_hover("composer-model", move |style| style.text_color(text)),
        )
}

pub(crate) enum SendMode {
    Send { enabled: bool, sending: bool },
    Stop { keys: Option<SharedString> },
}

pub(crate) fn send_button(
    mode: SendMode,
    radius: Pixels,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> impl IntoElement {
    let colors = &cx.theme().colors;
    let accent = colors.accent;
    let (id, enabled, icon, tooltip): (ElementId, _, _, _) = match mode {
        SendMode::Send { enabled, sending } => {
            let color = if enabled {
                colors.accent_fg
            } else {
                colors.muted
            };
            let icon = if sending {
                Spinner::new().size(IconSize::Medium).into_any_element()
            } else {
                Icon::new(IconName::ArrowUp)
                    .icon_size(IconSize::Medium)
                    .text_color(color)
                    .into_any_element()
            };
            let tooltip = Tooltip::new("Send").keybinding("enter");
            ("composer-send".into(), enabled && !sending, icon, tooltip)
        }
        SendMode::Stop { keys } => {
            let icon = Icon::new(IconName::StopFilled)
                .icon_size(IconSize::Small)
                .text_color(colors.accent_fg)
                .into_any_element();
            let tooltip = match keys {
                Some(keys) => Tooltip::new("Stop").keybinding(keys),
                None => Tooltip::new("Stop"),
            };
            ("composer-stop".into(), true, icon, tooltip)
        }
    };
    div()
        .id(id)
        .flex_none()
        .ml(SEND_GAP)
        .size(CONTROL)
        .flex()
        .items_center()
        .justify_center()
        .rounded(radius)
        .bg(if enabled { accent } else { colors.hover })
        .child(icon)
        .when(enabled, |this| {
            this.cursor_pointer()
                .hover(move |style| style.bg(accent.opacity(0.9)))
                .active(move |style| style.bg(accent.opacity(0.8)))
                .on_click(on_click)
        })
        .with_tooltip(tooltip.side(Side::Top))
}
