use std::time::{Duration, Instant};

use gpui::{
    App, ElementId, IntoElement, ParentElement, Pixels, RenderOnce, SharedString, Styled,
    Transformation, Window, div, ease_out_quint, prelude::FluentBuilder, px, size,
};

use crate::Icon;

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
}

impl Roll {
    pub fn new(id: impl Into<ElementId>, text: impl Into<SharedString>, rank: usize) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            rank,
            lead: px(0.),
        }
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
        let root = div().relative().flex_none().flex().whitespace_nowrap();
        match rolling {
            None => root.when(!text.is_empty(), |this| this.child(word(text))),
            Some((old, width, travel, t)) => root
                .w(width)
                .overflow_x_hidden()
                // Kept in the flow when empty too: it gives the row its height.
                .child(word(text).relative().top(travel * (1. - t)).opacity(t))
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

// `None` once it's over, and always under reduced motion. Draws again until then.
fn progress(since: Instant, duration: Duration, window: &mut Window, cx: &App) -> Option<f32> {
    let t = since.elapsed().as_secs_f32() / duration.as_secs_f32();
    if t >= 1. || cx.reduce_motion() {
        return None;
    }
    window.request_animation_frame();
    Some(ease_out_quint()(t))
}

// Rounded up like GPUI's own text, so nothing shifts when it settles.
fn text_width(text: &SharedString, window: &Window) -> Pixels {
    let style = window.text_style();
    let font_size = style.font_size.to_pixels(window.rem_size());
    let run = style.to_run(text.len());
    let line = (window.text_system()).layout_line(text.clone(), font_size, &[run], None);
    line.width.ceil()
}

#[cfg(test)]
mod tests {
    use gpui::InteractiveElement;

    use super::*;

    #[test]
    fn rolls_by_rank_and_continues_from_the_width_drawn() {
        let mut state = RollState {
            text: "Low".into(),
            rank: 0,
            width: px(20.),
            change: None,
        };
        let now = Instant::now();
        state.show(&"Low".into(), 0, now);
        assert!(state.change.is_none());

        state.show(&"Max".into(), 4, now);
        let change = state.change.as_ref().unwrap();
        assert!(change.up);
        assert_eq!(change.old.as_ref(), "Low");

        state.width = px(23.);
        state.show(&"High".into(), 2, now);
        let change = state.change.as_ref().unwrap();
        assert!(!change.up);
        assert_eq!((change.old.as_ref(), change.from), ("Max", px(23.)));

        state.show(&"Medium".into(), 2, now);
        assert!(state.change.as_ref().unwrap().up);
    }

    struct Words(&'static str, usize);

    impl gpui::Render for Words {
        fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            div()
                .flex()
                .flex_col()
                .items_start()
                .child(
                    div()
                        .debug_selector(|| "roll".into())
                        .child(Roll::new("word", self.0, self.1).lead(px(6.))),
                )
                .child(
                    div()
                        .debug_selector(|| "plain".into())
                        .whitespace_nowrap()
                        .child(self.0),
                )
        }
    }

    #[gpui::test]
    fn the_width_follows_and_ends_at_the_words_own(cx: &mut gpui::TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, _| Words("Low", 0));
        let mut show = |text, rank, wait: Duration| {
            view.update(cx, |view, cx| {
                *view = Words(text, rank);
                cx.notify();
            });
            cx.run_until_parked();
            std::thread::sleep(wait);
            view.update(cx, |_, cx| cx.notify());
            cx.run_until_parked();
            let width =
                |cx: &mut gpui::VisualTestContext, name| cx.debug_bounds(name).unwrap().size.width;
            (width(cx, "roll"), width(cx, "plain"))
        };
        let (low, plain) = show("Low", 0, Duration::ZERO);
        assert_eq!(low, plain + px(6.));

        let (rolling, plain) = show("Extra high", 3, Duration::ZERO);
        assert!(low <= rolling && rolling < plain + px(6.));

        let (settled, plain) = show("Extra high", 3, ROLL);
        assert_eq!(settled, plain + px(6.));

        let (gone, _) = show("", 0, ROLL);
        assert_eq!(gone, px(0.));
    }
}
