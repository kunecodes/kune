use std::{rc::Rc, time::Duration};

use gpui::{
    AnimationExt, AnyElement, App, ClipboardItem, ElementId, InteractiveElement, IntoElement,
    ParentElement, Pixels, Refineable, RenderOnce, SharedString, SpringAnimation, SpringConfig,
    StyleRefinement, Styled, Transformation, Window, deferred, div, prelude::FluentBuilder,
    relative, size,
};

use crate::{
    Button, ButtonSize, ButtonVariant, Icon, IconName, Placement, Presence, Tooltip, TooltipExt,
    inert, keep_press, slide,
};

const COPIED: Duration = Duration::from_millis(1500);
// Underdamped, so the icons overshoot a little.
const POP: SpringConfig = SpringConfig::new(420., 24., 1.);

type ChangeHandler = Rc<dyn Fn(&bool, &mut Window, &mut App)>;

#[derive(Default)]
struct State {
    copied: bool,
    // Tells a timer whether its copy is still the last one.
    copies: usize,
    bubble: Presence,
}

#[derive(IntoElement)]
pub struct CopyButton {
    id: ElementId,
    text: SharedString,
    tooltip: SharedString,
    size: ButtonSize,
    variant: ButtonVariant,
    labelled: bool,
    style: StyleRefinement,
    on_change: Option<ChangeHandler>,
}

impl CopyButton {
    pub fn new(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            tooltip: "Copy".into(),
            size: ButtonSize::default(),
            variant: ButtonVariant::Ghost,
            labelled: false,
            style: StyleRefinement::default(),
            on_change: None,
        }
    }

    pub fn tooltip(mut self, tooltip: impl Into<SharedString>) -> Self {
        self.tooltip = tooltip.into();
        self
    }

    pub fn size(mut self, size: ButtonSize) -> Self {
        self.size = size;
        self
    }

    pub fn variant(mut self, variant: ButtonVariant) -> Self {
        self.variant = variant;
        self
    }

    pub fn labelled(mut self, labelled: bool) -> Self {
        self.labelled = labelled;
        self
    }

    pub fn on_change(mut self, handler: impl Fn(&bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }
}

impl Styled for CopyButton {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for CopyButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id.clone(), cx, |_, _| State::default());
        let (copied, bubble) = state.update(cx, |state, cx| {
            let shown = state.copied && !self.labelled;
            (state.copied, state.bubble.step(shown, window, cx))
        });

        let (text, on_change) = (self.text, self.on_change);
        let state = state.downgrade();
        let selector = self.id.to_string();
        let mut button = Button::new(self.id)
            .size(self.size)
            .variant(self.variant)
            .icon_with(move |icon| morph(icon(IconName::Copy), icon(IconName::Check), copied))
            .on_click(move |_, window, cx| {
                // The row under it may take clicks too.
                cx.stop_propagation();
                cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
                let copy = state.update(cx, |state, cx| {
                    state.copied = true;
                    state.copies += 1;
                    cx.notify();
                    state.copies
                });
                let Ok(copy) = copy else { return };
                if let Some(on_change) = &on_change {
                    on_change(&true, window, cx);
                }
                let (state, on_change) = (state.clone(), on_change.clone());
                window
                    .spawn(cx, async move |cx| {
                        cx.background_executor().timer(COPIED).await;
                        cx.update(|window, cx| {
                            let over = state.update(cx, |state, cx| {
                                let over = state.copies == copy;
                                if over {
                                    state.copied = false;
                                    cx.notify();
                                }
                                over
                            });
                            // Its state is gone once it's scrolled away; the parent still has to
                            // hear that it's over.
                            if over.unwrap_or(true)
                                && let Some(on_change) = &on_change
                            {
                                on_change(&false, window, cx);
                            }
                        })
                        .ok();
                    })
                    .detach();
            })
            .debug_selector(move || selector)
            .when(self.labelled, |this| {
                this.label(if copied { "Copied" } else { "Copy" })
            })
            // A press hides the tooltip until the pointer has rested again, so "Copied" has its
            // own bubble.
            .when(!self.labelled && !copied && bubble == 0., |this| {
                this.with_tooltip(Tooltip::new(self.tooltip))
            });
        button.style().refine(&self.style);

        div()
            .flex_none()
            .child(keep_press(button))
            .when(bubble > 0., |this| {
                let tooltip = div().opacity(bubble).child(Tooltip::new("Copied"));
                let placement = Placement::beside_parent(Pixels::ZERO, tooltip);
                this.child(deferred(inert(slide(placement, bubble), true)).with_priority(1))
            })
    }
}

