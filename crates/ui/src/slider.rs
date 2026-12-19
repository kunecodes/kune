use std::{ops::RangeInclusive, rc::Rc};

use gpui::{
    App, Bounds, DispatchPhase, ElementId, HitboxBehavior, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point,
    RenderOnce, Styled, Window, canvas, div, prelude::FluentBuilder, px, relative,
};
use theme::ActiveTheme;

const HEIGHT: Pixels = px(18.);
const TRACK: Pixels = px(4.);
const KNOB: Pixels = px(14.);
const KNOB_RADIUS: Pixels = px(4.);
const GROUP: &str = "ui-slider";

type ValueHandler = Rc<dyn Fn(f32, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Slider {
    id: ElementId,
    value: f32,
    scale: Scale,
    disabled: bool,
    on_change: Option<ValueHandler>,
    on_release: Option<ValueHandler>,
}

#[derive(Clone, Copy)]
struct Scale {
    min: f32,
    max: f32,
    step: f32,
}

impl Scale {
    fn fraction(self, value: f32) -> f32 {
        ((value - self.min) / (self.max - self.min)).clamp(0., 1.)
    }

    // The step nearest the pointer, which holds the knob by its middle.
    fn value_at(self, pointer: Point<Pixels>, bounds: Bounds<Pixels>) -> f32 {
        let along = pointer.x - bounds.left() - KNOB / 2.;
        let fraction = (along / (bounds.size.width - KNOB)).clamp(0., 1.);
        let steps = (fraction * (self.max - self.min) / self.step).round();
        (self.min + steps * self.step).min(self.max)
    }
}

impl Slider {
    pub fn new(id: impl Into<ElementId>, range: RangeInclusive<f32>, step: f32) -> Self {
        let (min, max) = range.into_inner();
        Self {
            id: id.into(),
            value: min,
            scale: Scale { min, max, step },
            disabled: false,
            on_change: None,
            on_release: None,
        }
    }

    pub fn value(mut self, value: f32) -> Self {
        self.value = value;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Called with each new value, on a press and while dragging.
    pub fn on_change(mut self, handler: impl Fn(f32, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }

    /// Called once the pointer lets go, after the last `on_change`, changed or not.
    pub fn on_release(mut self, handler: impl Fn(f32, &mut Window, &mut App) + 'static) -> Self {
        self.on_release = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for Slider {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = &cx.theme().colors;
        // Not opacity, which would show where the pieces overlap.
        let (filled, knob) = if self.disabled {
            (colors.muted, colors.muted)
        } else {
            (colors.accent, colors.text)
        };
        let rest = colors.border;
        let dragging = window.use_keyed_state(self.id.clone(), cx, |_, _| false);
        let enabled = !self.disabled;
        let (value, scale) = (self.value, self.scale);
        let fraction = scale.fraction(value);

        let change = move |to: f32, window: &mut Window, cx: &mut App| {
            if to != value
                && let Some(on_change) = &self.on_change
            {
                on_change(to, window, cx);
            }
        };
        let on_release = self.on_release;
        let pointer = canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds, hitbox, window, _| {
                let change = Rc::new(change);
                window.on_mouse_event({
                    let (dragging, change) = (dragging.clone(), change.clone());
                    move |event: &MouseDownEvent, phase, window, cx| {
                        if phase == DispatchPhase::Bubble
                            && event.button == MouseButton::Left
                            && hitbox.is_hovered(window)
                        {
                            dragging.update(cx, |dragging, _| *dragging = true);
                            change(scale.value_at(event.position, bounds), window, cx);
                            cx.stop_propagation();
                        }
                    }
                });
                // Captured, so a drag goes on over anything else in the window.
                window.on_mouse_event({
                    let dragging = dragging.clone();
                    move |event: &MouseMoveEvent, phase, window, cx| {
                        if phase != DispatchPhase::Capture || !*dragging.read(cx) {
                            return;
                        }
                        if event.pressed_button == Some(MouseButton::Left) {
                            change(scale.value_at(event.position, bounds), window, cx);
                            cx.stop_propagation();
                        } else {
                            dragging.update(cx, |dragging, _| *dragging = false);
                        }
                    }
                });
                window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture
                        || event.button != MouseButton::Left
                        || !*dragging.read(cx)
                    {
                        return;
                    }
                    dragging.update(cx, |dragging, _| *dragging = false);
                    if let Some(on_release) = &on_release {
                        on_release(value, window, cx);
                    }
                });
            },
        );

        div()
            .id(self.id)
            .group(GROUP)
            .relative()
            .w_full()
            .h(HEIGHT)
            .when(enabled, |this| this.cursor_pointer())
            .child(bar().left_0().right_0().bg(rest))
            // Up to the middle of the knob at its lowest, and on under the rest of the fill so their
            // round ends don't show.
            .child(bar().left_0().w(KNOB).bg(filled))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(KNOB / 2.)
                    .right(KNOB / 2.)
                    .child(bar().left_0().w(relative(fraction)).bg(filled))
                    .child(
                        div()
                            .absolute()
                            .top((HEIGHT - KNOB) / 2.)
                            .left(relative(fraction))
                            .ml(-KNOB / 2.)
                            .size(KNOB)
                            .rounded(KNOB_RADIUS)
                            .bg(knob),
                    ),
            )
            .when(enabled, |this| {
                this.child(pointer.absolute().top_0().left_0().size_full())
            })
    }
}

