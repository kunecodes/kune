use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext, Bounds, Context, DispatchPhase, ElementId, Entity, HitboxBehavior,
    Hsla, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement,
    Pixels, RenderOnce, Rgba, Styled, Subscription, Window, canvas, div, linear_color_stop,
    linear_gradient, prelude::FluentBuilder, px, relative,
};
use theme::{ActiveTheme, hex, parse_hex};

use crate::{Align, Popover, TextInput, TextInputEvent};

const WIDTH: Pixels = px(212.);
const PAD_HEIGHT: Pixels = px(132.);
const HUE_HEIGHT: Pixels = px(12.);
const KNOB: Pixels = px(14.);

type ColorHandler = Rc<dyn Fn(Hsla, &mut Window, &mut App)>;

// Opens a panel to pick an opaque color in from its trigger.
#[derive(IntoElement)]
pub struct ColorPicker {
    id: ElementId,
    value: Hsla,
    trigger: Option<AnyElement>,
    align: Align,
    on_change: Option<ColorHandler>,
}

impl ColorPicker {
    pub fn new(id: impl Into<ElementId>, value: Hsla) -> Self {
        Self {
            id: id.into(),
            value,
            trigger: None,
            align: Align::Start,
            on_change: None,
        }
    }

    pub fn trigger(mut self, trigger: impl IntoElement) -> Self {
        self.trigger = Some(trigger.into_any_element());
        self
    }

    pub fn align(mut self, align: Align) -> Self {
        self.align = align;
        self
    }

