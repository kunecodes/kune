use std::{
    f32::consts::PI,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{
    AnyElement, App, ElementId, Empty, FocusHandle, Image, ImageFormat, InteractiveElement,
    IntoElement, KeyBinding, MouseButton, ObjectFit, ParentElement, Pixels, RenderOnce,
    SharedString, StatefulInteractiveElement, Styled, StyledImage, Transformation, Window, actions,
    black, deferred, div, ease_out_quint, img, prelude::FluentBuilder, px, radians, size, white,
};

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

actions!(lightbox, [Previous, Next, Close]);

pub(crate) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("left", Previous, Some(CONTEXT)),
        KeyBinding::new("right", Next, Some(CONTEXT)),
        KeyBinding::new("escape", Close, Some(CONTEXT)),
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
    // The picture being left, which way the new one comes from (1 from the right), and when.
    switch: Option<(usize, f32, Instant)>,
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

            if index != state.shown {
                let from = state.shown;
                let dir = if index > from { 1. } else { -1. };
                state.switch = (!reduce_motion).then_some((from, dir, now));
                state.shown = index;
            }
            let switch = state.switch.and_then(|(from, dir, since)| {
                let t = now.duration_since(since).as_secs_f32() / SWITCH.as_secs_f32();
                (t < 1.).then(|| (from, dir, ease_out_quint()(t)))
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

        let mut layers = Vec::new();
        if let Some((from, dir, e)) = switch
            && let Some(leaving) = self.images.get(from)
        {
            let picture = picture(leaving, area, 1. - 0.03 * e, window, cx);
            layers.push(layer(picture, -dir * TRAVEL * e, (1. - e * 1.6).max(0.)));
        }
        let (offset, fade) = match switch {
            Some((_, dir, e)) => (dir * TRAVEL * (1. - e), e),
            None => (px(0.), 1.),
        };
        let current = &self.images[index];
        let picture = div()
            .id("lightbox-picture")
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(picture(
                current,
                area,
                opening * (0.97 + 0.03 * fade),
                window,
                cx,
            ));
        layers.push(layer(picture, offset, fade));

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
            .child(
                div()
                    .size_full()
                    .opacity(shown)
                    .children(layers)
                    .child(
                        div()
                            .absolute()
                            .top(px(16.))
                            .right(px(16.))
                            .left(SIDE)
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(px(12.))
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
                    }),
            );

        deferred(inert(FillWindow(backdrop.into_any_element()), !open))
            .with_priority(2)
            .into_any_element()
    }
}

// Centred in the space between the controls, moved `offset` sideways.
fn layer(picture: impl IntoElement, offset: Pixels, opacity: f32) -> AnyElement {
    div()
        .absolute()
        .top(TOP)
        .bottom(BOTTOM)
        .left(SIDE + offset)
        .right(SIDE - offset)
        .flex()
        .items_center()
        .justify_center()
        .opacity(opacity)
        .child(picture)
        .into_any_element()
}

// As big as fits, never past its own size; a spinner until it's decoded.
fn picture(
    image: &LightboxImage,
    area: gpui::Size<Pixels>,
    scale: f32,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let decoded = (image.image.clone()).and_then(|image| image.use_render_image(window, cx));
    let (Some(image), Some(decoded)) = (image.image.clone(), decoded) else {
        return Spinner::new().size(IconSize::Large).into_any_element();
    };
    let natural = decoded.size(0);
    let (width, height) = (
        natural.width.0.max(1) as f32,
        natural.height.0.max(1) as f32,
    );
    let fit = (area.width / px(width))
        .min(area.height / px(height))
        .min(1.)
        * scale;
    div()
        .w(px(width * fit))
        .h(px(height * fit))
        .rounded(px(8.))
        .shadow_lg()
        // An SVG is mostly drawn for a white page; on the dark backdrop its lines would vanish.
        .when(image.format() == ImageFormat::Svg, |this| this.bg(white()))
        .child(
            img(image)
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
    div()
        .id(id)
        .size(CONTROL)
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(white().opacity(0.08))
        .hover(|style| style.bg(white().opacity(0.16)))
        .active(|style| style.bg(white().opacity(0.22)))
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, window, cx| on_click(window, cx))
        .child(
            Icon::new(icon)
                .icon_size(IconSize::Medium)
                .text_color(white())
                .transform(Transformation::rotate(radians(turn))),
        )
}
