use std::time::{Duration, Instant};

use gpui::{
    App, ElementId, IntoElement, ParentElement, Pixels, RenderOnce, SharedString, Styled,
    Transformation, Window, div, ease_out_quint, prelude::FluentBuilder, px, size,
};

use crate::{Icon, Shimmer, animation::running};

const ROLL: Duration = Duration::from_millis(320);
const SWAP: Duration = Duration::from_millis(220);
const TRAVEL: Pixels = px(16.);
const SMALL: f32 = 0.4;

/// A word that rolls to its next value like a counter: up to a higher or the same rank, down to a lower one.
/// Its width follows, so what's beside it glides along.
#[derive(IntoElement)]
pub struct Roll {
    id: ElementId,
    text: SharedString,
    rank: usize,
    lead: Pixels,
    live: bool,
}

impl Roll {
    pub fn new(id: impl Into<ElementId>, text: impl Into<SharedString>, rank: usize) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            rank,
            lead: px(0.),
            live: false,
        }
    }

    pub fn live(mut self, live: bool) -> Self {
        self.live = live;
        self
    }

    /// Space before the word that goes when it's empty, unlike the parent's gap.
    pub fn lead(mut self, lead: Pixels) -> Self {
        self.lead = lead;
        self
    }
}

struct RollState {
    text: SharedString,
    rank: usize,
    // As last drawn, so a change mid-way continues from there.
    width: Pixels,
    change: Option<RollChange>,
}

struct RollChange {
    since: Instant,
    old: SharedString,
    from: Pixels,
    up: bool,
}

impl RollState {
    fn show(&mut self, text: &SharedString, rank: usize, now: Instant) {
        if self.text != *text {
            self.change = Some(RollChange {
                since: now,
                old: std::mem::replace(&mut self.text, text.clone()),
                from: self.width,
                up: rank >= self.rank,
            });
        }
        self.rank = rank;
    }
}

impl RenderOnce for Roll {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (text, rank, lead) = (self.text, self.rank, self.lead);
        let shimmer = (self.live).then(|| ElementId::from((self.id.clone(), "live")));
        let width = match text.is_empty() {
            true => px(0.),
            false => lead + text_width(&text, window),
        };
        let state = window.use_keyed_state(self.id, cx, |_, _| RollState {
            text: text.clone(),
            rank,
            width,
            change: None,
        });
        let rolling = state.update(cx, |state, cx| {
            state.show(&text, rank, Instant::now());
            let progress =
                (state.change.as_ref()).and_then(|change| progress(change.since, ROLL, window, cx));
            let Some(t) = progress else {
                state.change = None;
                state.width = width;
                return None;
            };
            let change = state.change.as_ref()?;
            state.width = change.from + (width - change.from) * t;
            let travel = if change.up { TRAVEL } else { -TRAVEL };
            Some((change.old.clone(), state.width, travel, t))
        });

        let word = |text: SharedString| div().flex_none().pl(lead).child(text);
        let current = |text: SharedString| match shimmer {
            Some(id) => div().flex_none().pl(lead).child(Shimmer::new(id, text)),
            None => word(text),
        };
        let root = div().relative().flex_none().flex().whitespace_nowrap();
        match rolling {
            None => root.when(!text.is_empty(), |this| this.child(current(text))),
            Some((old, width, travel, t)) => root
                .w(width)
                .overflow_x_hidden()
                // Kept in the flow when empty too: it gives the row its height.
                .child(current(text).relative().top(travel * (1. - t)).opacity(t))
                .child(
                    word(old)
                        .absolute()
                        .left_0()
                        .top(-travel * t)
                        // Gone before the new word has settled.
                        .opacity((1. - t * 1.3).max(0.)),
                ),
        }
    }
}

/// An icon that shrinks away as the next one grows in. `draw` gives the icon for a key, which
/// is what tells whether it changed.
#[derive(IntoElement)]
pub struct IconSwap<K: Clone + PartialEq + 'static, F: Fn(&K) -> Icon + 'static> {
    id: ElementId,
    key: K,
    draw: F,
}

impl<K: Clone + PartialEq + 'static, F: Fn(&K) -> Icon + 'static> IconSwap<K, F> {
    pub fn new(id: impl Into<ElementId>, key: K, draw: F) -> Self {
        Self {
            id: id.into(),
            key,
            draw,
        }
    }
}

struct SwapState<K> {
    key: K,
    change: Option<(Instant, K)>,
}

impl<K: Clone + PartialEq + 'static, F: Fn(&K) -> Icon + 'static> RenderOnce for IconSwap<K, F> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (key, draw) = (self.key, self.draw);
        let state = window.use_keyed_state(self.id, cx, |_, _| SwapState {
            key: key.clone(),
            change: None,
        });
        let swapping = state.update(cx, |state, cx| {
            if state.key != key {
                let old = std::mem::replace(&mut state.key, key.clone());
                state.change = Some((Instant::now(), old));
            }
            let (since, old) = state.change.as_ref()?;
            match progress(*since, SWAP, window, cx) {
                Some(t) => Some((old.clone(), t)),
                None => {
                    state.change = None;
                    None
                }
            }
        });

        let root = div().relative().flex_none();
        let Some((old, t)) = swapping else {
            return root.child(draw(&key));
        };
        let shown = |icon: Icon, shown: f32| {
            let scale = SMALL + (1. - SMALL) * shown;
            icon.transform(Transformation::scale(size(scale, scale)).with_alpha(shown))
        };
        root.child(shown(draw(&key), t)).child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .child(shown(draw(&old), 1. - t)),
        )
    }
}

fn progress(since: Instant, duration: Duration, window: &mut Window, cx: &App) -> Option<f32> {
    running(since, duration, window, cx).map(ease_out_quint())
}

// Rounded up like GPUI's own text, so nothing shifts when it settles.
fn text_width(text: &SharedString, window: &Window) -> Pixels {
    let style = window.text_style();
    let font_size = style.font_size.to_pixels(window.rem_size());
    let run = style.to_run(text.len());
    let line = (window.text_system()).layout_line(text.clone(), font_size, &[run], None);
    line.width.ceil()
}
