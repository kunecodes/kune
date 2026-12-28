use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    Action, Animation, AnimationExt, App, Bounds, ClickEvent, ElementId, Hsla, InteractiveElement,
    IntoElement, MouseButton, MouseDownEvent, MouseUpEvent, ParentElement, Pixels, Point,
    SharedString, StatefulInteractiveElement, Styled, Window, canvas, div, ease_out_quint, fill,
    point, prelude::FluentBuilder, px, size,
};
use settings::{SendKey, Settings};
use theme::ActiveTheme;
use ui::{
    FrameClock, GlidePlace, Icon, IconName, IconSize, Side, Spinner, TextInput, Tooltip,
    TooltipExt, ease_out_cubic, keys_text,
};

use voice::{BARS, Levels};

use crate::AddFirstProject;

pub(crate) const ROW: Pixels = px(32.);
pub(crate) const CONTROL: Pixels = px(28.);
pub(crate) const GAP: Pixels = px(4.);
pub(crate) const PADDING: Pixels = px(6.);
pub(crate) const FIELD_PADDING: Pixels = px(6.);
// Added around the field on one row, so its text sits a little off the paperclip.
pub(crate) const ROW_FIELD_INSET: Pixels = px(2.);
const FIELD_MIN: Pixels = px(128.);
pub(crate) const RADIUS_ROW: Pixels = px(23.);
const RADIUS_TALL: f32 = 14.;
// Deep enough for the shelf's sides to run behind the composer's corners at any radius.
pub(crate) const SHELF_TUCK: Pixels = RADIUS_ROW;
const MORPH: Duration = Duration::from_millis(200);
pub(crate) const SEND_GAP: Pixels = px(4.);
const MIC_GAP: Pixels = px(6.);
pub(crate) const TAKEOVER: Duration = Duration::from_millis(260);
const BAR: Pixels = px(2.);
const BAR_HEIGHT: Pixels = px(16.);
const BAR_PADDING: Pixels = px(5.);
// A bar's height without any sound, of its height with the most.
const BAR_MIN: f32 = 0.14;
const BAR_FPS: f32 = 30.;
// The timeline fades in once the composer sliding down over it is nearly there.
const TIMELINE_DELAY: Duration = Duration::from_millis(160);
const TIMELINE_FADE: Duration = Duration::from_millis(220);

// Where the composer was last drawn. A window's views share one, so it slides from one's to
// the next's.
#[derive(Clone, Default)]
pub struct ComposerPlace {
    pub(crate) glide: GlidePlace,
    // On the start screen rather than under the timeline.
    centered: Rc<Cell<Option<bool>>>,
    timeline: Rc<RefCell<Fade>>,
}

#[derive(Default)]
struct Fade {
    clock: FrameClock,
    since: Option<Duration>,
}

impl ComposerPlace {
    // For when something without a composer shows: the next one is just there.
    pub fn clear(&self) {
        self.glide.clear();
        self.centered.set(None);
        self.timeline.borrow_mut().since = None;
    }

    // Whether it changes places. Until the first thread has loaded it has none.
    pub(crate) fn go(&self, centered: bool, loading: bool) -> bool {
        if loading && self.centered.get().is_none() {
            return false;
        }
        let moved = (self.centered.replace(Some(centered))).is_some_and(|was| was != centered);
        if moved {
            let mut fade = self.timeline.borrow_mut();
            let now = fade.clock.tick();
            fade.since = (!centered).then_some(now);
        }
        moved
    }

    // Draws again until it's all there.
    pub(crate) fn timeline_opacity(&self, window: &mut Window, cx: &App) -> f32 {
        let mut fade = self.timeline.borrow_mut();
        let Some(since) = fade.since else {
            return 1.;
        };
        let shown = (fade.clock.tick() - since).saturating_sub(TIMELINE_DELAY);
        let t = shown.as_secs_f32() / TIMELINE_FADE.as_secs_f32();
        if t >= 1. || cx.reduce_motion() {
            fade.since = None;
            return 1.;
        }
        window.request_animation_frame();
        ease_out_cubic(t)
    }
}

