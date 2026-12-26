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

    fn plus(self, other: Self, times: f32) -> Self {
        Self {
            x: self.x + other.x * times,
            y: self.y + other.y * times,
        }
    }

    /// The direction from here to there, one long.
    fn toward(self, other: Self) -> Self {
        let distance = self.distance(other).max(f32::EPSILON);
        Self {
            x: (other.x - self.x) / distance,
            y: (other.y - self.y) / distance,
        }
    }

    fn dot(self, other: Self) -> f32 {
        self.x * other.x + self.y * other.y
    }
}

/// Many apps look at the mouse once a frame, and would miss a point that comes sooner.
pub(crate) const FRAME: f32 = 16.0;
/// Milliseconds a stroke takes for each pixel.
const STROKE_PACE: f32 = 0.3;
/// How far a curve may be from the short lines it's drawn with.
const ROUGHNESS: f32 = 0.6;
/// The cosine of how much a stroke can turn at a point without making a corner there: 50 degrees,
/// as a circle of 8 points turns 45.
const CORNER: f32 = 0.643;
/// How far from a corner or the end a stroke's last points are. Drawing apps smooth strokes, which
/// cuts those off unless the steps up to there get small.
const LAST_STEPS: [f32; 5] = [31.0, 15.0, 7.0, 3.0, 1.0];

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
    /// Straight from each point to the next, with when it gets to each, from 0 to 1.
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

    /// With the button down. Straight to a single point, and in a curve through several.
    /// `frame` is how often apps look at the mouse, in milliseconds.
    pub fn stroke(from: Point, through: &[Point], frame: f32) -> Self {
        if let [to] = through {
            // Slow enough to drag things with.
            let duration = (200.0 + from.distance(*to) * 0.4).min(600.0);
            return Self {
                shape: Shape::Stroke(vec![(from, 0.0), (*to, 1.0)]),
                duration: Duration::from_millis(duration as u64),
            };
        }
        let mut now = 0.0;
        let mut last = from;
        let mut points = vec![(from, 0.0)];
        for point in curve(from, through) {
            now += (last.distance(point) * STROKE_PACE).max(frame);
            points.push((point, now));
            last = point;
        }
        let duration = now.max(frame);
        for (_, at) in &mut points {
            *at /= duration;
        }
        Self {
            shape: Shape::Stroke(points),
            duration: Duration::from_secs_f32(duration / 1000.0),
        }
    }

    /// Whether it draws, rather than takes something somewhere.
    pub fn draws(&self) -> bool {
        matches!(&self.shape, Shape::Stroke(points) if points.len() != 2)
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
                let next = points.partition_point(|(_, at)| *at <= part);
                let (last, start) = points[next.max(1) - 1];
                let Some(&(next, end)) = points.get(next) else {
                    return Some(last);
                };
                let between = (part - start) / (end - start);
                Point {
                    x: last.x + (next.x - last.x) * between,
                    y: last.y + (next.y - last.y) * between,
                }
            }
        })
    }

    /// The corners it passes between two moments, which `at` alone could miss.
    #[cfg(any(windows, test))]
    pub fn corners(&self, since: Duration, until: Duration) -> impl Iterator<Item = Point> {
        let points = match &self.shape {
            Shape::Arc { .. } => &[][..],
            Shape::Stroke(points) => &points[..],
        };
        let gone = self.part(since)..self.part(until);
        (points.iter())
            .filter(move |(_, at)| *at > gone.start && *at <= gone.end)
            .map(|(point, _)| *point)
    }

    /// A stroke's points with when it gets to each, and more in between where they're far apart,
    /// none sooner than `frame` after the last.
    #[cfg(any(target_os = "macos", test))]
    pub fn steps(&self, frame: f32) -> Vec<(Point, Duration)> {
        let Shape::Stroke(points) = &self.shape else {
            return Vec::new();
        };
        let whole = self.duration.as_secs_f32();
        let mut steps = Vec::new();
        for pair in points.windows(2) {
            let ((from, start), (to, end)) = (pair[0], pair[1]);
            // Rounding must not cost a step.
            let count = ((end - start) * whole * 1000.0 / frame + 0.01).max(1.0) as u32;
            steps.extend((1..=count).map(|step| {
                let part = step as f32 / count as f32;
                let at = Point {
                    x: from.x + (to.x - from.x) * part,
                    y: from.y + (to.y - from.y) * part,
                };
                let when = whole * (start + (end - start) * part);
                (at, Duration::from_secs_f32(when))
            }));
        }
        steps
    }

    /// How much of the way is done.
    fn part(&self, elapsed: Duration) -> f32 {
        let t = (elapsed.as_secs_f32() / self.duration.as_secs_f32()).min(1.0);
        match &self.shape {
            Shape::Stroke(_) if self.draws() => t,
            // Minimum jerk, how hands move.
            _ => t * t * t * (10.0 - 15.0 * t + 6.0 * t * t),
        }
    }
}