fn bar() -> gpui::Div {
    div()
        .absolute()
        .top((HEIGHT - TRACK) / 2.)
        .h(TRACK)
        .rounded_full()
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use gpui::{Context, Modifiers, Render, TestAppContext, point, size};

    use super::*;

    const VOLUME: Scale = Scale {
        min: 5.,
        max: 100.,
        step: 5.,
    };

    #[test]
    fn the_pointer_snaps_to_steps() {
        let bounds = Bounds::new(point(px(10.), px(0.)), size(px(204.), HEIGHT));
        let at = |x: f32| VOLUME.value_at(point(px(x), px(0.)), bounds);
        assert_eq!(at(-50.), 5.);
        assert_eq!(at(17.), 5.);
        assert_eq!(at(17. + 95.), 55.);
        assert_eq!(at(17. + 92.), 50.);
        assert_eq!(at(500.), 100.);
    }

    struct Volume {
        value: f32,
        log: Rc<RefCell<Vec<(&'static str, f32)>>>,
    }

    impl Render for Volume {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let this = cx.entity();
            let (changes, releases) = (self.log.clone(), self.log.clone());
            div().w(px(204.)).child(
                Slider::new("volume", 5.0..=100., 5.)
                    .value(self.value)
                    .on_change(move |value, _, cx| {
                        changes.borrow_mut().push(("change", value));
                        this.update(cx, |this, cx| {
                            this.value = value;
                            cx.notify();
                        });
                    })
                    .on_release(move |value, _, _| releases.borrow_mut().push(("release", value))),
            )
        }
    }

    #[gpui::test]
    fn dragging_changes_the_value_until_let_go(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_global(theme::Theme::dark()));
        let log = Rc::new(RefCell::new(Vec::new()));
        let view_log = log.clone();
        let (_, cx) = cx.add_window_view(move |_, _| Volume {
            value: 5.,
            log: view_log,
        });
        let (none, left) = (Modifiers::default(), MouseButton::Left);
        let at = |x: f32, y: f32| point(px(x), px(y));
        cx.simulate_mouse_down(at(7. + 95., 9.), left, none);
        // Away from the slider, and past its end.
        cx.simulate_mouse_move(at(400., 200.), left, none);
        cx.simulate_mouse_up(at(400., 200.), left, none);
        cx.simulate_mouse_move(at(20., 9.), None, none);
        assert_eq!(
            log.take(),
            [("change", 55.), ("change", 100.), ("release", 100.)]
        );
    }
}
