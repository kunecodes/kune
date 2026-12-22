mod zoom;

use std::{
    f32::consts::PI,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{
    AnyElement, App, AppContext, Context, CursorStyle, DevicePixels, DispatchPhase, ElementId,
    Empty, Entity, FocusHandle, Hsla, Image, ImageFormat, InteractiveElement, IntoElement,
    KeyBinding, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit,
    ParentElement, Pixels, Point, RenderImage, RenderOnce, ScrollEvent, SharedString, Size,
    StatefulInteractiveElement, Styled, StyledImage, SvgSize, Task, Transformation, Window,
    actions, black, canvas, deferred, div, ease_out_quint, hsla, img, point,
    prelude::FluentBuilder, px, radians, size, white,
};
use zoom::{Frame, View, Zoom};

use crate::{
    Icon, IconName, IconSize, Spinner, TextSize,
    animation::{Presence, inert},
    modal::FillWindow,
};

const CONTEXT: &str = "Lightbox";
// Room around the picture: the arrows at the sides, the caption and close above.
const SIDE: Pixels = px(88.);
const TOP: Pixels = px(72.);
const BOTTOM: Pixels = px(72.);
const SWITCH: Duration = Duration::from_millis(280);
const TRAVEL: Pixels = px(64.);
const CONTROL: Pixels = px(40.);
// Dark enough to be seen on a white picture zoomed in under it.
const CONTROL_FILL: Hsla = Hsla {
    h: 0.,
    s: 0.,
    l: 0.1,
    a: 0.85,
};
const ZOOM_STEP: f32 = 1.5;
const DOUBLE_CLICK_ZOOM: f32 = 2.5;
// A notch of the wheel is often three lines.
const ZOOM_PER_LINE: f32 = 0.08;
const ZOOM_PER_PIXEL: f32 = 0.005;
const PAN_LINE: Pixels = px(32.);

actions!(
    lightbox,
    [Previous, Next, Close, ZoomIn, ZoomOut, ResetZoom]
);

pub(crate) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("left", Previous, Some(CONTEXT)),
        KeyBinding::new("right", Next, Some(CONTEXT)),
        KeyBinding::new("escape", Close, Some(CONTEXT)),
        KeyBinding::new("+", ZoomIn, Some(CONTEXT)),
        KeyBinding::new("=", ZoomIn, Some(CONTEXT)),
        KeyBinding::new("-", ZoomOut, Some(CONTEXT)),
        KeyBinding::new("0", ResetZoom, Some(CONTEXT)),
    ]);
}

#[derive(Clone)]
pub struct LightboxImage {
    // `None` while it loads.
    pub image: Option<Arc<Image>>,
    pub name: SharedString,
}

