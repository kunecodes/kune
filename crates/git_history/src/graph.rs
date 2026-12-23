use gpui::{
    Bounds, Hsla, IntoElement, PathBuilder, Pixels, Styled, Window, canvas, fill, point, px, size,
};
use protocol::GitCommit;
use theme::Theme;

const LANE: f32 = 12.;
// Puts the first lane under the header's icons, and the text after a single one under its names.
const EDGE: f32 = 13.;
const AFTER: f32 = 7.;
const DOT: f32 = 4.;
const STROKE: Pixels = px(1.5);
// Further ones are drawn on top of each other, or they'd leave no room for the text.
const MAX_LANES: usize = 6;

// A commit's row: the lane its dot is in, and the lines that cross the row.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Row {
    pub lane: usize,
    pub color: usize,
    pub lines: Vec<Line>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Line {
    pub kind: LineKind,
    pub lane: usize,
    pub color: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum LineKind {
    // From the row above to the row below.
    Through,
    // From a child above to the dot.
    Child,
    // From the dot to a parent below.
    Parent,
}

// Takes children before their parents. Each lane waits for a commit. That one takes the first lane
// that waits for it, where the others end, and leaves it to its first parent, so a branch goes
// straight down to where it started.
pub(crate) fn rows<'a>(commits: impl IntoIterator<Item = &'a GitCommit>) -> Vec<Row> {
    let mut lanes: Vec<Option<(&str, usize)>> = Vec::new();
    let mut colors = 0;
    let mut new_color = || {
        colors += 1;
        colors - 1
    };
    let waiting = |lanes: &[Option<(&str, usize)>], id: &str| {
        (lanes.iter()).position(|lane| lane.is_some_and(|(waited, _)| waited == id))
    };
    let free = |lanes: &mut Vec<Option<(&'a str, usize)>>| {
        lanes.iter().position(Option::is_none).unwrap_or_else(|| {
            lanes.push(None);
            lanes.len() - 1
        })
    };
    (commits.into_iter())
        .map(|commit| {
            let mut lines: Vec<Line> = (lanes.iter().enumerate())
                .filter_map(|(lane, waits)| {
                    waits.map(|(waited, color)| Line {
                        kind: match waited == commit.id {
                            true => LineKind::Child,
                            false => LineKind::Through,
                        },
                        lane,
                        color,
                    })
                })
                .collect();
            let lane = waiting(&lanes, &commit.id).unwrap_or_else(|| free(&mut lanes));
            let color = lanes[lane].map_or_else(&mut new_color, |(_, color)| color);
            for lane in &mut lanes {
                lane.take_if(|(waited, _)| *waited == commit.id);
            }
            for (nth, parent) in commit.parents.iter().enumerate() {
                let waits = waiting(&lanes, parent).filter(|_| nth > 0);
                let (to, line_color) = match waits {
                    Some(to) => (to, lanes[to].map_or(color, |(_, color)| color)),
                    None => {
                        let (to, color) = match nth {
                            0 => (lane, color),
                            _ => (free(&mut lanes), new_color()),
                        };
                        lanes[to] = Some((parent, color));
                        (to, color)
                    }
                };
                lines.push(Line {
                    kind: LineKind::Parent,
                    lane: to,
                    color: line_color,
                });
            }
            while lanes.last().is_some_and(Option::is_none) {
                lanes.pop();
            }
            Row { lane, color, lines }
        })
        .collect()
}

// Room for the lanes of all the rows, so their texts line up.
pub(crate) fn width(rows: &[Row]) -> Pixels {
    let lanes = (rows.iter())
        .flat_map(|row| (row.lines.iter().map(|line| line.lane)).chain([row.lane]))
        .max()
        .map_or(1, |lane| lane + 1);
    px(EDGE + AFTER + LANE * (lanes.min(MAX_LANES) - 1) as f32)
}

pub(crate) fn color(ix: usize, theme: &Theme) -> Hsla {
    let colors = &theme.terminal;
    let all = [
        colors.blue,
        colors.magenta,
        colors.green,
        colors.yellow,
        colors.cyan,
        colors.red,
    ];
    all[ix % all.len()]
}

// `hollow`: only a ring, filled with the color behind it.
pub(crate) fn draw(row: &Row, hollow: Option<Hsla>, theme: &Theme) -> impl IntoElement + use<> {
    let dot = (row.lane, color(row.color, theme));
    let lines: Vec<(LineKind, usize, Hsla)> = (row.lines.iter())
        .map(|line| (line.kind, line.lane, color(line.color, theme)))
        .collect();
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            for (kind, lane, color) in lines {
                paint_line(kind, lane, dot.0, color, bounds, window);
            }
            paint_dot(dot, hollow, bounds, window);
        },
    )
    .size_full()
}

fn x(lane: usize, bounds: Bounds<Pixels>) -> Pixels {
    bounds.left() + px(EDGE + LANE * lane.min(MAX_LANES - 1) as f32)
}

