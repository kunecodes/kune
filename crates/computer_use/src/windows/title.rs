use std::time::{Duration, Instant};

use super::paint::{CardPose, Shown, Words};
use crate::{
    Title,
    motion::{Point, Spring},
};

const MAX_TEXT: usize = 40;
const PADDING: f32 = 9.0;
/// How wide it is when it starts to open.
const SHUT: f32 = 26.0;
/// How far it may trail behind the pointer.
const LEASH: f32 = 14.0;
/// How far, and how long, a new title rolls in from below.
const ROLL: f32 = 16.0;
const ROLL_TIME: Duration = Duration::from_millis(280);
const APPEAR: Duration = Duration::from_millis(140);
/// One pass of the light over a title that waits, and the pause after it.
const LIGHT_PASS: f32 = 1.5;
const LIGHT_PERIOD: f32 = 2.0;
/// Between frames while only the light moves.
const LIGHT_FRAME: Duration = Duration::from_millis(33);

/// The card beside the pointer: opens for a title, rolls over to the next, and closes without one.
pub(super) struct Card {
    line: Option<Line>,
    old: Option<Line>,
    changed: Instant,
    open: Spring,
    width: Option<Spring>,
    /// In screen pixels.
    place: Option<[Spring; 2]>,
    wait: Option<Duration>,
}

struct Line {
    title: Title,
    since: Instant,
    words: Option<(f32, Words)>,
}

impl Card {
    pub fn new(now: Instant) -> Self {
        Self {
            line: None,
            old: None,
            changed: now,
            open: Spring::new(0.0),
            width: None,
            place: None,
            wait: None,
        }
    }

    pub fn has_title(&self) -> bool {
        self.line.is_some()
    }

    /// Until its next frame, going by the last one. `None` while nothing about it changes.
    pub fn wait(&self) -> Option<Duration> {
        self.wait
    }

    pub fn set(&mut self, title: Option<Title>, now: Instant) {
        let title = title.and_then(|title| {
            let text = title.text.trim();
            let text = match text.char_indices().nth(MAX_TEXT) {
                Some((end, _)) => format!("{}…", text[..end].trim_end()),
                None => text.to_string(),
            };
            (!text.is_empty()).then_some(Title { text, ..title })
        });
        if self.line.as_ref().map(|line| &line.title) == title.as_ref() {
            return;
        }
        self.old = self.line.take();
        self.line = title.map(|title| Line {
            title,
            since: now,
            words: None,
        });
        self.changed = now;
    }

    pub fn pose(
        &mut self,
        at: Point,
        scale: f32,
        elapsed: Duration,
        animated: bool,
        now: Instant,
    ) -> Option<CardPose<'_>> {
        for line in [&mut self.line, &mut self.old].into_iter().flatten() {
            line.fit(scale);
        }
        let on = self.line.is_some();
        let fits =
            (self.line.as_ref()).map_or(SHUT * scale, |line| line.width() + 2.0 * PADDING * scale);
        let width = self.width.get_or_insert(Spring::new(SHUT * scale));
        let place = self.place.get_or_insert([at.x, at.y].map(Spring::new));
        let opened = if on { 1.0 } else { 0.0 };
        if animated {
            self.open
                .follow(opened, 340.0, if on { 25.0 } else { 34.0 }, elapsed);
            width.follow(fits, 320.0, 28.0, elapsed);
            place[0].follow(at.x, 520.0, 36.0, elapsed);
            place[1].follow(at.y, 520.0, 36.0, elapsed);
            let (x, y) = (place[0].at - at.x, place[1].at - at.y);
            let short = (LEASH * scale / x.hypot(y).max(f32::EPSILON)).min(1.0);
            place[0].at = at.x + x * short;
            place[1].at = at.y + y * short;
        } else {
            self.open = Spring::new(opened);
            *width = Spring::new(fits);
            *place = [at.x, at.y].map(Spring::new);
        }
        if !on && self.open.at < 0.01 {
            *self = Self::new(now);
            return None;
        }

        let since = now - self.changed;
        let moving = !(self.open.rests_at(opened, 0.004)
            && width.rests_at(fits, 0.5)
            && place[0].rests_at(at.x, 0.5)
            && place[1].rests_at(at.y, 0.5))
            || (animated && since < ROLL_TIME);
        let lit = animated && self.line.as_ref().is_some_and(|line| line.title.waiting);
        self.wait = match (moving, lit) {
            (true, _) => Some(Duration::ZERO),
            (false, true) => Some(LIGHT_FRAME),
            (false, false) => None,
        };