type Handler = Rc<dyn Fn(&mut Window, &mut App)>;
type ChangeHandler = Rc<dyn Fn(usize, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Lightbox {
    id: ElementId,
    images: Vec<LightboxImage>,
    index: usize,
    open: bool,
    on_change: Option<ChangeHandler>,
    on_dismiss: Option<Handler>,
}

impl Lightbox {
    pub fn new(id: impl Into<ElementId>, images: Vec<LightboxImage>, index: usize) -> Self {
        Self {
            id: id.into(),
            index: index.min(images.len().saturating_sub(1)),
            images,
            open: true,
            on_change: None,
            on_dismiss: None,
        }
    }

    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    pub fn on_change(mut self, handler: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }

    pub fn on_dismiss(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_dismiss = Some(Rc::new(handler));
        self
    }
}

struct State {
    focus: FocusHandle,
    opened: bool,
    restore: Option<FocusHandle>,
    closing: bool,
    shown: usize,
    switch: Option<Switch>,
    zoom: Zoom,
    // Where the pointer took hold of the picture, and the picture's offset then.
    drag: Option<(Point<Pixels>, Point<Pixels>)>,
    sharp: Option<(Raster, Arc<RenderImage>)>,
    // The last one asked for. Kept once done, so one that can't be drawn isn't tried again.
    sharpening: Option<(Raster, Task<()>)>,
}

#[derive(Clone, Copy)]
struct Switch {
    from: usize,
    left: View,
    // 1 when the new picture comes from the right.
    dir: f32,
    since: Instant,
}

// An SVG by its image's ID, and how many times bigger than its decoded picture it's drawn.
type Raster = (u64, f32);

impl State {
    fn zoom_by(&mut self, by: f32, at: Point<Pixels>, frame: Frame, cx: &mut Context<Self>) {
        self.glide(frame.zoom(self.zoom.target(), by, at), cx);
    }

    fn glide(&mut self, to: View, cx: &mut Context<Self>) {
        self.drag = None;
        if cx.reduce_motion() {
            self.zoom.jump(to);
        } else {
            self.zoom.glide(to, Instant::now());
        }
        cx.notify();
    }

    fn jump(&mut self, to: View, cx: &mut Context<Self>) {
        self.zoom.jump(to);
        cx.notify();
    }

    fn scrolled(&mut self, event: &ScrollEvent, frame: Frame, cx: &mut Context<Self>) {
        let precise = event.delta.precise();
        let modifiers = event.modifiers;
        // Two fingers on a trackpad move it, as pinching zooms there.
        if modifiers.shift || precise && !modifiers.secondary(cx) {
            let to = frame.pan(self.zoom.target(), event.delta.pixel_delta(PAN_LINE));
            if precise {
                self.jump(to, cx);
            } else {
                self.glide(to, cx);
            }
            return;
        }
        let delta = f32::from(event.delta.pixel_delta(px(1.)).y);
        if precise {
            let by = (delta * ZOOM_PER_PIXEL).exp();
            self.jump(frame.zoom(self.zoom.target(), by, event.position), cx);
        } else {
            let by = (delta.clamp(-5., 5.) * ZOOM_PER_LINE).exp();
            self.zoom_by(by, event.position, frame, cx);
        }
    }

    fn pressed(&mut self, event: &MouseDownEvent, frame: Frame, cx: &mut Context<Self>) {
        let view = frame.clamp(self.zoom.at(Instant::now()));
        if event.click_count == 2 {
            if view.zoom != 1. {
                self.glide(View::default(), cx);
            } else {
                self.zoom_by(DOUBLE_CLICK_ZOOM, event.position, frame, cx);
            }
        } else if view.zoom > 1. {
            self.drag = Some((event.position, view.offset));
            self.jump(view, cx);
        }
    }

    fn dragged(&mut self, to: Point<Pixels>, frame: Frame, cx: &mut Context<Self>) {
        if let Some((from, offset)) = self.drag {
            let zoom = self.zoom.target().zoom;
            let offset = offset + (to - from);
            self.jump(frame.clamp(View { zoom, offset }), cx);
        }
    }

    // A decoded SVG has a fixed number of pixels: zoomed in, it's drawn again with more.
    fn sharpened(
        &mut self,
        image: &Arc<Image>,
        natural: Size<f32>,
        needed: f32,
        cx: &mut Context<Self>,
    ) -> Option<Arc<RenderImage>> {
        let scale = zoom::raster_scale(natural, needed);
        if image.format() != ImageFormat::Svg || scale == 1. {
            return None;
        }
        let wanted = (image.id(), scale);
        let sharp = (self.sharp.as_ref()).filter(|((id, _), _)| *id == image.id());
        let ready = sharp.is_some_and(|(raster, _)| *raster == wanted);
        let asked = (self.sharpening.as_ref()).is_some_and(|(raster, _)| *raster == wanted);
        let shown = sharp.map(|(_, picture)| picture.clone());
        if !ready && !asked {
            let (image, renderer) = (image.clone(), cx.svg_renderer());
            let size = natural.map(|side| DevicePixels((side * scale).round() as i32));
            let drawing = cx.background_spawn(async move {
                let svg = renderer.parse_svg(image.bytes())?;
                renderer.render_parsed(&svg, SvgSize::Size(size))
            });
            let task = cx.spawn(async move |this, cx| {
                if let Ok(picture) = drawing.await {
                    this.update(cx, |this, cx| {
                        this.sharp = Some((wanted, picture));
                        cx.notify();
                    })
                    .ok();
                }
            });
            self.sharpening = Some((wanted, task));
        }
        shown
    }
}

impl RenderOnce for Lightbox {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let presence = window.use_keyed_state(
            ElementId::NamedChild(Arc::new(self.id.clone()), "presence".into()),
            cx,
            |_, _| Presence::default(),
        );
        let open = self.open && !self.images.is_empty();
        let shown = presence.update(cx, |presence, cx| presence.step(open, window, cx));
        if (shown == 0. && !open) || self.images.is_empty() {
            return Empty.into_any_element();
        }

        let index = self.index;
        let state = window.use_keyed_state(self.id.clone(), cx, |window, cx| State {
            focus: cx.focus_handle(),
            opened: false,
            restore: window.focused(cx),
            closing: false,
            shown: index,
            switch: None,
            zoom: Zoom::default(),
            drag: None,
            sharp: None,
            sharpening: None,
        });
        let now = Instant::now();
        let reduce_motion = cx.reduce_motion();
        let (focus, switch) = state.update(cx, |state, cx| {
            if open {
                if state.closing {
                    state.opened = false;
                    state.restore = window.focused(cx);
                    state.shown = index;
                    state.switch = None;
                    state.zoom = Zoom::default();
                }
                if !state.opened || !state.focus.contains_focused(window, cx) {
                    state.opened = true;
                    window.focus(&state.focus, cx);
                }
            } else if !state.closing
                && let Some(restore) = state.restore.take()
            {
                window.focus(&restore, cx);
            }
            state.closing = !open;
            if !open {
                state.drag = None;
            }

            if index != state.shown {
                let from = state.shown;
                let dir = if index > from { 1. } else { -1. };
                state.switch = (!reduce_motion).then_some(Switch {
                    from,
                    left: state.zoom.at(now),
                    dir,
                    since: now,
                });
                state.shown = index;
                state.zoom = Zoom::default();
                state.drag = None;
            }
            let switch = state.switch.and_then(|switch| {
                let t = now.duration_since(switch.since).as_secs_f32() / SWITCH.as_secs_f32();
                (t < 1.).then(|| (switch, ease_out_quint()(t)))
            });
            if switch.is_none() {
                state.switch = None;
            } else {
                window.request_animation_frame();
            }
            (state.focus.clone(), switch)
        });

        let viewport = window.viewport_size();
        let area = size(
            (viewport.width - SIDE * 2.).max(px(1.)),
            (viewport.height - TOP - BOTTOM).max(px(1.)),
        );
        let opening = 0.96 + 0.04 * shown;
        let dismiss = self.on_dismiss.clone();

        let current = &self.images[index];
        let natural = natural_size(current, window, cx);
        let frame = natural.map(|natural| Frame::new(viewport, area, natural));
        let scale_factor = window.scale_factor();
        let (view, dragging, sharp) = state.update(cx, |state, cx| {
            let (Some(frame), Some(natural), Some(image)) = (frame, natural, &current.image) else {
                return (View::default(), false, None);
            };
            if state.zoom.moving(now) {
                window.request_animation_frame();
            }
            let shown = frame.fitted.width / px(natural.width) * state.zoom.target().zoom;
            let sharp = state.sharpened(image, natural, shown * scale_factor, cx);
            let view = frame.clamp(state.zoom.at(now));
            (view, state.drag.is_some(), sharp)
        });
        let zoomed = view.zoom > 1.;
        let on_state = |handler: fn(&mut State, Frame, &mut Context<State>)| {
            let state = state.clone();
            move |cx: &mut App| {
                if let Some(frame) = frame {
                    state.update(cx, |state, cx| handler(state, frame, cx));
                }
            }
        };

        let mut layers = Vec::new();
        if let Some((
            Switch {
                from, left, dir, ..
            },
            e,
        )) = switch
            && let Some(leaving) = self.images.get(from)
        {
            let frame = natural_size(leaving, window, cx)
                .map(|natural| Frame::new(viewport, area, natural));
            let left = frame.map_or(left, |frame| frame.clamp(left));
            let picture = picture(leaving, frame, left.zoom * (1. - 0.03 * e), None);
            let offset = left.offset + point(-dir * TRAVEL * e, px(0.));
            layers.push(layer(picture, offset, (1. - e * 1.6).max(0.)));
        }
        let (travel, fade) = match switch {
            Some((Switch { dir, .. }, e)) => (dir * TRAVEL * (1. - e), e),
            None => (px(0.), 1.),
        };
        let scale = view.zoom * opening * (0.97 + 0.03 * fade);
        let picture = div()
            .id("lightbox-picture")
            .debug_selector(|| "lightbox-picture".into())
            .flex_none()
            .when(zoomed, |this| {
                this.cursor(match dragging {
                    true => CursorStyle::ClosedHand,
                    false => CursorStyle::OpenHand,
                })
            })
            .on_mouse_down(MouseButton::Left, {
                let state = state.clone();
                move |event, _, cx| {
                    cx.stop_propagation();
                    if let Some(frame) = frame {
                        state.update(cx, |state, cx| state.pressed(event, frame, cx));
                    }
                }
            })
            .child(picture(current, frame, scale, sharp));
        layers.push(layer(picture, view.offset + point(travel, px(0.)), fade));

        let count = self.images.len();
        let step = |delta: isize| {
            let target = index as isize + delta;
            (0..count as isize)
                .contains(&target)
                .then_some(target as usize)
        };
        let previous = step(-1);
        let next = step(1);
        let change = self.on_change.clone();
        let go = move |target: Option<usize>| {
            let change = change.clone();
            move |window: &mut Window, cx: &mut App| {
                if let (Some(target), Some(change)) = (target, &change) {
                    change(target, window, cx);
                }
            }
        };

        let caption = div()
            .min_w_0()
            .px(px(10.))
            .py(px(4.))
            .rounded(px(8.))
            .when(zoomed, |this| this.bg(CONTROL_FILL))
            .flex()
            .flex_col()
            .items_end()
            .gap(px(2.))
            .child(
                div()
                    .max_w_full()
                    .truncate()
                    .text_size(TextSize::Small.px())
                    .text_color(white().opacity(0.92))
                    .child(current.name.clone()),
            )
            .when(count > 1, |this| {
                this.child(
                    div()
                        .text_size(TextSize::XSmall.px())
                        .text_color(white().opacity(0.55))
                        .child(format!("{} of {count}", index + 1)),
                )
            });

        let zoom_in = on_state(|state, frame, cx| {
            state.zoom_by(ZOOM_STEP, frame.center, frame, cx);
        });
        let zoom_out = on_state(|state, frame, cx| {
            state.zoom_by(1. / ZOOM_STEP, frame.center, frame, cx);
        });
        let reset = on_state(|state, _, cx| state.glide(View::default(), cx));
        let controls = frame.is_some().then(|| {
            let (zoom_in, zoom_out, reset) = (zoom_in.clone(), zoom_out.clone(), reset.clone());
            div()
                .absolute()
                .bottom(px(16.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .gap(px(8.))
                .child(round_button(
                    "lightbox-zoom-out",
                    IconName::Minus,
                    0.,
                    move |_, cx| zoom_out(cx),
                ))
                .child(
                    control("lightbox-zoom-reset", move |_, cx| reset(cx))
                        .w(px(72.))
                        .text_size(TextSize::Small.px())
                        .text_color(white().opacity(0.92))
                        .child(format!("{}%", (view.zoom * 100.).round())),
                )
                .child(round_button(
                    "lightbox-zoom-in",
                    IconName::Plus,
                    0.,
                    move |_, cx| zoom_in(cx),
                ))
        });

        let backdrop = div()
            .id(self.id.clone())
            .key_context(CONTEXT)
            .track_focus(&focus)
            .relative()
            .size_full()
            .occlude()
            .bg(black().opacity(0.88 * shown))
            .when_some(dismiss.clone(), |this, dismiss| {
                let on_close = dismiss.clone();
                this.on_mouse_down(MouseButton::Left, move |_, window, cx| dismiss(window, cx))
                    .on_action(move |_: &Close, window, cx| on_close(window, cx))
            })
            .on_action({
                let go = go(previous);
                move |_: &Previous, window, cx| go(window, cx)
            })
            .on_action({
                let go = go(next);
                move |_: &Next, window, cx| go(window, cx)
            })
            .on_action({
                let zoom_in = zoom_in.clone();
                move |_: &ZoomIn, _, cx| zoom_in(cx)
            })
            .on_action({
                let zoom_out = zoom_out.clone();
                move |_: &ZoomOut, _, cx| zoom_out(cx)
            })
            .on_action({
                let reset = reset.clone();
                move |_: &ResetZoom, _, cx| reset(cx)
            })
            .when_some(frame, |this, frame| {
                let (scrolled, pinched) = (state.clone(), state.clone());
                this.on_scroll(move |event, _, cx| {
                    scrolled.update(cx, |state, cx| state.scrolled(event, frame, cx));
                    cx.stop_propagation();
                })
                .on_pinch(move |event, _, cx| {
                    pinched.update(cx, |state, cx| {
                        let by = (1. + event.delta).max(0.1);
                        state.jump(frame.zoom(state.zoom.target(), by, event.position), cx);
                    });
                    cx.stop_propagation();
                })
            })
            .child(
                div()
                    .size_full()
                    .opacity(shown)
                    .children(layers)
                    .children(dragging.then(|| drag_listener(&state, frame)))
                    .child(
                        div()
                            .absolute()
                            .top(px(16.))
                            .right(px(16.))
                            .left(SIDE)
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(px(2.))
                            .child(caption)
                            .when_some(dismiss, |this, dismiss| {
                                this.child(
                                    round_button(
                                        "lightbox-close",
                                        IconName::WindowClose,
                                        0.,
                                        move |w, cx| dismiss(w, cx),
                                    )
                                    .flex_none(),
                                )
                            }),
                    )
                    .when(previous.is_some(), |this| {
                        this.child(arrow("lightbox-previous", PI, go(previous)).left(px(24.)))
                    })
                    .when(next.is_some(), |this| {
                        this.child(arrow("lightbox-next", 0., go(next)).right(px(24.)))
                    })
                    .children(controls),
            );

        deferred(inert(FillWindow(backdrop.into_any_element()), !open))
            .with_priority(2)
            .into_any_element()
    }
}

// In the capture phase, so a drag goes on over anything else in the window.
fn drag_listener(state: &Entity<State>, frame: Option<Frame>) -> impl IntoElement {
    let state = state.clone();
    canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            window.on_mouse_event({
                let state = state.clone();
                move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    state.update(cx, |state, cx| match frame {
                        Some(frame) if event.pressed_button == Some(MouseButton::Left) => {
                            state.dragged(event.position, frame, cx);
                        }
                        _ => {
                            state.drag = None;
                            cx.notify();
                        }
                    });
                }
            });
            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                    state.update(cx, |state, cx| {
                        state.drag = None;
                        cx.notify();
                    });
                }
            });
        },
    )
    .absolute()
}

