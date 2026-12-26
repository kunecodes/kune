use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Point {
    pub x: f32,
    pub y: f32,
}

impl Point {
    pub fn distance(self, other: Self) -> f32 {
        (other.x - self.x).hypot(other.y - self.y)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pace {
    Calm,
    /// For one of several moves in a row.
    Quick,
    /// Straight, and slow enough for an app to follow.
    Drag,
}

/// A hand's way from one point to another: a slight arc, quick in the middle.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Path {
    from: Point,
    bend: Point,
    to: Point,
    pub duration: Duration,
}

impl Path {
    pub fn new(from: Point, to: Point, pace: Pace) -> Self {
        let distance = from.distance(to);
        let arc = match pace {
            Pace::Drag => 0.0,
            _ => (distance * 0.12).min(70.0),
        };
        let (dx, dy) = if distance > 0.0 {
            ((to.x - from.x) / distance, (to.y - from.y) / distance)
        } else {
            (0.0, 0.0)
        };
        Self {
            from,
            bend: Point {
                x: (from.x + to.x) / 2.0 + dy * arc,
                y: (from.y + to.y) / 2.0 - dx * arc,
            },
            to,
            duration: Duration::from_millis(match pace {
                Pace::Quick => (50.0 + distance * 0.08).min(130.0),
                Pace::Calm => (90.0 + distance * 0.15).min(280.0),
                Pace::Drag => (200.0 + distance * 0.4).min(600.0),
            } as u64),
        }
    }

    pub fn end(&self) -> Point {
        self.to
    }

    /// `None` once it has arrived.
    pub fn at(&self, elapsed: Duration) -> Option<Point> {
        if elapsed >= self.duration {
            return None;
        }
        let t = elapsed.as_secs_f32() / self.duration.as_secs_f32();
        // Minimum jerk, how hands move.
        let t = t * t * t * (10.0 - 15.0 * t + 6.0 * t * t);
        let along = |from: f32, bend: f32, to: f32| {
            (1.0 - t).powi(2) * from + 2.0 * (1.0 - t) * t * bend + t * t * to
        };
        Some(Point {
            x: along(self.from.x, self.bend.x, self.to.x),
            y: along(self.from.y, self.bend.y, self.to.y),
        })
    }
}

/// A value that follows another, a little behind.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Spring {
    pub at: f32,
    speed: f32,
}

impl Spring {
    pub fn new(at: f32) -> Self {
        Self { at, speed: 0.0 }
    }

    pub fn follow(&mut self, to: f32, stiffness: f32, damping: f32, elapsed: Duration) {
        // In small steps, or a slow frame would throw it off.
        let steps = (elapsed.as_secs_f32() / 0.004).ceil().max(1.0);
        let step = elapsed.as_secs_f32() / steps;
        for _ in 0..steps as u32 {
            self.speed += ((to - self.at) * stiffness - self.speed * damping) * step;
            self.at += self.speed * step;
        }
    }

    /// Whether it's there and stays, give or take `slack`.
    pub fn rests_at(&self, to: f32, slack: f32) -> bool {
        (to - self.at).abs() < slack && self.speed.abs() < slack * 20.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spring_gets_there_at_any_frame_rate() {
        for frame in [4, 16, 50] {
            let mut spring = Spring::new(0.0);
            for _ in 0..800 / frame {
                spring.follow(100.0, 520.0, 36.0, Duration::from_millis(frame));
                assert!(spring.at < 110.0, "{frame} ms: {}", spring.at);
            }
            assert!(spring.rests_at(100.0, 0.5), "{frame} ms: {}", spring.at);
        }
    }

    const FROM: Point = Point { x: 10.0, y: 20.0 };
    const TO: Point = Point { x: 900.0, y: 400.0 };

    #[test]
    fn starts_and_ends_where_it_should() {
        let path = Path::new(FROM, TO, Pace::Calm);
        assert_eq!(path.at(Duration::ZERO), Some(FROM));
        assert!(
            path.at(path.duration - Duration::from_millis(1))
                .unwrap()
                .distance(TO)
                < 1.0
        );
        assert_eq!(path.at(path.duration), None);
    }

    #[test]
    fn always_gets_closer() {
        let path = Path::new(FROM, TO, Pace::Calm);
        let mut left = FROM.distance(TO) + 1.0;
        for step in 0..path.duration.as_millis() as u64 / 10 {
            let now = path
                .at(Duration::from_millis(step * 10))
                .unwrap()
                .distance(TO);
            assert!(now <= left + 0.01, "step {step}: {now} after {left}");
            left = now;
        }
    }

    #[test]
    fn staying_put_is_fine() {
        let at = Path::new(TO, TO, Pace::Quick)
            .at(Duration::from_millis(25))
            .unwrap();
        assert!(at.distance(TO) < 0.01);
    }
}