        let part = |of: Duration| match animated {
            true => (since.as_secs_f32() / of.as_secs_f32()).min(1.0),
            false => 1.0,
        };
        let rolled = 1.0 - (1.0 - part(ROLL_TIME)).powi(3);
        let below = ROLL * scale;
        let (new, old) = match (on, &self.old) {
            (true, Some(_)) => (
                (below * (1.0 - rolled), rolled),
                (-below * rolled, 1.0 - 1.4 * rolled),
            ),
            (true, None) => ((0.0, part(APPEAR)), (0.0, 0.0)),
            (false, _) => ((0.0, 0.0), (0.0, 1.0 - part(APPEAR))),
        };
        let shown = [(&self.old, old, self.changed), (&self.line, new, now)];
        Some(CardPose {
            offset: (place[0].at - at.x, place[1].at - at.y),
            width: width.at,
            open: self.open.at,
            words: (shown.into_iter())
                .filter_map(|(line, (shift, opacity), until)| {
                    let line = line.as_ref().filter(|_| opacity > 0.0)?;
                    Some(Shown {
                        words: &line.words.as_ref()?.1,
                        shift,
                        opacity,
                        light: (animated && line.title.waiting)
                            .then(|| light(until - line.since, line.width(), scale)),
                    })
                })
                .collect(),
        })
    }
}

impl Line {
    fn fit(&mut self, scale: f32) {
        if self.words.as_ref().is_none_or(|(drawn, _)| *drawn != scale) {
            self.words = Words::new(&self.title.text, scale).map(|words| (scale, words));
        }
    }

    fn width(&self) -> f32 {
        self.words.as_ref().map_or(0.0, |(_, words)| words.width())
    }
}

/// Where the light is, from the text's left edge. It starts and ends out of sight.
fn light(waited: Duration, width: f32, scale: f32) -> f32 {
    let aside = 45.0 * scale;
    let round = waited.as_secs_f32() % LIGHT_PERIOD;
    round / LIGHT_PASS * (width + 2.0 * aside) - aside
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: Point = Point { x: 500.0, y: 300.0 };
    const FRAME: Duration = Duration::from_millis(16);

    fn title(text: &str, waiting: bool) -> Option<Title> {
        Some(Title {
            text: text.into(),
            waiting,
        })
    }

    /// Runs a second of frames.
    fn settle(card: &mut Card, now: &mut Instant) {
        for _ in 0..60 {
            *now += FRAME;
            card.pose(AT, 1.0, FRAME, true, *now);
        }
    }

    #[test]
    fn opens_changes_and_closes() {
        let mut now = Instant::now();
        let mut card = Card::new(now);
        assert!(card.pose(AT, 1.0, FRAME, true, now).is_none());

        card.set(title("Needs your OK", true), now);
        settle(&mut card, &mut now);
        assert_eq!(card.wait(), Some(LIGHT_FRAME));
        let asked = card.pose(AT, 1.0, FRAME, true, now).unwrap();
        assert!(asked.words.len() == 1 && asked.words[0].light.is_some());
        let wide = asked.width;

        card.set(title("Got it", false), now);
        let both = card.pose(AT, 1.0, FRAME, true, now + FRAME * 4).unwrap();
        assert_eq!(both.words.len(), 2);
        assert_eq!(card.wait(), Some(Duration::ZERO));
        settle(&mut card, &mut now);
        assert_eq!(card.wait(), None);
        assert!(card.pose(AT, 1.0, FRAME, true, now).unwrap().width < wide - 20.0);

        card.set(None, now);
        assert!(card.pose(AT, 1.0, FRAME, true, now + FRAME).is_some());
        settle(&mut card, &mut now);
        assert!(card.pose(AT, 1.0, FRAME, true, now).is_none());
        assert_eq!(card.wait(), None);
    }

    #[test]
    fn stays_still_without_animations() {
        let now = Instant::now();
        let mut card = Card::new(now);
        card.set(title("Needs your OK", true), now);
        let pose = card.pose(AT, 1.0, FRAME, false, now).unwrap();
        assert_eq!(pose.open, 1.0);
        assert!(pose.words[0].light.is_none() && pose.words[0].opacity == 1.0);
        assert_eq!(card.wait(), None);
        card.set(None, now);
        assert!(card.pose(AT, 1.0, FRAME, false, now).is_none());
    }

    #[test]
    fn trails_the_pointer_on_a_leash() {
        let mut now = Instant::now();
        let mut card = Card::new(now);
        card.set(title("Needs your OK", true), now);
        settle(&mut card, &mut now);
        let far = Point { x: 1500.0, ..AT };
        let (x, y) = card.pose(far, 2.0, FRAME, true, now).unwrap().offset;
        assert!((x.hypot(y) - 2.0 * LEASH).abs() < 0.1 && x < 0.0);
    }
}
