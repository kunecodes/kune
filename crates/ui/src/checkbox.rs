use std::rc::Rc;

use gpui::{
    AnimationExt, App, ElementId, InteractiveElement, IntoElement, ParentElement, Pixels,
    RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, px,
};
use theme::ActiveTheme;

use crate::{Icon, IconName, LabelPosition, Text, TextSize, animation::toggle};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CheckState {
    #[default]
    Unchecked,
    Checked,
    /// Some but not all of what it stands for is checked ("select all").
    Indeterminate,
}

impl CheckState {
    /// What a click turns it into: checked, unless it already is.
    pub fn toggled(self) -> Self {
        match self {
            CheckState::Checked => CheckState::Unchecked,
            CheckState::Unchecked | CheckState::Indeterminate => CheckState::Checked,
        }
    }
}

impl From<bool> for CheckState {
    fn from(checked: bool) -> Self {
        if checked {
            CheckState::Checked
        } else {
            CheckState::Unchecked
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CheckboxSize {
    Small,
    #[default]
    Medium,
}

impl CheckboxSize {
    /// Box, indeterminate dash width and corner radius.
    fn metrics(self) -> (Pixels, Pixels, Pixels) {
        match self {
            CheckboxSize::Small => (px(14.), px(6.), px(3.)),
            CheckboxSize::Medium => (px(16.), px(8.), px(4.)),
        }
    }

    fn text(self) -> TextSize {
        match self {
            CheckboxSize::Small => TextSize::Small,
            CheckboxSize::Medium => TextSize::Medium,
        }
    }
}

const GROUP: &str = "ui-checkbox";

type ChangeHandler = Rc<dyn Fn(CheckState, &mut Window, &mut App)>;

/// A checkbox. Controlled: it shows `checked` and reports clicks through
/// [`on_change`](Self::on_change).
#[derive(IntoElement)]
pub struct Checkbox {
    id: ElementId,
    checked: CheckState,
    label: Option<SharedString>,
    label_position: LabelPosition,
    size: CheckboxSize,
    disabled: bool,
    on_change: Option<ChangeHandler>,
}

impl Checkbox {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            checked: CheckState::default(),
            label: None,
            label_position: LabelPosition::default(),
            size: CheckboxSize::default(),
            disabled: false,
            on_change: None,
        }
    }

    /// Takes a `CheckState` or a `bool`.
    pub fn checked(mut self, checked: impl Into<CheckState>) -> Self {
        self.checked = checked.into();
        self
    }

    /// Clicking the label toggles too.
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// Default `End`: the label after the box.
    pub fn label_position(mut self, position: LabelPosition) -> Self {
        self.label_position = position;
        self
    }

    pub fn size(mut self, size: CheckboxSize) -> Self {
        self.size = size;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Called on click with [`CheckState::toggled`].
    pub fn on_change(
        mut self,
        handler: impl Fn(CheckState, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for Checkbox {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = &cx.theme().colors;
        let (size, dash, radius) = self.size.metrics();
        let enabled = !self.disabled;
        let state = self.checked;
        let filled = state != CheckState::Unchecked;
        let (border_off, border_on) = (colors.muted.opacity(0.5), colors.accent);
        let (bg_off, bg_on) = (colors.raised, colors.accent);
        let (border_hover, bg_hover) = match filled {
            true => (colors.accent.opacity(0.9), colors.accent.opacity(0.9)),
            false => (colors.muted, colors.hover),
        };
        let mark_color = colors.accent_fg;

        // The fill and mark fade on a spring; unchecked keeps the check, invisible, so it fades
        // out too. A newly shown checkbox starts settled.
        let checkbox = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(size)
            .rounded(radius)
            .border_1()
            .when(enabled, |this| {
                this.group_hover(GROUP, move |style| {
                    style.border_color(border_hover).bg(bg_hover)
                })
            })
            .with_spring("checkbox-box", toggle(filled), move |this, phase| {
                let mark = match state {
                    CheckState::Indeterminate => div()
                        .w(dash)
                        .h(px(2.))
                        .rounded_full()
                        .bg(mark_color)
                        .into_any_element(),
                    _ => Icon::new(IconName::Check)
                        .size(size)
                        .text_color(mark_color)
                        .into_any_element(),
                };
                this.border_color(phase.interpolate_clamped(border_off, border_on))
                    .bg(phase.interpolate_clamped(bg_off, bg_on))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .opacity(phase.0.clamp(0., 1.))
                            .child(mark),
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
                LabelPosition::Start => this.children(label).child(checkbox),
                LabelPosition::End => this.child(checkbox).children(label),
            })
            .when(enabled, |this| this.cursor_pointer())
            .when_some(self.on_change.filter(|_| enabled), |this, on_change| {
                this.on_click(move |_, window, cx| on_change(state.toggled(), window, cx))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn click_checks_unless_checked() {
        assert_eq!(CheckState::Unchecked.toggled(), CheckState::Checked);
        assert_eq!(CheckState::Indeterminate.toggled(), CheckState::Checked);
        assert_eq!(CheckState::Checked.toggled(), CheckState::Unchecked);
    }
}