/// The points after `from` of a line through all of `through`, round but for its sharp corners.
fn curve(from: Point, through: &[Point]) -> Vec<Point> {
    let mut points = vec![from];
    for &point in through {
        if points[points.len() - 1].distance(point) >= 0.5 {
            points.push(point);
        }
    }
    let count = points.len();
    if count < 2 {
        return Vec::new();
    }
    let closed = count > 3 && points[0].distance(points[count - 1]) < 4.0;
    // Which way it goes at each point, but for ends and corners.
    let ways: Vec<Option<Point>> = (0..count)
        .map(|index| {
            let (before, after) = match index {
                0 if closed => (points[count - 2], points[1]),
                0 => return None,
                index if index < count - 1 => (points[index - 1], points[index + 1]),
                _ if closed => (points[count - 2], points[1]),
                _ => return None,
            };
            let at = points[index];
            let turn = before.toward(at).dot(at.toward(after));
            // Leaning to the farther one, so that long sides stay straight.
            (turn > CORNER).then(|| before.toward(after))
        })
        .collect();

    let mut line = Vec::new();
    for index in 1..count {
        let (start, end) = (points[index - 1], points[index]);
        let (length, straight) = (start.distance(end), start.toward(end));
        // An even bend, where only one side has a way to go by.
        let mirrored = |way: Point| Point {
            x: 2.0 * way.dot(straight) * straight.x - way.x,
            y: 2.0 * way.dot(straight) * straight.y - way.y,
        };
        let (out, into) = match (ways[index - 1], ways[index]) {
            (Some(out), Some(into)) => (out, into),
            (Some(out), None) => (out, mirrored(out)),
            (None, Some(into)) => (mirrored(into), into),
            (None, None) => (straight, straight),
        };
        let bend = [out, into].map(|way| way.dot(straight).clamp(-1.0, 1.0).acos());
        let steps = (length * (bend[0] + bend[1]) / (8.0 * ROUGHNESS))
            .sqrt()
            .ceil();
        let steps = steps.clamp(1.0, 64.0);
        let (a, b) = (start.plus(out, length / 3.0), end.plus(into, -length / 3.0));
        for step in 1..steps as u32 {
            let t = step as f32 / steps;
            let left = 1.0 - t;
            let along = |start: f32, a: f32, b: f32, end: f32| {
                left.powi(3) * start
                    + 3.0 * left * left * t * a
                    + 3.0 * left * t * t * b
                    + t.powi(3) * end
            };
            line.push(Point {
                x: along(start.x, a.x, b.x, end.x),
                y: along(start.y, a.y, b.y, end.y),
            });
        }
        if index == count - 1 || ways[index].is_none() {
            let last = *line.last().unwrap_or(&from);
            let way = end.toward(last);
            let far = last.distance(end) * 0.8;
            let near = LAST_STEPS.into_iter().filter(|left| *left < far);
            line.extend(near.map(|left| end.plus(way, left)));
        }
        line.push(end);
    }
    line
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
        let path = Path::stroke(corners[0], &corners[1..], FRAME);
        assert_eq!(path.at(Duration::ZERO), Some(corners[0]));
        assert_eq!(path.end(), corners[39]);
        let mut passed = Vec::new();
        let mut last = Duration::ZERO;
        while last < path.duration {
            let now = last + Duration::from_millis(12);
            passed.extend(path.corners(last, now));
            last = now;
        }
        let mut left = passed.iter();
        assert!(
            corners[1..]
                .iter()
                .all(|corner| left.any(|point| point == corner))
        );
        let middle = Point { x: 300.0, y: 300.0 };
        let off = |point: &Point| (point.distance(middle) - 100.0).abs();
        assert!(passed.iter().all(|point| off(point) < 1.0));
    }

    #[test]
    fn a_few_points_make_a_round_curve() {
        let points: Vec<Point> = (0..=8)
            .map(|step| step as f32 / 8.0 * std::f32::consts::TAU)
            .map(|turn| Point {
                x: 100.0 * turn.cos(),
                y: 100.0 * turn.sin(),
            })
            .collect();
        for point in curve(points[0], &points[1..]) {
            let radius = point.distance(Point { x: 0.0, y: 0.0 });
            assert!((radius - 100.0).abs() < 1.5, "{radius}");
        }
    }

    #[test]
    fn corners_stay_sharp_and_sides_straight() {
        let at = |x, y| Point { x, y };
        let square = [
            at(100.0, 0.0),
            at(100.0, 100.0),
            at(0.0, 100.0),
            at(0.0, 0.0),
        ];
        for point in curve(at(0.0, 0.0), &square) {
            let on = |value: f32| value.abs() < 0.01 || (value - 100.0).abs() < 0.01;
            assert!(on(point.x) || on(point.y), "{point:?}");
        }
        // Like a keyboard seen from the front, whose corners turn 63 degrees.
        let keys = [
            at(100.0, 0.0),
            at(134.0, 68.0),
            at(-34.0, 68.0),
            at(0.0, 0.0),
        ];
        let line = curve(at(0.0, 0.0), &keys);
        assert!(
            line.iter().all(|point| (-0.01..68.01).contains(&point.y)),
            "{line:?}"
        );
        // A long side into a round corner.
        for point in curve(
            at(0.0, 0.0),
            &[at(400.0, 0.0), at(410.0, 4.0), at(414.0, 14.0)],
        ) {
            assert!(point.x > 400.0 || point.y.abs() < 3.0, "{point:?}");
        }
    }

    #[test]
    fn a_stroke_slows_down_at_its_end() {
        let path = Path::stroke(FROM, &[Point { x: 400.0, y: 200.0 }, TO], FRAME);
        let before = path.duration - Duration::from_secs_f32(FRAME / 1000.0);
        assert!(path.at(before).unwrap().distance(TO) < 3.0);
    }

    #[test]
    fn a_stroke_may_stay_or_go_back() {
        let still = Path::stroke(TO, &[TO, TO], FRAME);
        assert_eq!(still.at(still.duration / 2), Some(TO));
        let back = Path::stroke(FROM, &[TO, FROM], FRAME);
        let turned = (0..100).filter_map(|step| back.at(back.duration * step / 100));
        assert!(turned.map(|at| at.distance(TO)).any(|left| left < 10.0));
        assert_eq!(back.end(), FROM);
    }

    #[test]
    fn steps_are_never_closer_than_a_frame() {
        let corner = Point { x: 400.0, y: 20.0 };
        let path = Path::stroke(FROM, &[corner, TO], 12.0);
        let steps = path.steps(12.0);
        let mut last = Duration::ZERO;
        for (_, when) in &steps {
            assert!(
                (*when - last).as_secs_f32() > 0.0119,
                "{when:?} after {last:?}"
            );
            last = *when;
        }
        let nearest = |to: Point| {
            let far = steps.iter().map(|(at, _)| at.distance(to));
            far.fold(f32::MAX, f32::min)
        };
        assert!(nearest(corner) < 0.01 && nearest(TO) < 0.01);
        // Long sides have some in between, as apps smooth what's far apart.
        assert!(
            steps
                .iter()
                .zip(&steps[1..])
                .all(|(a, b)| a.0.distance(b.0) < 90.0)
        );
    }
}