fn paint_line(
    kind: LineKind,
    lane: usize,
    dot: usize,
    color: Hsla,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    let (top, middle, bottom) = (bounds.top(), bounds.center().y, bounds.bottom());
    let (at, dot) = (x(lane, bounds), x(dot, bounds));
    let mut path = PathBuilder::stroke(STROKE);
    match kind {
        LineKind::Through => {
            path.move_to(point(at, top));
            path.line_to(point(at, bottom));
        }
        LineKind::Child if at == dot => {
            path.move_to(point(at, top));
            path.line_to(point(at, middle));
        }
        LineKind::Child => {
            path.move_to(point(at, top));
            let half = (top + middle) / 2.;
            path.cubic_bezier_to(point(dot, middle), point(at, half), point(dot, half));
        }
        LineKind::Parent if at == dot => {
            path.move_to(point(at, middle));
            path.line_to(point(at, bottom));
        }
        LineKind::Parent => {
            path.move_to(point(dot, middle));
            let half = (middle + bottom) / 2.;
            path.cubic_bezier_to(point(at, bottom), point(dot, half), point(at, half));
        }
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

fn paint_dot(
    (lane, color): (usize, Hsla),
    hollow: Option<Hsla>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    let radius = px(DOT);
    let center = point(x(lane, bounds), bounds.center().y);
    let circle = Bounds::new(
        point(center.x - radius, center.y - radius),
        size(radius * 2., radius * 2.),
    );
    let dot = fill(circle, hollow.unwrap_or(color))
        .corner_radii(radius)
        .border_widths(STROKE)
        .border_color(color);
    window.paint_quad(dot);
}

#[cfg(test)]
mod tests {
    use protocol::Timestamp;

    use super::*;

    // Each as its ID, and its parents' after it.
    fn drawn(commits: &[&str]) -> Vec<Row> {
        let commits: Vec<GitCommit> = (commits.iter())
            .map(|commit| {
                let mut ids = commit.split(' ').map(str::to_owned);
                GitCommit {
                    id: ids.next().unwrap(),
                    parents: ids.collect(),
                    author: String::new(),
                    authored_at: Timestamp(0),
                    refs: Vec::new(),
                    subject: String::new(),
                    unpushed: false,
                }
            })
            .collect();
        rows(&commits)
    }

    fn lanes(row: &Row, kind: LineKind) -> Vec<usize> {
        (row.lines.iter().filter(|line| line.kind == kind))
            .map(|line| line.lane)
            .collect()
    }

    #[test]
    fn a_straight_history_is_one_line() {
        let rows = drawn(&["c b", "b a", "a"]);
        assert!(rows.iter().all(|row| (row.lane, row.color) == (0, 0)));
        assert_eq!(rows[0].lines.len(), 1);
        assert_eq!(lanes(&rows[0], LineKind::Parent), [0]);
        assert_eq!(rows[1].lines.len(), 2);
        assert_eq!(rows[2].lines.len(), 1);
        assert_eq!(lanes(&rows[2], LineKind::Child), [0]);
        assert_eq!(width(&rows), px(EDGE + AFTER));
    }

    #[test]
    fn a_merged_branch_leaves_and_comes_back() {
        let rows = drawn(&["m a s", "s b", "a b", "b", "x"]);
        assert_eq!(lanes(&rows[0], LineKind::Parent), [0, 1]);
        assert_eq!(rows[1].lane, 1);
        assert_ne!(rows[1].color, rows[0].color);
        assert_eq!(lanes(&rows[1], LineKind::Through), [0]);
        assert_eq!(lanes(&rows[1], LineKind::Parent), [1]);
        assert_eq!(rows[2].lane, 0);
        assert_eq!(lanes(&rows[2], LineKind::Parent), [0]);
        assert_eq!(rows[3].lane, 0);
        assert_eq!(rows[3].color, rows[0].color);
        assert_eq!(lanes(&rows[3], LineKind::Child), [0, 1]);
        assert_eq!(rows[4].lane, 0, "a lane is used again");
        assert_eq!(width(&rows), px(EDGE + AFTER + LANE));
    }

    #[test]
    fn every_line_goes_on_in_the_next_row() {
        let rows = drawn(&[
            "h g f", "z e", "g d e", "f c", "e c", "d b", "c b a", "b a", "a",
        ]);
        for pair in rows.windows(2) {
            let below = |row: &Row| {
                let mut lanes =
                    [lanes(row, LineKind::Through), lanes(row, LineKind::Parent)].concat();
                lanes.sort_unstable();
                lanes.dedup();
                lanes
            };
            let mut above = [
                lanes(&pair[1], LineKind::Through),
                lanes(&pair[1], LineKind::Child),
            ]
            .concat();
            above.sort_unstable();
            assert_eq!(below(&pair[0]), above);
        }
        assert_eq!(lanes(&rows[8], LineKind::Parent), Vec::<usize>::new());
    }

    #[test]
    fn many_branches_dont_push_the_text_away() {
        let tips: Vec<String> = (0..40).map(|n| format!("t{n} p{n}")).collect();
        let tips: Vec<&str> = tips.iter().map(String::as_str).collect();
        let rows = drawn(&tips);
        assert_eq!(rows[39].lane, 39);
        assert_eq!(width(&rows), px(EDGE + AFTER + LANE * 5.));
    }
}