// Centred in the space between the controls, moved by `offset`.
fn layer(picture: impl IntoElement, offset: Point<Pixels>, opacity: f32) -> AnyElement {
    div()
        .absolute()
        .top(TOP + offset.y)
        .bottom(BOTTOM - offset.y)
        .left(SIDE + offset.x)
        .right(SIDE - offset.x)
        .flex()
        .items_center()
        .justify_center()
        .opacity(opacity)
        .child(picture)
        .into_any_element()
}

// `None` until it's decoded.
fn natural_size(image: &LightboxImage, window: &mut Window, cx: &mut App) -> Option<Size<f32>> {
    let decoded = image.image.clone()?.use_render_image(window, cx)?;
    Some(decoded.size(0).map(|side| side.0.max(1) as f32))
}

// A spinner without a `frame`.
fn picture(
    image: &LightboxImage,
    frame: Option<Frame>,
    scale: f32,
    sharp: Option<Arc<RenderImage>>,
) -> AnyElement {
    let (Some(image), Some(frame)) = (image.image.clone(), frame) else {
        return Spinner::new().size(IconSize::Large).into_any_element();
    };
    let svg = image.format() == ImageFormat::Svg;
    let picture = match sharp {
        Some(sharp) => img(sharp),
        None => img(image),
    };
    div()
        .flex_none()
        .w(frame.fitted.width * scale)
        .h(frame.fitted.height * scale)
        .rounded(px(8.))
        .shadow_lg()
        // An SVG is mostly drawn for a white page; on the dark backdrop its lines would vanish.
        .when(svg, |this| this.bg(white()))
        .child(
            picture
                .size_full()
                .rounded(px(8.))
                .object_fit(ObjectFit::Contain),
        )
        .into_any_element()
}

