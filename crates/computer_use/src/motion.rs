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
}

/// A hand's way over the screen.
#[derive(Clone, Debug)]
pub(crate) struct Path {
    shape: Shape,
    pub duration: Duration,
}

#[derive(Clone, Debug)]
enum Shape {
    /// Slightly bent.
    Arc { from: Point, bend: Point, to: Point },
    /// Straight from each point to the next, with how far along each one is.
    Stroke(Vec<(Point, f32)>),
}

impl Path {
    pub fn new(from: Point, to: Point, pace: Pace) -> Self {
        let distance = from.distance(to);
        let arc = (distance * 0.12).min(70.0);
        let (dx, dy) = if distance > 0.0 {
            ((to.x - from.x) / distance, (to.y - from.y) / distance)
        } else {
            (0.0, 0.0)
        };
        let bend = Point {
            x: (from.x + to.x) / 2.0 + dy * arc,
            y: (from.y + to.y) / 2.0 - dx * arc,
        };
        Self {
            shape: Shape::Arc { from, bend, to },
            duration: Duration::from_millis(match pace {
                Pace::Quick => (50.0 + distance * 0.08).min(130.0),
                Pace::Calm => (90.0 + distance * 0.15).min(280.0),
            } as u64),
        }
    }

    /// With the button down, and slow enough for an app to follow.
    pub fn stroke(from: Point, through: &[Point]) -> Self {
        let mut length = 0.0;
        let mut last = from;
        let mut points = vec![(from, 0.0)];
        for &point in through {
            length += last.distance(point);
            points.push((point, length));
            last = point;
        }
        // Many apps look at the mouse once a frame, and would cut a corner that comes in between.
        let (longest, corners) = match through.len() {
            0 | 1 => (600.0, 0.0),
            corners => (4_000.0, corners as f32 * 24.0),
        };
        Self {
            shape: Shape::Stroke(points),
            duration: Duration::from_millis((200.0 + length * 0.4).min(longest).max(corners) as u64),
        }
    }

    pub fn end(&self) -> Point {
        match &self.shape {
            Shape::Arc { to, .. } => *to,
            Shape::Stroke(points) => points[points.len() - 1].0,
        }
    }

    /// `None` once it has arrived.
    pub fn at(&self, elapsed: Duration) -> Option<Point> {
        if elapsed >= self.duration {
            return None;
        }
        let part = self.part(elapsed);
        Some(match &self.shape {
            Shape::Arc { from, bend, to } => {
                let along = |from: f32, bend: f32, to: f32| {
                    (1.0 - part).powi(2) * from
                        + 2.0 * (1.0 - part) * part * bend
                        + part * part * to
                };
                Point {
                    x: along(from.x, bend.x, to.x),
                    y: along(from.y, bend.y, to.y),
                }
            }
            Shape::Stroke(points) => {
                let gone = part * points[points.len() - 1].1;
                let next = points.partition_point(|(_, at)| *at <= gone);
                let (last, start) = points[next.max(1) - 1];
                let Some(&(next, end)) = points.get(next) else {
                    return Some(last);
                };
                let between = (gone - start) / (end - start);
                Point {
                    x: last.x + (next.x - last.x) * between,
                    y: last.y + (next.y - last.y) * between,
                }
            }
        })
    }

    /// The corners it passes between two moments, which `at` alone could miss.
    pub fn corners(&self, since: Duration, until: Duration) -> impl Iterator<Item = Point> {
        let (points, length) = match &self.shape {
            Shape::Arc { .. } => (&[][..], 0.0),
            Shape::Stroke(points) => (&points[..], points[points.len() - 1].1),
        };
        let gone = self.part(since) * length..self.part(until) * length;
        (points.iter())
            .filter(move |(_, at)| *at > gone.start && *at <= gone.end)
            .map(|(point, _)| *point)
    }

    /// How much of the way is done.
    fn part(&self, elapsed: Duration) -> f32 {
        let t = (elapsed.as_secs_f32() / self.duration.as_secs_f32()).min(1.0);
        match &self.shape {
            Shape::Stroke(points) if points.len() > 2 => t,
            // Minimum jerk, how hands move.
            _ => t * t * t * (10.0 - 15.0 * t + 6.0 * t * t),
        }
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

    #[test]
    fn a_stroke_passes_every_corner() {
        let corners: Vec<Point> = (0..40)
            .map(|step| step as f32 / 40.0 * std::f32::consts::TAU)
            .map(|turn| Point {
                x: 300.0 + 100.0 * turn.cos(),
                y: 300.0 + 100.0 * turn.sin(),
            })
            .collect();
        let path = Path::stroke(FROM, &corners);
        assert_eq!(path.at(Duration::ZERO), Some(FROM));
        assert_eq!(path.end(), corners[39]);
        let mut passed = Vec::new();
        let mut last = Duration::ZERO;
        while last < path.duration {
            let now = last + Duration::from_millis(12);
            passed.extend(path.corners(last, now));
            last = now;
        }
        assert_eq!(passed, corners);
    }

    #[test]
    fn a_stroke_may_stay_or_go_back() {
        let still = Path::stroke(TO, &[TO, TO]);
        assert_eq!(still.at(still.duration / 2), Some(TO));
        let back = Path::stroke(FROM, &[TO, FROM]);
        assert!(back.at(back.duration / 2).unwrap().distance(TO) < 5.0);
        assert_eq!(back.end(), FROM);
    }
}
