use std::{
    mem,
    time::{Duration, Instant},
};

const TWICE: Duration = Duration::from_millis(400);

/// Tells two quick presses of escape from everything else that's typed.
#[derive(Default)]
pub(crate) struct Taps {
    held: bool,
    first: Option<Instant>,
}

impl Taps {
    pub fn key(&mut self, escape: bool, down: bool, now: Instant) -> bool {
        if !escape {
            if down {
                self.first = None;
            }
            return false;
        }
        // A held key goes down over and over.
        if !mem::replace(&mut self.held, down) && down {
            let twice = (self.first.take()).is_some_and(|first| now - first <= TWICE);
            self.first = (!twice).then_some(now);
            return twice;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_two_quick_presses_count() {
        let start = Instant::now();
        let heard = |keys: &[(bool, bool, u64)]| {
            let mut taps = Taps::default();
            let twice = (keys.iter()).filter(|(escape, down, at)| {
                taps.key(*escape, *down, start + Duration::from_millis(*at))
            });
            twice.count()
        };
        let (esc, other) = (true, false);
        let (down, up) = (true, false);
        assert_eq!(heard(&[(esc, down, 0), (esc, up, 60), (esc, down, 200)]), 1);
        assert_eq!(
            heard(&[(esc, down, 0), (esc, down, 100), (esc, down, 130)]),
            0,
            "held"
        );
        assert_eq!(
            heard(&[(esc, down, 0), (esc, up, 60), (esc, down, 900)]),
            0,
            "slow"
        );
        assert_eq!(
            heard(&[
                (esc, down, 0),
                (esc, up, 50),
                (other, down, 80),
                (other, up, 100),
                (esc, down, 200),
            ]),
            0,
            "another key between them"
        );
        assert_eq!(
            heard(&[
                (esc, down, 0),
                (esc, up, 50),
                (esc, down, 100),
                (esc, up, 150),
                (esc, down, 200),
            ]),
            1,
            "a third is a new first"
        );
    }
}