#[derive(Default)]
pub(crate) struct Shape {
    tall: bool,
    // Where the last frame drew everything, which a change of shape starts from.
    shown: Option<Look>,
    morph: Option<(Instant, Look)>,
    deck: Rc<Cell<Pixels>>,
    controls: Rc<Cell<Pixels>>,
    // The attachments' height above the field; zero without any.
    strip: Rc<Cell<Pixels>>,
}

#[derive(Clone, Copy)]
struct Look {
    radius: Pixels,
    height: Pixels,
    // The field's top-left, from the deck's bottom-left.
    field: Point<Pixels>,
}

impl Look {
    fn lerp(self, to: Look, t: f32) -> Look {
        let mix = |a: Pixels, b: Pixels| a + (b - a) * t;
        Look {
            radius: mix(self.radius, to.radius),
            height: mix(self.height, to.height),
            field: point(mix(self.field.x, to.field.x), mix(self.field.y, to.field.y)),
        }
    }
}

pub(crate) struct Frame {
    pub tall: bool,
    pub radius: Pixels,
    pub control_radius: Pixels,
    // Set while the shape changes: the deck shows through a window this tall, anchored at
    // its bottom, so the toolbar row stays put while the top grows or shrinks.
    pub height: Option<Pixels>,
    // Draws the field this far from where the new shape lays it out.
    pub field_offset: Point<Pixels>,
}

impl Shape {
    // With attachments the field always goes full width, under them.
    pub(crate) fn frame(
        &mut self,
        input: &TextInput,
        attachments: bool,
        window: &mut Window,
        cx: &App,
    ) -> Frame {
        if !attachments {
            self.strip.set(px(0.));
        }
        let tall = attachments || self.wants_tall(input.line_width(window));
        let now = Instant::now();
        if tall != self.tall {
            self.tall = tall;
            self.morph = self.shown.map(|shown| (now, shown));
        }
        let target = self.look(input, window);
        let look = match self.morph {
            Some((since, from)) if !cx.reduce_motion() => {
                let t = now.duration_since(since).as_secs_f32() / MORPH.as_secs_f32();
                if t < 1. {
                    window.request_animation_frame();
                    Some(from.lerp(target, ease_out_quint()(t)))
                } else {
                    None
                }
            }
            _ => None,
        };
        if look.is_none() {
            self.morph = None;
        }
        let shown = look.unwrap_or(target);
        self.shown = Some(shown);
        // Concentric with the box: its radius less the padding and border.
        let control_radius = (shown.radius - PADDING - px(1.)).min(CONTROL / 2.);
        Frame {
            tall: self.tall,
            radius: shown.radius,
            control_radius,
            height: look.map(|look| look.height),
            field_offset: shown.field - target.field,
        }
    }