// The copy icon shrinks away while the check is drawn along its stroke, left to right.
fn morph(copy: Icon, check: Icon, copied: bool) -> AnyElement {
    let spring = SpringAnimation::new(POP).to(if copied { 1. } else { 0. });
    div()
        .relative()
        .flex_none()
        .with_spring("copy-icon", spring, |this, phase: f32| {
            let scaled = |scale: f32| Transformation::scale(size(scale, scale));
            let left = (1. - phase * 2.).clamp(0., 1.);
            let drawn = ((phase - 0.25) / 0.75).clamp(0., 1.);
            this.child(copy.transform(scaled(1. - phase * 0.5).with_alpha(left)))
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .h_full()
                        .w(relative(drawn))
                        .overflow_hidden()
                        .child(check.transform(scaled(0.5 + phase * 0.5))),
                )
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use gpui::{Context, Render, TestAppContext, VisualTestContext};

    use super::*;

    struct Page {
        shown: bool,
        changes: Rc<RefCell<Vec<bool>>>,
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let changes = self.changes.clone();
            div().size_full().when(self.shown, |this| {
                this.child(
                    CopyButton::new("copy", "some code")
                        .on_change(move |copied, _, _| changes.borrow_mut().push(*copied)),
                )
            })
        }
    }

    type Changes = Rc<RefCell<Vec<bool>>>;

    fn page(cx: &mut TestAppContext) -> (gpui::Entity<Page>, Changes, &mut VisualTestContext) {
        cx.update(|cx| {
            cx.set_global(theme::Theme::dark());
            cx.set_reduce_motion(true);
        });
        let changes = Changes::default();
        let (view, cx) = cx.add_window_view(|_, _| Page {
            shown: true,
            changes: changes.clone(),
        });
        cx.run_until_parked();
        (view, changes, cx)
    }

    fn click(cx: &mut VisualTestContext) {
        let button = cx.debug_bounds("copy").unwrap();
        cx.simulate_click(button.center(), Default::default());
        cx.run_until_parked();
    }

    fn wait(cx: &mut VisualTestContext, time: Duration) {
        cx.executor().advance_clock(time);
        cx.run_until_parked();
    }

    #[gpui::test]
    fn says_copied_until_a_while_after_the_last_copy(cx: &mut TestAppContext) {
        let (_, changes, cx) = page(cx);
        assert!(cx.debug_bounds("tooltip-Copied").is_none());

        click(cx);
        let copied = cx.read_from_clipboard().and_then(|item| item.text());
        assert_eq!(copied.as_deref(), Some("some code"));
        assert!(cx.debug_bounds("tooltip-Copied").is_some());

        wait(cx, COPIED / 2);
        click(cx);
        wait(cx, COPIED / 2);
        assert!(cx.debug_bounds("tooltip-Copied").is_some());

        wait(cx, COPIED / 2);
        assert!(cx.debug_bounds("tooltip-Copied").is_none());
        assert_eq!(*changes.borrow(), [true, true, false]);
    }

    #[gpui::test]
    fn the_parent_hears_its_over_when_the_button_is_gone(cx: &mut TestAppContext) {
        let (view, changes, cx) = page(cx);
        click(cx);
        view.update(cx, |page, cx| {
            page.shown = false;
            cx.notify();
        });
        cx.run_until_parked();
        wait(cx, COPIED);
        assert_eq!(*changes.borrow(), [true, false]);
    }
}
