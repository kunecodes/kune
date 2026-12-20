use std::{cell::Cell, collections::HashMap, rc::Rc, time::Duration};

use gpui::{AnyElement, IntoElement, ParentElement, Pixels, Styled, canvas, div, px};
use protocol::{ApprovalId, Item, ItemId, Timestamp};
use ui::FrameClock;

const DURATION: Duration = Duration::from_millis(260);
const LEAVE: Duration = Duration::from_millis(200);
const SLIDE: f32 = 4.;
// Items older than this came from a replay after a reconnect, not live.
const LIVE: i64 = 5_000;

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum CardMotion {
    Still,
    Entering(f32),
    // How much still shows, from 1 down to 0.
    Leaving(f32),
}

// Rows and the approval card that just arrived, fading in and rising into place, and the
// card leaving.
#[derive(Default)]
pub(crate) struct Arrivals {
    clock: FrameClock,
    items: HashMap<ItemId, Option<Duration>>,
    card: Option<ApprovalId>,
    card_since: Option<Duration>,
    card_leaving: Option<Duration>,
    // The card's height above the composer, measured while it shows, for collapsing it.
    card_height: Rc<Cell<Pixels>>,
    // Off until the store has loaded once, so what's there on opening just shows.
    card_ready: bool,
}

impl Arrivals {
    // Once per frame; true while something still moves.
    pub fn tick(&mut self) -> bool {
        let now = self.clock.tick();
        self.items.retain(|_, since| {
            // Starts on the first frame after it arrived, fully hidden.
            let since = *since.get_or_insert(now);
            now - since < DURATION
        });
        if self.card_since.is_some_and(|since| now - since >= DURATION) {
            self.card_since = None;
        }
        if self.card_leaving.is_some_and(|since| now - since >= LEAVE) {
            self.card_leaving = None;
        }
        !self.items.is_empty() || self.card_since.is_some() || self.card_leaving.is_some()
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }

    pub fn inserted<'a>(&mut self, items: impl IntoIterator<Item = &'a Item>) {
        let now = Timestamp::now().0;
        for item in items {
            if now - item.created_at.0 < LIVE {
                self.items.insert(item.id, None);
            }
        }
    }

    pub fn item(&self, id: ItemId) -> Option<f32> {
        match self.items.get(&id)? {
            Some(since) => self.progress(*since, DURATION),
            None => Some(0.),
        }
    }

    // `pending` is the approval the store has first, if any. A new one enters; one that goes
    // with none after it leaves, and the caller keeps drawing it until it's gone.
    pub fn card(&mut self, pending: Option<ApprovalId>, loaded: bool, animate: bool) -> CardMotion {
        if pending != self.card {
            let was = self.card;
            self.card = pending;
            let now = self.clock.now();
            let ready = animate && self.card_ready;
            self.card_since = (ready && pending.is_some()).then_some(now);
            let measured = self.card_height.get() > px(0.);
            self.card_leaving =
                (ready && pending.is_none() && was.is_some() && measured).then_some(now);
        }
        self.card_ready |= loaded;
        if let Some(since) = self.card_leaving
            && let Some(gone) = self.progress(since, LEAVE)
        {
            return CardMotion::Leaving(1. - gone);
        }
        match self
            .card_since
            .and_then(|since| self.progress(since, DURATION))
        {
            Some(shown) => CardMotion::Entering(shown),
            None => CardMotion::Still,
        }
    }

    // The shelf above the composer. Leaving, it fades and sinks behind the composer while the
    // space it took closes, so the timeline above moves down with it instead of jumping.
    pub fn card_frame(
        &self,
        shelf: impl IntoElement,
        motion: CardMotion,
        tuck: Pixels,
    ) -> AnyElement {
        if let CardMotion::Leaving(shown) = motion {
            return div()
                .relative()
                .w_full()
                .flex_none()
                .h(self.card_height.get() * shown + tuck)
                .mb(-tuck)
                .overflow_hidden()
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .w_full()
                        .flex()
                        .flex_col()
                        .opacity(shown)
                        .child(shelf),
                )
                .into_any_element();
        }
        let height = self.card_height.clone();
        let measure = canvas(
            move |bounds, _, _| height.set(bounds.size.height),
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        let entering = match motion {
            CardMotion::Entering(shown) => Some(shown),
            _ => None,
        };
        rise(
            div()
                .relative()
                .flex()
                .flex_col()
                .child(shelf)
                .child(measure),
            entering,
        )
        .into_any_element()
    }

    fn progress(&self, since: Duration, over: Duration) -> Option<f32> {
        let t = (self.clock.now() - since).as_secs_f32() / over.as_secs_f32();
        // Gentler than ease-out quint, which is most of the way in after 50ms and reads as a pop.
        (t < 1.).then(|| 1. - (1. - t).powi(3))
    }
}

pub(crate) fn rise<E: Styled>(element: E, shown: Option<f32>) -> E {
    match shown {
        Some(shown) => element
            .relative()
            .top(px(SLIDE * (1. - shown)))
            .opacity(shown),
        None => element,
    }
}
