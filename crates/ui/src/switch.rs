use std::rc::Rc;

use gpui::{
    AnimationExt, App, ElementId, InteractiveElement, IntoElement, ParentElement, Pixels,
    RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, px,
};
use theme::ActiveTheme;

use crate::{Text, TextSize, animation::toggle};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LabelPosition {
    Start,
    #[default]
    End,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SwitchSize {
    Small,
    #[default]
    Medium,
}

impl SwitchSize {
    /// Track width and height.
    fn track(self) -> (Pixels, Pixels) {
        match self {
            SwitchSize::Small => (px(24.), px(14.)),
            SwitchSize::Medium => (px(32.), px(18.)),
        }
    }

    fn text(self) -> TextSize {
        match self {
            SwitchSize::Small => TextSize::Small,
            SwitchSize::Medium => TextSize::Medium,
        }
    }
}

const INSET: Pixels = px(2.);
const GROUP: &str = "ui-switch";

type ChangeHandler = Rc<dyn Fn(bool, &mut Window, &mut App)>;

/// An on / off toggle. Controlled: it shows `checked` and reports clicks through
/// [`on_change`](Self::on_change).
#[derive(IntoElement)]
pub struct Switch {
    id: ElementId,
    checked: bool,
    label: Option<SharedString>,
    label_position: LabelPosition,
    size: SwitchSize,
    disabled: bool,
    on_change: Option<ChangeHandler>,
}

impl Switch {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            checked: false,
            label: None,
            label_position: LabelPosition::default(),
            size: SwitchSize::default(),
            disabled: false,
            on_change: None,
        }
    }

    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    /// Clicking the label toggles too.
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// Default `End`: the label after the switch.
    pub fn label_position(mut self, position: LabelPosition) -> Self {
        self.label_position = position;
        self
    }

    pub fn size(mut self, size: SwitchSize) -> Self {
        self.size = size;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Called with the new value when clicked.
    pub fn on_change(mut self, handler: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for Switch {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = &cx.theme().colors;
        let (width, height) = self.size.track();
        let knob = height - INSET * 2.;
        let enabled = !self.disabled;
        let checked = self.checked;
        let (track_off, track_on) = (colors.border, colors.accent);
        let (knob_off, knob_on) = (colors.muted, colors.accent_fg);
        let (track_hover, knob_hover) = match checked {
            true => (colors.accent.opacity(0.9), colors.accent_fg),
            false => (colors.border, colors.text),
        };
        let travel = width - INSET * 2. - knob;

        // The knob slides and the colours blend on a spring; a newly shown switch starts settled.
        let switch = div()
            .flex()
            .flex_none()
            .items_center()
            .w(width)
            .h(height)
            .px(INSET)
            .rounded_full()
            .when(enabled, |this| {
                this.group_hover(GROUP, move |style| style.bg(track_hover))
            })
            .with_spring("switch-track", toggle(checked), move |this, phase| {
                let progress = phase.0.clamp(0., 1.);
                this.bg(phase.interpolate_clamped(track_off, track_on))
                    .child(
                        div()
                            .flex_none()
                            .size(knob)
                            .ml(travel * progress)
                            .rounded_full()
                            .bg(phase.interpolate_clamped(knob_off, knob_on))
                            .when(enabled, |this| {
                                this.group_hover(GROUP, move |style| style.bg(knob_hover))
                            }),
                    )
            });
        let label = self
            .label
            .map(|label| Text::new(label).size(self.size.text()));

        div()
            .id(self.id)
            .group(GROUP)
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .when(self.disabled, |this| this.opacity(0.5))
            .map(|this| match self.label_position {
                LabelPosition::Start => this.children(label).child(switch),
                LabelPosition::End => this.child(switch).children(label),
            })
            .when(enabled, |this| this.cursor_pointer())
            .when_some(self.on_change.filter(|_| enabled), |this, on_change| {
                this.on_click(move |_, window, cx| on_change(!checked, window, cx))
            })
    }
}
