use std::{collections::HashMap, time::Duration};

use gpui::{Styled, px};
use protocol::{ApprovalId, Item, ItemId, Timestamp};
use ui::{FrameClock, SHELF_MOTION, ease_out_cubic};

const DURATION: Duration = Duration::from_millis(260);
const SLIDE: f32 = 4.;
// Items older than this came from a replay after a reconnect, not live.
const LIVE: i64 = 5_000;

// What the shelf's card shows: an approval, at a step of its questions, or the compaction offer.
pub(crate) type CardContent = (Option<ApprovalId>, usize);

// Rows that just arrived, fading in and rising into place, and what the shelf's card shows,
// fading in where it takes over from something else.
#[derive(Default)]
pub(crate) struct Arrivals {
    clock: FrameClock,
    items: HashMap<ItemId, Option<Duration>>,
    card: Option<CardContent>,
    card_since: Option<Duration>,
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
        if self
            .card_since
            .is_some_and(|since| now - since >= SHELF_MOTION)
        {
            self.card_since = None;
        }
        !self.items.is_empty() || self.card_since.is_some()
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

    // How much of the card's content shows. The card itself comes and goes as a row of the shelf,
    // so only content that replaces other content fades.
    pub fn card(&mut self, content: Option<CardContent>, animate: bool) -> f32 {
        if content != self.card {
            let replaces = content.is_some() && self.card.is_some();
            self.card = content;
            self.card_since = (animate && replaces).then_some(self.clock.now());
        }
        self.card_since
            .and_then(|since| self.progress(since, SHELF_MOTION))
            .unwrap_or(1.)
    }

    fn progress(&self, since: Duration, over: Duration) -> Option<f32> {
        let t = (self.clock.now() - since).as_secs_f32() / over.as_secs_f32();
        // Gentler than ease-out quint, which is most of the way in after 50ms and reads as a pop.
        (t < 1.).then(|| ease_out_cubic(t))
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