    // Worked out rather than measured: the new shape isn't laid out yet on the frame it
    // starts, and that frame has to draw the field where the old one had it.
    fn look(&self, input: &TextInput, window: &mut Window) -> Look {
        if self.tall {
            let below = input.height_at(self.deck.get(), window) + GAP + ROW;
            let strip = self.strip.get();
            let above = if strip > px(0.) { strip + GAP } else { px(0.) };
            Look {
                radius: px(RADIUS_TALL),
                height: above + below,
                field: point(px(0.), -below),
            }
        } else {
            Look {
                radius: RADIUS_ROW,
                height: ROW,
                field: point(CONTROL + GAP + ROW_FIELD_INSET, -ROW),
            }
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

    pub(crate) fn measure_deck(&self) -> impl IntoElement {
        measure(self.deck.clone())
    }

    pub(crate) fn measure_controls(&self) -> impl IntoElement {
        measure(self.controls.clone())
    }

    pub(crate) fn measure_strip(&self) -> impl IntoElement {
        measure_by(self.strip.clone(), |bounds| bounds.size.height)
    }
}

// Records the parent's width; a change draws again so the shape can follow.
fn measure(width: Rc<Cell<Pixels>>) -> impl IntoElement {
    measure_by(width, |bounds| bounds.size.width)
}

pub(crate) fn measure_by(
    value: Rc<Cell<Pixels>>,
    of: impl Fn(Bounds<Pixels>) -> Pixels + 'static,
) -> impl IntoElement {
    canvas(
        move |bounds, window, _| {
            let measured = of(bounds);
            if value.replace(measured) != measured {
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

pub(crate) fn attach_button(
    radius: Pixels,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> impl IntoElement {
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
            .on_click(on_click)
            .with_tooltip(Tooltip::new("Attach files").side(Side::Top)),
    )
}

pub(crate) enum SendMode {
    Send {
        enabled: bool,
        sending: bool,
        label: &'static str,
    },
    // With why.
    Blocked(&'static str),
    Stop {
        keys: Option<SharedString>,
    },
}

// In the project picker's place, looking like its chip.
pub(crate) fn add_project(cx: &App) -> impl IntoElement + use<> {
    const ID: &str = "composer-add-project";
    let colors = &cx.theme().colors;
    let (hover, text) = (colors.hover, colors.text);
    div()
        .id(ID)
        .debug_selector(|| ID.into())
        .group(ID)
        .h(CONTROL)
        .px(px(6.))
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded(px(8.))
        .text_size(px(13.))
        .text_color(colors.muted)
        .whitespace_nowrap()
        .cursor_pointer()
        .hover(move |style| style.bg(hover).text_color(text))
        .on_click(|_, window, cx| window.dispatch_action(AddFirstProject.boxed_clone(), cx))
        .child(
            Icon::new(IconName::AddFolder)
                .icon_size(IconSize::Small)
                .text_color(colors.muted)
                .group_hover(ID, move |style| style.text_color(text)),
        )
        .child("Add project")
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
        SendMode::Send {
            enabled,
            sending,
            label,
        } => {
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
            let tooltip = Tooltip::new(label).keybinding("enter");
            ("composer-send".into(), enabled && !sending, icon, tooltip)
        }
        SendMode::Blocked(reason) => {
            let icon = Icon::new(IconName::ArrowUp)
                .icon_size(IconSize::Medium)
                .text_color(colors.muted)
                .into_any_element();
            ("composer-send".into(), false, icon, Tooltip::new(reason))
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

#[derive(Clone)]
pub(crate) enum MicMode {
    // No speech model yet.
    Missing,
    // In percent.
    Downloading(u32),
    Idle,
    On { levels: Levels, voice: bool },
    // The microphone is off, and the last words are on their way.
    Finishing,
}

// Each from 0 to 1.
pub(crate) struct MicLook {
    // How far it's grown over the send button. Together they're always as wide.
    pub taken: f32,
    // How far the bars have taken the icon's place.
    pub listens: f32,
    // Voice mode's color: how much of it is there, and how far across it goes.
    pub voiced: f32,
    pub filled: f32,
}

pub(crate) fn mic_button(
    mode: MicMode,
    look: MicLook,
    radius: Pixels,
    on_press: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    on_release: impl Fn(&MouseUpEvent, &mut Window, &mut App) + 'static,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> impl IntoElement {
    const ID: &str = "composer-mic";
    let colors = &cx.theme().colors;
    let (hover, text) = (colors.hover, colors.text);
    let tooltip = match &mode {
        MicMode::Missing => {
            Tooltip::new("No speech model").meta("Click to download it in Settings")
        }
        MicMode::Downloading(percent) => {
            Tooltip::new(format!("Downloading speech model, {percent}%"))
        }
        MicMode::Idle | MicMode::Finishing => Tooltip::new("Dictate").meta("Hold for voice"),
        MicMode::On { voice: true, .. } => {
            Tooltip::new("End voice").meta("Say \"stop\" to stop the agent")
        }
        MicMode::On { .. } => Tooltip::new("Finish dictating").meta(match cx.settings().send_key {
            SendKey::Enter => "Enter sends".to_owned(),
            SendKey::ModEnter => format!("{} sends", keys_text("secondary-enter")),
        }),
    };
    let color = match mode {
        MicMode::Missing | MicMode::Downloading(_) => colors.muted.opacity(0.5),
        _ => colors.muted,
    };
    let icon = match mode {
        // Usually over before the button is back.
        MicMode::Finishing if look.listens == 0. => {
            Spinner::new().size(IconSize::Medium).into_any_element()
        }
        _ => Icon::new(IconName::Microphone)
            .icon_size(IconSize::Medium)
            .text_color(color)
            .group_hover(ID, move |style| style.text_color(text))
            .into_any_element(),
    };
    let layer = |opacity: f32| {
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .opacity(opacity.clamp(0., 1.))
    };
    let levels = match mode {
        MicMode::On { levels, .. } => levels,
        _ => Levels::default(),
    };
    let width = CONTROL + (CONTROL + MIC_GAP) * look.taken;
    let on_release = Rc::new(on_release);
    let released = on_release.clone();
    div()
        .id(ID)
        .debug_selector(|| ID.into())
        .group(ID)
        .relative()
        .flex_none()
        .w(width)
        .h(CONTROL)
        .rounded(radius)
        .overflow_hidden()
        .cursor_pointer()
        .bg(hover.opacity(hover.a * look.listens))
        .hover(move |style| style.bg(hover))
        .on_mouse_down(MouseButton::Left, on_press)
        .on_mouse_up(MouseButton::Left, move |event, window, cx| {
            on_release(event, window, cx)
        })
        .on_mouse_up_out(MouseButton::Left, move |event, window, cx| {
            released(event, window, cx)
        })
        .on_click(on_click)
        .when(look.listens < 0.5, |this| {
            this.child(layer(1. - 2. * look.listens).child(icon))
        })
        .when(look.listens > 0., |this| {
            let bars = waveform("composer-waveform", levels.clone(), width, text, cx);
            this.child(layer(2. * look.listens - 1.).child(bars))
        })
        .when(look.voiced > 0., |this| {
            let color = colors.accent_fg;
            // As wide as the button, so its bars cover the others however far it is.
            let bars = div()
                .w(width)
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .child(waveform("composer-voice", levels, width, color, cx));
            this.child(
                div()
                    .debug_selector(|| "composer-voice".into())
                    .absolute()
                    .top_0()
                    .left_0()
                    .h_full()
                    .w(width * look.filled)
                    .overflow_hidden()
                    .rounded(radius)
                    .bg(colors.accent)
                    .opacity(look.voiced)
                    .child(bars),
            )
        })
        .with_tooltip(tooltip.side(Side::Top))
}

// The send button, which goes as the mic button takes its place.
pub(crate) fn beside_mic(send: impl IntoElement, taken: f32) -> impl IntoElement {
    div()
        .flex_none()
        .w((CONTROL + MIC_GAP) * (1. - taken))
        .h(CONTROL)
        .flex()
        .justify_end()
        .when(taken > 0., |this| this.overflow_hidden())
        .opacity(1. - taken)
        .when(taken < 1., |this| this.child(send))
}

// Only the bars in the middle, if the button is too narrow for all.
fn waveform(
    id: &'static str,
    levels: Levels,
    width: Pixels,
    color: Hsla,
    cx: &App,
) -> impl IntoElement {
    let room = width - BAR_PADDING * 2.;
    let root = div()
        .flex_none()
        .w(BAR * (BARS as f32 * 2. - 1.))
        .h(BAR_HEIGHT);
    if cx.reduce_motion() {
        return root
            .child(bars(move || [0.5; BARS], room, color))
            .into_any_element();
    }
    let animation = Animation::new(Duration::from_secs(1))
        .repeat()
        .with_max_fps(BAR_FPS);
    root.with_animation(id, animation, move |root, _| {
        let levels = levels.clone();
        root.child(bars(move || levels.bars(Instant::now()), room, color))
    })
    .into_any_element()
}

fn bars(of: impl FnOnce() -> [f32; BARS] + 'static, room: Pixels, color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let center = bounds.center();
            for (i, level) in of().into_iter().enumerate() {
                let x = bounds.left() + BAR * (2 * i) as f32;
                if (x + BAR / 2. - center.x).abs() + BAR / 2. > room / 2. {
                    continue;
                }
                let height = bounds.size.height * (BAR_MIN + (1. - BAR_MIN) * level);
                let bar = Bounds::new(point(x, center.y - height / 2.), size(BAR, height));
                window.paint_quad(fill(bar, color).corner_radii(BAR / 2.));
            }
        },
    )
    .size_full()
}