    // Called with each new color, also while dragging.
    pub fn on_change(mut self, handler: impl Fn(Hsla, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for ColorPicker {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let (value, on_change) = (self.value, self.on_change);
        Popover::new(self.id)
            .align(self.align)
            .when_some(self.trigger, |popover, trigger| popover.trigger(trigger))
            .content(move |_, _| Panel {
                value,
                on_change: on_change.clone(),
            })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Hsv {
    h: f32,
    s: f32,
    v: f32,
}

impl Hsv {
    fn color(self) -> Hsla {
        let channel = |n: f32| {
            let k = (n + self.h * 6.) % 6.;
            self.v - self.v * self.s * k.min(4. - k).clamp(0., 1.)
        };
        Rgba {
            r: channel(5.),
            g: channel(3.),
            b: channel(1.),
            a: 1.,
        }
        .into()
    }

    // Grays have no hue and black no saturation: those stay as they were, so the knobs don't
    // jump when the color passes through.
    fn of(color: Hsla, before: Self) -> Self {
        let Rgba { r, g, b, .. } = color.into();
        let (max, min) = (r.max(g).max(b), r.min(g).min(b));
        let span = max - min;
        if max <= 0. {
            return Self { v: 0., ..before };
        }
        if span <= 0. {
            return Self {
                h: before.h,
                s: 0.,
                v: max,
            };
        }
        let sixths = if max == r {
            (g - b) / span
        } else if max == g {
            (b - r) / span + 2.
        } else {
            (r - g) / span + 4.
        };
        Self {
            h: (sixths / 6.).rem_euclid(1.),
            s: span / max,
            v: max,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Zone {
    Pad,
    Hue,
}

struct Picking {
    hsv: Hsv,
    dragging: Option<Zone>,
    input: Entity<TextInput>,
    on_change: Option<ColorHandler>,
    _typed: Subscription,
}

impl Picking {
    fn new(value: Hsla, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let none = Hsv {
            h: 0.,
            s: 0.,
            v: 0.,
        };
        let input = cx.new(|cx| TextInput::new(window, cx).text(hex(value)).max_length(9));
        let _typed = cx.subscribe_in(&input, window, Self::on_input);
        Self {
            hsv: Hsv::of(value, none),
            dragging: None,
            input,
            on_change: None,
            _typed,
        }
    }

    fn on_input(
        &mut self,
        input: &Entity<TextInput>,
        event: &TextInputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = input.read(cx).value().clone();
        let color = match event {
            // Three digits are a color too, but probably only half of one here.
            TextInputEvent::Changed if text.trim().trim_start_matches('#').len() == 6 => {
                parse_hex(&text)
            }
            TextInputEvent::Submitted => parse_hex(&text),
            TextInputEvent::Blurred => {
                let color = hex(self.hsv.color());
                input.update(cx, |input, cx| input.set_text(color, cx));
                None
            }
            _ => None,
        };
        if let Some(color) = color {
            self.hsv = Hsv::of(color, self.hsv);
            self.report(window, cx);
        }
    }

    // After the update, as the handler may draw or read this.
    fn report(&self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        if let Some(on_change) = self.on_change.clone() {
            let color = self.hsv.color();
            window.defer(cx, move |window, cx| on_change(color, window, cx));
        }
    }

    fn show(&mut self, cx: &mut Context<Self>) {
        let text = hex(self.hsv.color());
        self.input.update(cx, |input, cx| input.set_text(text, cx));
    }

    fn drag(&mut self, zone: Zone, x: f32, y: f32, window: &mut Window, cx: &mut Context<Self>) {
        let hsv = match zone {
            Zone::Pad => Hsv {
                s: x,
                v: 1. - y,
                ..self.hsv
            },
            // The end is red again, where the knob would go back to the start.
            Zone::Hue => Hsv {
                h: x.min(0.999),
                ..self.hsv
            },
        };
        if hsv != self.hsv {
            self.hsv = hsv;
            self.show(cx);
            self.report(window, cx);
        }
    }
}

#[derive(IntoElement)]
struct Panel {
    value: Hsla,
    on_change: Option<ColorHandler>,
}

impl RenderOnce for Panel {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let value = self.value;
        let picking = window.use_keyed_state("color-picker", cx, |window, cx| {
            Picking::new(value, window, cx)
        });
        picking.update(cx, |picking, cx| {
            picking.on_change = self.on_change;
            // Changed elsewhere, e.g. by a reset. A drag is ahead of what's passed in.
            if picking.dragging.is_none() && hex(picking.hsv.color()) != hex(value) {
                picking.hsv = Hsv::of(value, picking.hsv);
                picking.show(cx);
            }
        });
        let Hsv { h, s, v } = picking.read(cx).hsv;
        let input = picking.read(cx).input.clone();
        let border = cx.theme().colors.border;
        let clear = |color: Hsla| color.opacity(0.);
        let (white, black) = (gpui::white(), gpui::black());
        let hue = |h: f32| {
            Hsv {
                h: h % 1.,
                s: 1.,
                v: 1.,
            }
            .color()
        };
        let layer = || div().absolute().inset_0().rounded(px(6.));

        let pad = div()
            .relative()
            .w_full()
            .h(PAD_HEIGHT)
            .cursor_crosshair()
            .child(layer().bg(hue(h)))
            .child(layer().bg(linear_gradient(
                90.,
                linear_color_stop(white, 0.),
                linear_color_stop(clear(white), 1.),
            )))
            .child(layer().bg(linear_gradient(
                180.,
                linear_color_stop(clear(black), 0.),
                linear_color_stop(black, 1.),
            )))
            .child(
                knob(picking.read(cx).hsv.color())
                    .left(relative(s))
                    .top(relative(1. - v)),
            )
            .child(pointer(Zone::Pad, &picking));

        let strip = div()
            .relative()
            .w_full()
            .h(HUE_HEIGHT)
            .cursor_pointer()
            .child(div().size_full().flex().children((0..6).map(|sixth| {
                let at = |n: i32| hue(n as f32 / 6.);
                div()
                    .flex_1()
                    .h_full()
                    .when(sixth == 0, |this| this.rounded_l_full())
                    .when(sixth == 5, |this| this.rounded_r_full())
                    .bg(linear_gradient(
                        90.,
                        linear_color_stop(at(sixth), 0.),
                        linear_color_stop(at(sixth + 1), 1.),
                    ))
            })))
            .child(knob(hue(h)).left(relative(h)).top(relative(0.5)))
            .child(pointer(Zone::Hue, &picking));

        div()
            .w(WIDTH)
            .p(px(10.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(pad)
            .child(strip)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_none()
                            .size(px(28.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(border)
                            .bg(value),
                    )
                    .child(div().flex_1().min_w_0().child(input)),
            )
    }
}

// Centered on where it's placed.
fn knob(color: Hsla) -> gpui::Div {
    div()
        .absolute()
        .ml(-KNOB / 2.)
        .mt(-KNOB / 2.)
        .size(KNOB)
        .rounded_full()
        .bg(color)
        .border_2()
        .border_color(gpui::white())
        .shadow_sm()
}

fn pointer(zone: Zone, picking: &Entity<Picking>) -> impl IntoElement {
    let picking = picking.clone();
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds: Bounds<Pixels>, hitbox, window, _| {
            let drag = {
                let picking = picking.clone();
                move |at: gpui::Point<Pixels>, window: &mut Window, cx: &mut App| {
                    let x = ((at.x - bounds.left()) / bounds.size.width).clamp(0., 1.);
                    let y = ((at.y - bounds.top()) / bounds.size.height).clamp(0., 1.);
                    picking.update(cx, |picking, cx| picking.drag(zone, x, y, window, cx));
                }
            };
            window.on_mouse_event({
                let (picking, drag) = (picking.clone(), drag.clone());
                move |event: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble
                        && event.button == MouseButton::Left
                        && hitbox.is_hovered(window)
                    {
                        picking.update(cx, |picking, _| picking.dragging = Some(zone));
                        drag(event.position, window, cx);
                        cx.stop_propagation();
                    }
                }
            });
            // Captured, so a drag goes on over anything else in the window.
            window.on_mouse_event({
                let picking = picking.clone();
                move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture || picking.read(cx).dragging != Some(zone) {
                        return;
                    }
                    if event.pressed_button == Some(MouseButton::Left) {
                        drag(event.position, window, cx);
                        cx.stop_propagation();
                    } else {
                        picking.update(cx, |picking, _| picking.dragging = None);
                    }
                }
            });
            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture
                    && event.button == MouseButton::Left
                    && picking.read(cx).dragging == Some(zone)
                {
                    picking.update(cx, |picking, _| picking.dragging = None);
                }
            });
        },
    )
    .absolute()
    .inset_0()
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: Hsv = Hsv {
        h: 0.4,
        s: 0.5,
        v: 0.5,
    };

    #[test]
    fn colors_survive_the_round_trip() {
        for text in [
            "#ff0000", "#12ab9f", "#7aa2f7", "#fe640b", "#ffffff", "#30302f",
        ] {
            let hsv = Hsv::of(parse_hex(text).unwrap(), START);
            assert_eq!(hex(hsv.color()), text);
        }
    }

    #[test]
    fn grays_keep_the_hue() {
        let gray = Hsv::of(parse_hex("#808080").unwrap(), START);
        assert_eq!((gray.h, gray.s), (0.4, 0.));
        let black = Hsv::of(parse_hex("#000000").unwrap(), START);
        assert_eq!((black.h, black.s, black.v), (0.4, 0.5, 0.));
    }
}
