use std::time::{Duration, Instant};

use gpui::{
    App, ElementId, IntoElement, ParentElement, Pixels, RenderOnce, SharedString, Styled, Window,
    canvas, div, px,
};

use crate::{
    Color, Shimmer, Text, TextSize,
    animation::running,
    shimmer::{Line, mix, paint_line, smooth},
};

const WIPE: Duration = Duration::from_millis(650);
// How long after `live` ends a new text still counts as the one that was awaited: the news of
// it and the end of the wait can come in either order.
const GRACE: Duration = Duration::from_secs(1);
// Half the band's width.
const BAND: Pixels = px(34.);
// Over how much of the line one text fades into the other.
const EDGE: Pixels = px(14.);

/// One line of text that shimmers while a new one is awaited (`live`), and is wiped over by it
/// when it comes. Any other change shows at once.
#[derive(IntoElement)]
pub struct Wipe {
    id: ElementId,
    text: SharedString,
    size: TextSize,
    color: Color,
    live: bool,
}

impl Wipe {
    pub fn new(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            size: TextSize::default(),
            color: Color::default(),
            live: false,
        }
    }

    pub fn size(mut self, size: TextSize) -> Self {
        self.size = size;
        self
    }

    pub fn color(mut self, color: Color) -> Self {
        self.color = color;
        self
    }

    pub fn live(mut self, live: bool) -> Self {
        self.live = live;
        self
    }
}

struct State {
    text: SharedString,
    live_at: Option<Instant>,
    // When the text changed, and from what.
    change: Option<(Instant, SharedString)>,
}

impl State {
    fn show(&mut self, text: &SharedString, live: bool, now: Instant) {
        if live {
            self.live_at = Some(now);
        }
        if self.text != *text {
            let old = std::mem::replace(&mut self.text, text.clone());
            let awaited = (self.live_at).is_some_and(|at| now.duration_since(at) < GRACE);
            self.change = awaited.then_some((now, old));
        }
    }
}

impl RenderOnce for Wipe {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id.clone(), cx, |_, _| State {
            text: self.text.clone(),
            live_at: None,
            change: None,
        });
        let wiping = state.update(cx, |state, cx| {
            state.show(&self.text, self.live, Instant::now());
            let (since, old) = state.change.as_ref()?;
            match running(*since, WIPE, window, cx) {
                Some(t) => Some((old.clone(), t)),
                None => {
                    state.change = None;
                    None
                }
            }
        });
        let Some((old, t)) = wiping else {
            return match self.live {
                true => Shimmer::new(self.id, self.text)
                    .size(self.size)
                    .truncate(true)
                    .into_any_element(),
                false => Text::new(self.text)
                    .size(self.size)
                    .color(self.color)
                    .truncate(true)
                    .into_any_element(),
            };
        };

        // As `Shimmer` left it.
        let (from, to) = (Color::Muted.hsla(cx), self.color.hsla(cx));
        let highlight = Color::Default.hsla(cx);
        let old = Line::new(old, self.size, window);
        let new = Line::new(self.text, self.size, window);
        div()
            .w(old.width.max(new.width))
            .max_w_full()
            .h(new.height)
            .child(
                canvas(
                    move |bounds, window, _| {
                        let room = bounds.size.width;
                        (old.fit(room, window), new.fit(room, window))
                    },
                    move |bounds, (old, new), window, _| {
                        let end = old.width.max(new.width) + BAND;
                        let band = (end + BAND) * t - BAND;
                        // About a letter's middle, as glyphs only know where they start.
                        let half = new.font_size * 0.25;
                        let behind = move |x: Pixels| band - x - half;
                        let passed = move |x| (behind(x) / EDGE + 0.5).clamp(0., 1.);
                        let lit = move |x| smooth(1. - behind(x).abs() / BAND);
                        paint_line(&old, bounds, window, |glyph| {
                            let x = glyph.position.x;
                            mix(from, highlight, lit(x)).opacity(1. - passed(x))
                        });
                        paint_line(&new, bounds, window, |glyph| {
                            let x = glyph.position.x;
                            mix(to, highlight, lit(x)).opacity(passed(x))
                        });
                    },
                )
                .size_full(),
            )
            .into_any_element()
    }
}