// Vertically centred at the window's edge; the column around it takes no clicks.
fn arrow(id: &'static str, turn: f32, go: impl Fn(&mut Window, &mut App) + 'static) -> gpui::Div {
    div()
        .absolute()
        .top_0()
        .bottom_0()
        .flex()
        .items_center()
        .child(round_button(id, IconName::ChevronRight, turn, go))
}

fn round_button(
    id: &'static str,
    icon: IconName,
    turn: f32,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    control(id, on_click).w(CONTROL).child(
        Icon::new(icon)
            .icon_size(IconSize::Medium)
            .text_color(white())
            .transform(Transformation::rotate(radians(turn))),
    )
}

fn control(
    id: &'static str,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .h(CONTROL)
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(CONTROL_FILL)
        .hover(|style| style.bg(hsla(0., 0., 0.18, 0.9)))
        .active(|style| style.bg(hsla(0., 0., 0.24, 0.9)))
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, window, cx| on_click(window, cx))
}

#[cfg(test)]
mod tests {
    use gpui::{
        Bounds, Modifiers, PinchEvent, Render, ScrollDelta, TestAppContext, VisualTestContext,
    };

    use super::*;

    struct Viewer {
        images: Vec<LightboxImage>,
        index: usize,
        open: bool,
    }

    impl Render for Viewer {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let (this, dismissed) = (cx.entity(), cx.entity());
            Lightbox::new("viewer", self.images.clone(), self.index)
                .open(self.open)
                .on_change(move |index, _, cx| {
                    this.update(cx, |this, cx| {
                        this.index = index;
                        cx.notify();
                    });
                })
                .on_dismiss(move |_, cx| {
                    dismissed.update(cx, |this, cx| {
                        this.open = false;
                        cx.notify();
                    });
                })
        }
    }

    // Two SVGs that fill the 824 by 656 between the controls, up to their 800 by 600.
    fn viewer(cx: &mut TestAppContext) -> (Entity<Viewer>, &mut VisualTestContext) {
        cx.update(|cx| {
            cx.set_global(theme::Theme::dark());
            cx.set_reduce_motion(true);
            bind_keys(cx);
        });
        let images = ["red", "blue"].map(|fill| {
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="300">
                <rect width="400" height="300" fill="{fill}"/></svg>"#
            );
            LightboxImage {
                image: Some(Arc::new(Image::from_bytes(
                    ImageFormat::Svg,
                    svg.into_bytes(),
                ))),
                name: fill.into(),
            }
        });
        let (view, cx) = cx.add_window_view(move |_, _| Viewer {
            images: images.into(),
            index: 0,
            open: true,
        });
        cx.simulate_resize(size(px(1000.), px(800.)));
        cx.run_until_parked();
        (view, cx)
    }

    #[track_caller]
    fn assert_shown(cx: &mut VisualTestContext, x: f32, y: f32, width: f32, height: f32) {
        cx.run_until_parked();
        let shown = cx.debug_bounds("lightbox-picture").unwrap();
        let expected = Bounds::new(point(px(x), px(y)), size(px(width), px(height)));
        let off = |a: Pixels, b: Pixels| (a - b).abs() > px(1.);
        assert!(
            !off(shown.origin.x, expected.origin.x)
                && !off(shown.origin.y, expected.origin.y)
                && !off(shown.size.width, expected.size.width)
                && !off(shown.size.height, expected.size.height),
            "{shown:?} isn't {expected:?}"
        );
    }

    fn at(x: f32, y: f32) -> Point<Pixels> {
        point(px(x), px(y))
    }

    #[gpui::test]
    fn the_wheel_and_pinching_zoom_at_the_pointer(cx: &mut TestAppContext) {
        let (_, cx) = viewer(cx);
        assert_shown(cx, 100., 100., 800., 600.);

        let scroll = |position, delta| ScrollEvent {
            position,
            delta,
            ..Default::default()
        };
        // The picture's corner, which stays under the pointer.
        let lines = |y: f32| ScrollDelta::Lines(point(0., y));
        cx.simulate_event(scroll(at(100., 100.), lines(3.)));
        let by = (3f32 * ZOOM_PER_LINE).exp();
        // As far as its edge may go: to that of the space it has.
        assert_shown(cx, 88., 72., 800. * by, 600. * by);
        cx.simulate_event(scroll(at(100., 100.), lines(-3.)));
        assert_shown(cx, 100., 100., 800., 600.);

        cx.simulate_event(PinchEvent {
            position: at(500., 400.),
            delta: 1.,
            ..Default::default()
        });
        assert_shown(cx, -300., -200., 1600., 1200.);
        let fingers = ScrollDelta::Pixels(at(-50., 30.));
        cx.simulate_event(scroll(at(500., 400.), fingers));
        assert_shown(cx, -350., -170., 1600., 1200.);
    }

    #[gpui::test]
    fn a_zoomed_picture_can_be_dragged(cx: &mut TestAppContext) {
        let (view, cx) = viewer(cx);
        let (left, none) = (MouseButton::Left, Modifiers::default());
        let drag = |cx: &mut VisualTestContext, from, to| {
            cx.simulate_mouse_down(from, left, none);
            cx.simulate_mouse_move(to, left, none);
            cx.simulate_mouse_up(to, left, none);
            cx.simulate_mouse_move(from, None, none);
        };
        drag(cx, at(500., 400.), at(600., 400.));
        assert_shown(cx, 100., 100., 800., 600.);

        let twice = |cx: &mut VisualTestContext| {
            cx.simulate_event(MouseDownEvent {
                button: left,
                position: at(500., 400.),
                modifiers: none,
                click_count: 2,
                first_mouse: false,
            });
            cx.simulate_mouse_up(at(500., 400.), left, none);
        };
        twice(cx);
        assert_shown(cx, -500., -350., 2000., 1500.);
        drag(cx, at(500., 400.), at(600., 350.));
        assert_shown(cx, -400., -400., 2000., 1500.);
        drag(cx, at(200., 200.), at(990., 790.));
        assert_shown(cx, 88., 72., 2000., 1500.);
        twice(cx);
        assert_shown(cx, 100., 100., 800., 600.);
        assert!(view.read_with(cx, |view, _| view.open));
    }

    #[gpui::test]
    fn keys_and_buttons_zoom_and_another_picture_starts_fitted(cx: &mut TestAppContext) {
        let (view, cx) = viewer(cx);
        cx.simulate_keystrokes("+");
        assert_shown(cx, -100., -50., 1200., 900.);
        cx.simulate_keystrokes("-");
        assert_shown(cx, 100., 100., 800., 600.);
        cx.simulate_keystrokes("-");
        assert_shown(cx, 233.3, 200., 533.3, 400.);
        cx.simulate_keystrokes("+");
        assert_shown(cx, 100., 100., 800., 600.);

        let press = |cx: &mut VisualTestContext, button| {
            let button = cx.debug_bounds(button).unwrap().center();
            cx.simulate_click(button, Modifiers::default());
        };
        press(cx, "lightbox-zoom-in");
        press(cx, "lightbox-zoom-in");
        assert_shown(cx, -400., -275., 1800., 1350.);
        press(cx, "lightbox-zoom-out");
        assert_shown(cx, -100., -50., 1200., 900.);
        press(cx, "lightbox-zoom-reset");
        assert_shown(cx, 100., 100., 800., 600.);

        cx.simulate_keystrokes("= right");
        assert_eq!(view.read_with(cx, |view, _| view.index), 1);
        assert_shown(cx, 100., 100., 800., 600.);
        cx.simulate_keystrokes("+ 0");
        assert_shown(cx, 100., 100., 800., 600.);
        cx.simulate_keystrokes("+ escape");
        assert!(!view.read_with(cx, |view, _| view.open));
    }

    #[gpui::test]
    fn a_zoomed_svg_is_drawn_again_with_more_pixels(cx: &mut TestAppContext) {
        let (view, cx) = viewer(cx);
        let image = view.read_with(cx, |view, _| view.images[0].image.clone().unwrap());
        let state = cx.new(|cx| State {
            focus: cx.focus_handle(),
            opened: true,
            restore: None,
            closing: false,
            shown: 0,
            switch: None,
            zoom: Zoom::default(),
            drag: None,
            sharp: None,
            sharpening: None,
        });
        let natural = size(800., 600.);
        let mut sharpened = |needed| {
            let picture =
                state.update(cx, |state, cx| state.sharpened(&image, natural, needed, cx));
            cx.run_until_parked();
            picture.map(|picture| picture.size(0).width.0)
        };
        assert_eq!(sharpened(1.), None);
        assert_eq!(sharpened(3.), None, "not drawn yet");
        assert_eq!(sharpened(3.), Some(3200));
        assert_eq!(sharpened(1.5), Some(3200), "until the smaller one is drawn");
        assert_eq!(sharpened(1.5), Some(1600));
        assert_eq!(sharpened(1.), None);
    }
}
