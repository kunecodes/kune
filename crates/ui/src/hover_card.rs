use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    AnyElement, App, AppContext, Bounds, Context, Div, InteractiveElement, IntoElement,
    ParentElement, Pixels, Point, Render, Size, Stateful, StatefulInteractiveElement, Styled,
    Window, div, px,
};
use theme::ActiveTheme;

use crate::{
    Align, Anchor, Placement, Side,
    animation::{fade_in, slide_in},
};

const DEFAULT_DELAY: Duration = Duration::from_millis(700);
/// How long after a card closes the next one still opens at once.
const WARM_FOR: Duration = Duration::from_millis(400);

thread_local! {
    static OPEN: Cell<usize> = const { Cell::new(0) };
    static OPENED_AT: Cell<Option<Instant>> = const { Cell::new(None) };
    static CLOSED_AT: Cell<Option<Instant>> = const { Cell::new(None) };
    static PRESSED_AT: Cell<Option<Instant>> = const { Cell::new(None) };
}

// A press (which closes the card) cools it until a card opens the slow way again.
fn is_warm() -> bool {
    let shown = OPEN.get() > 0 || CLOSED_AT.get().is_some_and(|at| at.elapsed() < WARM_FOR);
    let pressed_since = PRESSED_AT
        .get()
        .is_some_and(|pressed| OPENED_AT.get().is_none_or(|opened| pressed >= opened));
    shown && !pressed_since
}

type Content = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

#[derive(Clone)]
pub struct HoverCard {
    content: Content,
    side: Side,
    align: Align,
    offset: Pixels,
    width: Pixels,
    delay: Duration,
}

impl HoverCard {
    /// `content` runs on every frame the card shows, so it can read live state.
    pub fn new<E: IntoElement>(content: impl Fn(&mut Window, &mut App) -> E + 'static) -> Self {
        Self {
            content: Rc::new(move |window, cx| content(window, cx).into_any_element()),
            side: Side::Right,
            align: Align::Start,
            offset: px(8.),
            width: px(280.),
            delay: DEFAULT_DELAY,
        }
    }

    pub fn side(mut self, side: Side) -> Self {
        self.side = side;
        self
    }

    pub fn align(mut self, align: Align) -> Self {
        self.align = align;
        self
    }

    pub fn offset(mut self, offset: Pixels) -> Self {
        self.offset = offset;
        self
    }

    pub fn width(mut self, width: Pixels) -> Self {
        self.width = width;
        self
    }

    pub fn delay(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }
}

pub trait HoverCardExt: Sized {
    fn with_hover_card(self, card: HoverCard) -> Self;
}

impl HoverCardExt for Stateful<Div> {
    fn with_hover_card(self, card: HoverCard) -> Self {
        let anchor = Anchor::new();
        // GPUI takes the delay from the last paint, so a card closing schedules a repaint for
        // when the warm spell ends.
        let delay = if is_warm() {
            Duration::ZERO
        } else {
            card.delay
        };
        self.child(anchor.probe())
            .on_any_mouse_down(|_, _, _| PRESSED_AT.set(Some(Instant::now())))
            .tooltip_show_delay(delay)
            .tooltip(move |window, cx| {
                let view = HoverCardView {
                    card: card.clone(),
                    anchor: anchor.clone(),
                    pointer: window.mouse_position(),
                    animate: !is_warm(),
                };
                OPEN.set(OPEN.get() + 1);
                OPENED_AT.set(Some(Instant::now()));
                cx.new(|cx| {
                    cx.on_release(|_, cx| {
                        OPEN.set(OPEN.get().saturating_sub(1));
                        CLOSED_AT.set(Some(Instant::now()));
                        cx.spawn(async move |cx| {
                            cx.background_executor().timer(WARM_FOR).await;
                            cx.update(|cx| cx.refresh_windows());
                        })
                        .detach();
                    })
                    .detach();
                    view
                })
                .into()
            })
    }
}

struct HoverCardView {
    card: HoverCard,
    anchor: Anchor,
    pointer: Point<Pixels>,
    /// Off when it replaces another card that just closed, so sweeping across rows doesn't
    /// replay the entrance.
    animate: bool,
}

impl Render for HoverCardView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let target = self
            .anchor
            .bounds()
            .unwrap_or_else(|| Bounds::new(self.pointer, Size::default()));
        let content = (self.card.content)(window, cx);
        let colors = &cx.theme().colors;
        let panel = div()
            .font_family(crate::SANS)
            .w(self.card.width)
            .flex()
            .flex_col()
            .rounded(px(8.))
            .bg(colors.raised)
            .border_1()
            .border_color(colors.border)
            .shadow_lg()
            .text_color(colors.text)
            .child(content);
        let placement = |child: AnyElement| {
            Placement::new(target, child)
                .side(self.card.side)
                .align(self.card.align)
                .offset(self.card.offset)
        };
        if self.animate {
            slide_in(
                placement(fade_in(panel, "hover-card-fade").into_any_element()),
                "hover-card-slide",
            )
            .into_any_element()
        } else {
            placement(panel.into_any_element()).into_any_element()
        }
    }
}
