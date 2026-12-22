use std::{mem, time::Duration};

use gpui::{App, Window};

use crate::{FrameClock, animation::ease_out_cubic, shelf::SHELF_MOTION};

// A list's rows as they come and go. One that's gone stays, with what it last had, until it has
// animated out.
pub struct Rows<K, T> {
    clock: FrameClock,
    rows: Vec<Row<K, T>>,
}

pub struct Row<K, T> {
    pub key: K,
    pub value: T,
    pub leaving: bool,
    // From 0 to 1.
    pub shown: f32,
    from: f32,
    since: Option<Duration>,
}

impl<K, T> Default for Rows<K, T> {
    fn default() -> Self {
        Self {
            clock: FrameClock::default(),
            rows: Vec::new(),
        }
    }
}

impl<K: Clone + PartialEq, T> Rows<K, T> {
    // Once per frame, with every row there is now; draws again while any still moves.
    pub fn sync(
        &mut self,
        rows: impl IntoIterator<Item = (K, T)>,
        animate: bool,
        window: &mut Window,
        cx: &App,
    ) {
        let now = self.clock.tick();
        if self.advance(rows, animate && !cx.reduce_motion(), now) {
            window.request_animation_frame();
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = &Row<K, T>> {
        self.rows.iter()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    fn advance(
        &mut self,
        rows: impl IntoIterator<Item = (K, T)>,
        animate: bool,
        now: Duration,
    ) -> bool {
        let old = mem::take(&mut self.rows);
        let keys: Vec<K> = old.iter().map(|row| row.key.clone()).collect();
        let mut old: Vec<_> = old.into_iter().map(Some).collect();
        for (key, value) in rows {
            let kept = (keys.iter().position(|kept| *kept == key)).and_then(|ix| old[ix].take());
            let row = match kept {
                Some(mut row) => {
                    row.value = value;
                    row.turn(false, now);
                    row
                }
                None => Row {
                    key,
                    value,
                    leaving: false,
                    shown: 0.,
                    from: 0.,
                    since: Some(now),
                },
            };
            self.rows.push(row);
        }
        // One that's gone keeps its place after the row it followed.
        let mut place = 0;
        for (key, gone) in keys.into_iter().zip(old) {
            match gone {
                None => {
                    let kept = self.rows.iter().position(|row| row.key == key);
                    place = kept.map_or(place, |ix| ix + 1);
                }
                Some(mut row) => {
                    row.turn(true, now);
                    self.rows.insert(place, row);
                    place += 1;
                }
            }
        }
        for row in &mut self.rows {
            if !animate {
                row.since = None;
            }
            row.step(now);
        }
        self.rows.retain(|row| !row.leaving || row.since.is_some());
        self.rows.iter().any(|row| row.since.is_some())
    }
}

impl<K, T> Row<K, T> {
    fn turn(&mut self, leaving: bool, now: Duration) {
        if self.leaving != leaving {
            self.leaving = leaving;
            self.from = self.shown;
            self.since = Some(now);
        }
    }

    fn step(&mut self, now: Duration) {
        let target = if self.leaving { 0. } else { 1. };
        if let Some(since) = self.since {
            let left = target - self.from;
            let t = (now - since).as_secs_f32() / (SHELF_MOTION.as_secs_f32() * left.abs());
            // Not a number when there's nothing left.
            if t < 1. {
                self.shown = self.from + left * ease_out_cubic(t);
                return;
            }
        }
        self.since = None;
        self.shown = target;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: Duration = Duration::from_secs(1);

    fn advance(rows: &mut Rows<char, u32>, keys: &str, at: f32) -> bool {
        let now = START + SHELF_MOTION.mul_f32(at);
        rows.advance(keys.chars().map(|key| (key, 0)), true, now)
    }

    fn keys(rows: &Rows<char, u32>) -> String {
        rows.iter().map(|row| row.key).collect()
    }

    fn shown(rows: &Rows<char, u32>, key: char) -> f32 {
        rows.iter().find(|row| row.key == key).unwrap().shown
    }

    #[test]
    fn a_row_comes_and_goes() {
        let mut rows = Rows::default();
        assert!(advance(&mut rows, "a", 0.));
        assert_eq!(shown(&rows, 'a'), 0.);
        assert!(advance(&mut rows, "a", 0.5));
        assert!((0.5..1.).contains(&shown(&rows, 'a')));
        assert!(!advance(&mut rows, "a", 1.));
        assert_eq!(shown(&rows, 'a'), 1.);

        assert!(advance(&mut rows, "", 2.));
        assert_eq!(shown(&rows, 'a'), 1.);
        assert!(advance(&mut rows, "", 2.5));
        assert!(rows.iter().next().unwrap().leaving);
        assert!(!advance(&mut rows, "", 3.));
        assert!(rows.is_empty());
    }

    #[test]
    fn a_row_that_comes_back_turns_around() {
        let mut rows = Rows::default();
        advance(&mut rows, "a", 0.);
        advance(&mut rows, "a", 1.);
        advance(&mut rows, "", 2.);
        advance(&mut rows, "", 2.3);
        let left = shown(&rows, 'a');
        advance(&mut rows, "a", 2.3);
        assert_eq!(shown(&rows, 'a'), left);
        advance(&mut rows, "a", 2.4);
        assert!(shown(&rows, 'a') > left);
    }

    #[test]
    fn gone_rows_keep_their_place() {
        let mut rows = Rows::default();
        advance(&mut rows, "abcd", 0.);
        advance(&mut rows, "abcd", 1.);
        advance(&mut rows, "bde", 2.);
        assert_eq!(keys(&rows), "abcde");
        advance(&mut rows, "bde", 3.);
        assert_eq!(keys(&rows), "bde");
    }

    #[test]
    fn nothing_moves_without_animation() {
        let mut rows = Rows::default();
        assert!(!rows.advance([('a', 0), ('b', 0)], false, START));
        assert_eq!(shown(&rows, 'a'), 1.);
        assert!(!rows.advance([('b', 0)], false, START));
        assert_eq!(keys(&rows), "b");
    }
}
