use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, BorderStyle, Bounds, Corners, Edges, FontWeight, Hsla, IntoElement,
    ParentElement, Pixels, Rgba, SharedString, Styled, TextAlign, TextRun, Window, canvas, div,
    point, px, quad, size, transparent_black,
};
use platform::TITLE_BAR_HEIGHT;
use theme::ActiveTheme;
use ui::{MarkLine, SANS};

use crate::workbench::{GUTTER, RADIUS};

// The restart into a new version, and the end of the welcome: the panels fold into the mark, the
// new version draws the same mark in the same place, and unfolds. What's drawn depends only on the
// time, the window's size and the versions' names, so the two processes' frames match where they
// meet.

// In ms.
const FOLD: f32 = 1180.;
const LAP: f32 = 1200.;
const UNFOLD: f32 = 1250.;
// Without motion the mark and the app only fade.
const FADE_IN: f32 = 220.;
const FADE_OUT: f32 = 260.;
// For the version under the mark to change before it leaves.
const HOLD: f32 = 520.;
// After the welcome, whose mark has only just come to rest.
const BEAT: f32 = 120.;
// For the panels' contents to come up; past it the app opens with whatever is there.
const PATIENCE: f32 = 4000.;
// Until the old version's contents have faded, and its host can stop unseen.
pub const COVERED: Duration = Duration::from_millis(320);

// Of the mark: its line's width, the gap between its straight parts, and how far below its
// center the version is, in the logo's units but for the last bit.
const SCALE: f32 = 1. / 3.;
const STROKE: f32 = 60.;
const GAP: f32 = 168. - STROKE;
const BELOW: f32 = 126.;
const LABEL_GAP: f32 = 34.;
const LABEL_SIZE: f32 = 13.;
const TRACK_OPACITY: f32 = 0.16;

// The top bar and the rail, then the left, center and right panels.
const GROUPS: usize = 4;

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Fade {
    pub opacity: f32,
    pub rise: f32,
}

impl Fade {
    pub fn wrap(self, content: impl IntoElement) -> AnyElement {
        div()
            .relative()
            .top(px(self.rise))
            .size_full()
            .opacity(self.opacity)
            .child(content)
            .into_any_element()
    }
}

// The panels beside the center, as wide as they're drawn.
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct Columns {
    pub left: Pixels,
    pub right: Vec<Pixels>,
}

enum Stage {
    // The old version. `rest`: when the mark stands still for good, once that's known.
    Folding {
        since: Instant,
        rest: Option<f32>,
    },
    // The new one: still until it's `since`, and closed until `opens`.
    Unfolding {
        since: Option<Instant>,
        opens: Option<f32>,
    },
}

pub(crate) struct Transition {
    stage: Stage,
    from: SharedString,
    to: SharedString,
    hold: f32,
    faded: bool,
}

// One frame. In `folds`, `fast`, `slow` and `arc` 0 is the open app and 1 the mark.
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct Pose {
    pub groups: [Fade; GROUPS],
    folds: [f32; 3],
    fast: f32,
    slow: f32,
    arc: f32,
    lap: Option<f32>,
    label: f32,
    // From the old version's name to the new one's.
    roll: f32,
    // Instead of all the folding: how much of the still mark shows.
    faded: Option<f32>,
}

impl Pose {
    pub fn is_faded(&self) -> bool {
        self.faded.is_some()
    }
}

impl Transition {
    pub fn fold(version: SharedString, faded: bool) -> Self {
        Self {
            stage: Stage::Folding {
                since: Instant::now(),
                rest: None,
            },
            from: version.clone(),
            to: version,
            hold: HOLD,
            faded,
        }
    }

    pub fn arrive(from: SharedString, to: SharedString, faded: bool) -> Self {
        Self {
            stage: Stage::Unfolding {
                since: None,
                opens: None,
            },
            from,
            to,
            hold: HOLD,
            faded,
        }
    }

    // Unfolds the welcome's mark into the app, with no version under it.
    pub fn open() -> Self {
        Self {
            stage: Stage::Unfolding {
                since: Some(Instant::now()),
                opens: None,
            },
            from: SharedString::default(),
            to: SharedString::default(),
            hold: BEAT,
            faded: false,
        }
    }

    // How long until the mark stands still. It does from then on.
    pub fn rest(&mut self) -> Duration {
        let Stage::Folding { since, rest } = &mut self.stage else {
            return Duration::ZERO;
        };
        let now = ms(since.elapsed());
        let at = *rest.get_or_insert(match self.faded {
            true => now.max(FADE_IN),
            false => next_rest(now),
        });
        Duration::from_secs_f32((at - now).max(0.) / 1000.)
    }

    // The old version is gone: time goes on.
    pub fn go(&mut self) {
        if let Stage::Unfolding { since, .. } = &mut self.stage {
            since.get_or_insert_with(Instant::now);
        }
    }

    // `loaded`: whether the panels have something to show. `None` once it's over.
    pub fn pose(&mut self, loaded: bool) -> Option<Pose> {
        match &mut self.stage {
            Stage::Folding { since, rest } => Some(folding(ms(since.elapsed()), *rest, self.faded)),
            Stage::Unfolding { since, opens } => {
                let now = since.map_or(0., |since| ms(since.elapsed()));
                if opens.is_none() && now >= self.hold && (loaded || now >= PATIENCE) {
                    *opens = Some(now);
                }
                let open = opens.map_or(-1., |opens| now - opens);
                let whole = if self.faded { FADE_OUT } else { UNFOLD };
                (open < whole).then(|| unfolding(now, open, self.faded))
            }
        }
    }

    pub fn is_opening(&self) -> bool {
        matches!(self.stage, Stage::Unfolding { opens: Some(_), .. })
    }

    // When something covers the panels, there's nothing to unfold.
    pub fn only_fade(&mut self) {
        if !self.is_opening() {
            self.faded = true;
        }
    }

    pub fn draw(&self, pose: Pose, columns: Columns) -> impl IntoElement {
        let (from, to) = (self.from.clone(), self.to.clone());
        canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| paint(bounds, &pose, &columns, [&from, &to], window, cx),
        )
        .absolute()
        .inset_0()
    }
}

fn ms(duration: Duration) -> f32 {
    duration.as_secs_f32() * 1000.
}

// The end of the fold, or of the lap it's in.
fn next_rest(now: f32) -> f32 {
    FOLD + ((now - FOLD).max(0.) / LAP).ceil() * LAP
}

fn clamp(x: f32) -> f32 {
    x.clamp(0., 1.)
}

fn mix(a: f32, b: f32, x: f32) -> f32 {
    a + (b - a) * x
}

fn smooth(x: f32) -> f32 {
    let x = clamp(x);
    x * x * (3. - 2. * x)
}

fn in_out(x: f32) -> f32 {
    let x = clamp(x);
    match x < 0.5 {
        true => 4. * x.powi(3),
        false => 1. - (-2. * x + 2.).powi(3) / 2.,
    }
}

fn out(x: f32) -> f32 {
    1. - (1. - clamp(x)).powi(3)
}

fn each<T>(f: impl Fn(f32) -> T) -> [T; GROUPS] {
    std::array::from_fn(|i| f(i as f32))
}

fn folding(t: f32, rest: Option<f32>, faded: bool) -> Pose {
    let still = Pose {
        groups: each(|_| Fade {
            opacity: 0.,
            rise: 0.,
        }),
        folds: [1.; 3],
        fast: 1.,
        slow: 1.,
        arc: 1.,
        lap: None,
        label: 1.,
        roll: 0.,
        faded: faded.then_some(1.),
    };
    if faded {
        let shown = smooth(t / FADE_IN);
        return Pose {
            groups: each(|_| Fade {
                opacity: 1. - shown,
                rise: 0.,
            }),
            label: shown,
            faded: Some(shown),
            ..still
        };
    }
    if t >= FOLD {
        let resting = rest.is_some_and(|rest| t >= rest);
        return Pose {
            lap: (!resting).then(|| ((t - FOLD) / LAP).fract()),
            ..still
        };
    }
    Pose {
        groups: each(|i| Fade {
            opacity: 1. - smooth((t - 35. * i) / 200.),
            rise: 0.,
        }),
        folds: [0., 1., 2.].map(|i| in_out((t - 110. - 45. * i) / 480.)),
        fast: in_out((t - 400.) / 430.),
        slow: in_out((t - 440.) / 660.),
        arc: in_out((t - 700.) / 470.),
        label: smooth((t - 960.) / 220.),
        ..still
    }
}

// `o` counts from when it opens, and is negative before.
fn unfolding(t: f32, o: f32, faded: bool) -> Pose {
    let roll = in_out((t - 30.) / 360.);
    if faded {
        let shown = 1. - smooth(o / FADE_OUT);
        return Pose {
            groups: each(|_| Fade {
                opacity: 1. - shown,
                rise: 0.,
            }),
            folds: [1.; 3],
            fast: 1.,
            slow: 1.,
            arc: 1.,
            lap: None,
            label: shown,
            roll,
            faded: Some(shown),
        };
    }
    Pose {
        groups: each(|i| {
            let x = out((o - 800. - 50. * i) / 300.);
            Fade {
                opacity: x,
                rise: (1. - x) * 8.,
            }
        }),
        folds: [40., 0., 40.].map(|wait| 1. - in_out((o - 380. - wait) / 520.)),
        fast: 1. - in_out((o - 130.) / 410.),
        slow: 1. - in_out((o - 40.) / 500.),
        arc: 1. - in_out(o / 320.),
        lap: None,
        label: 1. - smooth(o / 150.),
        roll,
        faded: None,
    }
}

// The workbench's columns as the three straight parts of the mark, on their way there.
#[derive(Debug)]
struct Slice {
    bounds: Bounds<Pixels>,
    radii: Corners<Pixels>,
    fold: f32,
    // From panel to mark in color. Only thin ones light up: a wide bright panel would flash.
    tint: f32,
}

fn slices(bench: Bounds<Pixels>, pose: &Pose, columns: &Columns, mark: &MarkLine) -> [Slice; 3] {
    let f = Pixels::as_f32;
    let (x, y) = (f(bench.origin.x), f(bench.origin.y));
    let (width, height) = (f(bench.size.width), f(bench.size.height));
    let left = f(columns.left);
    let right: f32 = columns.right.iter().copied().map(f).sum();
    let center = width - left - right;
    // Parts of the center stand in for a side with nothing open.
    let parts = match (left > 0., right > 0.) {
        (true, true) => [left, center, right],
        (true, false) => [left, center / 2., center / 2.],
        (false, true) => [center / 2., center / 2., right],
        (false, false) => [center / 3.; 3],
    };
    let stroke = STROKE * SCALE;
    let r = stroke / 2.;
    let folds = pose.folds;
    let widths: [f32; 3] = std::array::from_fn(|i| mix(parts[i], stroke, folds[i]));
    // Placed from the center out with the gap between them, so they never overlap.
    let gap = GAP * SCALE;
    let middle = mix(x + parts[0], f(mark.center.x) - r, folds[1]);
    let lefts = [
        middle - gap * folds[0] - widths[0],
        middle,
        middle + widths[1] + gap * folds[2],
    ];
    let (top, bottom) = (y, y + height);
    let line = |at: f32| f(mark.place((0., at)).y);
    let (fast, slow) = (pose.fast, pose.slow);
    let spans = [
        (
            mix(top, line(144.), slow),
            mix(bottom, line(268.) + r, fast),
        ),
        (
            mix(top, line(256.) - r, fast),
            mix(bottom, line(256.) + r, fast),
        ),
        (
            mix(top, line(244.) - r, fast),
            mix(bottom, line(368.), slow),
        ),
    ];
    // The mark's two ends are cut straight.
    let cut = 1. - smooth((slow - 0.82) / 0.18);
    std::array::from_fn(|i| {
        let round = |corner: f32| mix(corner, widths[i] / 2., clamp(folds[i] * 1.4));
        let corner = f(RADIUS);
        let mut radii = Corners {
            top_left: round(if i == 0 { corner } else { 0. }),
            bottom_left: round(if i == 0 { corner } else { 0. }),
            top_right: round(if i == 2 { corner } else { 0. }),
            bottom_right: round(if i == 2 { corner } else { 0. }),
        };
        if i == 0 {
            radii.top_left *= cut;
            radii.top_right *= cut;
        }
        if i == 2 {
            radii.bottom_left *= cut;
            radii.bottom_right *= cut;
        }
        let (top, bottom) = spans[i];
        Slice {
            bounds: Bounds::new(
                point(px(lefts[i]), px(top)),
                size(px(widths[i]), px((bottom - top).max(0.))),
            ),
            radii: radii.map(|radius| px(*radius)),
            fold: folds[i],
            tint: smooth((84. - widths[i]) / 60.),
        }
    })
}

// The mark at rest, in the middle of the window.
pub(crate) fn still_mark(bounds: Bounds<Pixels>) -> MarkLine {
    MarkLine {
        center: point(
            bounds.origin.x + (bounds.size.width / 2.).round(),
            bounds.origin.y + (bounds.size.height / 2.).round() - px(8.),
        ),
        scale: px(SCALE),
    }
}

fn blend(a: Hsla, b: Hsla, x: f32) -> Hsla {
    let (a, b) = (Rgba::from(a), Rgba::from(b));
    Rgba {
        r: mix(a.r, b.r, x),
        g: mix(a.g, b.g, x),
        b: mix(a.b, b.b, x),
        a: mix(a.a, b.a, x),
    }
    .into()
}

fn paint(
    bounds: Bounds<Pixels>,
    pose: &Pose,
    columns: &Columns,
    versions: [&SharedString; 2],
    window: &mut Window,
    cx: &mut App,
) {
    let colors = cx.theme().colors.clone();
    let mark = still_mark(bounds);
    paint_label(&mark, pose, versions, colors.muted, window, cx);

    if let Some(shown) = pose.faded {
        return mark.paint((0., 1.), colors.text.opacity(shown), window);
    }
    if pose.arc == 1. && pose.slow == 1. {
        // The light runs out of the line and back in: whole at the start and end of each lap.
        return match pose.lap {
            Some(lap) if lap > 0. => {
                let (tail, head) = (smooth(lap / 0.5), smooth((lap - 0.4) / 0.5));
                mark.paint((0., 1.), colors.text.opacity(TRACK_OPACITY), window);
                mark.paint((tail, 1.), colors.text, window);
                mark.paint((0., head), colors.text, window);
            }
            _ => mark.paint((0., 1.), colors.text, window),
        };
    }

    let bench = Bounds::new(
        point(
            bounds.origin.x + TITLE_BAR_HEIGHT,
            bounds.origin.y + TITLE_BAR_HEIGHT,
        ),
        size(
            bounds.size.width - TITLE_BAR_HEIGHT - GUTTER,
            bounds.size.height - TITLE_BAR_HEIGHT - GUTTER,
        ),
    );
    for slice in slices(bench, pose, columns, &mark) {
        let fill = match slice.tint > 0. {
            true => blend(colors.border, colors.text, slice.tint),
            false => blend(colors.bg, colors.border, smooth(slice.fold * 1.25)),
        };
        let edge = clamp(slice.fold * 14.) * (1. - slice.tint);
        window.paint_quad(quad(
            slice.bounds,
            slice.radii,
            fill,
            Edges::all(px(if edge > 0. { 1. } else { 0. })),
            colors.border.opacity(edge),
            BorderStyle::Solid,
        ));
    }

    // The workbench's outline and dividers hand over to the slices' as they come apart.
    let seam = clamp(1. - pose.folds[1] * 14.);
    if seam > 0. {
        let color = colors.border.opacity(seam);
        window.paint_quad(quad(
            bench,
            Corners::all(RADIUS),
            transparent_black(),
            Edges::all(px(1.)),
            color,
            BorderStyle::Solid,
        ));
        let mut dividers = Vec::new();
        if columns.left > px(0.) {
            dividers.push(bench.left() + columns.left);
        }
        let mut right = bench.right() - px(1.);
        for width in columns.right.iter().rev() {
            right -= *width;
            dividers.push(right);
        }
        for x in dividers {
            let line = Bounds::new(
                point(x, bench.top() + px(1.)),
                size(px(1.), bench.size.height - px(2.)),
            );
            window.paint_quad(gpui::fill(line, color));
        }
    }

    if pose.arc > 0. {
        let reach = mix(MarkLine::LEG, 0.5, pose.arc);
        mark.paint((MarkLine::LEG - 0.01, reach), colors.text, window);
        mark.paint((1. - reach, 1. - MarkLine::LEG + 0.01), colors.text, window);
        for head in [reach, 1. - reach] {
            let dot = Bounds::centered_at(mark.at(head), size(mark.stroke(), mark.stroke()));
            window.paint_quad(gpui::fill(dot, colors.text).corner_radii(mark.stroke() / 2.));
        }
    }
}

// The version under the mark. Its digits roll over to the new one's.
fn paint_label(
    mark: &MarkLine,
    pose: &Pose,
    [from, to]: [&SharedString; 2],
    color: Hsla,
    window: &mut Window,
    cx: &mut App,
) {
    if pose.label <= 0. {
        return;
    }
    let size = px(LABEL_SIZE);
    let mut font = gpui::font(SANS);
    font.weight = FontWeight::MEDIUM;
    let shape = |text: &str, color: Hsla, window: &Window| {
        let run = TextRun {
            len: text.len(),
            font: font.clone(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        (window.text_system()).shape_line(SharedString::from(text.to_owned()), size, &[run], None)
    };
    let lay = |text: &str, window: &Window| {
        let mut cells = Vec::new();
        let mut at = px(0.);
        for ch in text.chars() {
            let width = shape(ch.encode_utf8(&mut [0; 4]), color, window).width();
            cells.push((ch, at));
            at += width;
        }
        for (_, x) in &mut cells {
            *x -= at / 2.;
        }
        cells
    };
    let (old, new) = (lay(from, window), lay(to, window));
    let line_height = px(LABEL_SIZE + 5.);
    let top = mark.center.y + px(BELOW * SCALE + LABEL_GAP) - line_height / 2.;
    let roll = pose.roll;
    for i in 0..old.len().max(new.len()) {
        let (was, is) = (old.get(i), new.get(i));
        let Some((a, b)) = was.or(is).zip(is.or(was)) else {
            continue;
        };
        let x = mark.center.x + px(mix(a.1.as_f32(), b.1.as_f32(), roll));
        let mut glyph = |ch: char, opacity: f32, down: f32| {
            if opacity <= 0. {
                return;
            }
            let line = shape(ch.encode_utf8(&mut [0; 4]), color.opacity(opacity), window);
            let origin = point(x, top + px(down));
            if let Err(error) = line.paint(origin, line_height, TextAlign::Left, None, window, cx) {
                tracing::debug!(%error, "couldn't draw the version");
            }
        };
        if was.map(|cell| cell.0) == is.map(|cell| cell.0) {
            glyph(a.0, pose.label, 0.);
            continue;
        }
        if let Some((ch, _)) = was {
            glyph(*ch, pose.label * (1. - roll), -9. * roll);
        }
        if let Some((ch, _)) = is {
            glyph(*ch, pose.label * roll, 9. * (1. - roll));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BENCH: Bounds<Pixels> = Bounds {
        origin: gpui::Point {
            x: px(40.),
            y: px(40.),
        },
        size: gpui::Size {
            width: px(1152.),
            height: px(752.),
        },
    };

    fn mark() -> MarkLine {
        MarkLine {
            center: point(px(600.), px(392.)),
            scale: px(SCALE),
        }
    }

    fn all_columns() -> Vec<Columns> {
        let columns = |left: f32, right: &[f32]| Columns {
            left: px(left),
            right: right.iter().map(|width| px(*width)).collect(),
        };
        vec![
            columns(256., &[420., 240.]),
            columns(256., &[240.]),
            columns(256., &[]),
            columns(0., &[420.]),
            columns(0., &[]),
        ]
    }

    #[test]
    fn both_versions_stand_still_in_the_same_frame() {
        for faded in [false, true] {
            let old = folding(FOLD + LAP, Some(FOLD + LAP), faded);
            let mut new = unfolding(0., -1., faded);
            for group in &mut new.groups {
                assert_eq!(group.opacity, 0.);
                group.rise = 0.;
            }
            assert_eq!(old, new);
        }
    }

    #[test]
    fn it_starts_and_ends_as_the_open_app() {
        let ends = [folding(0., None, false), unfolding(9e3, UNFOLD, false)];
        let shown = Fade {
            opacity: 1.,
            rise: 0.,
        };
        for pose in ends {
            assert_eq!(pose.groups, [shown; GROUPS]);
            assert_eq!((pose.folds, pose.arc), ([0.; 3], 0.));
            for columns in all_columns() {
                let slices = slices(BENCH, &pose, &columns, &mark());
                assert_eq!(slices[0].bounds.origin, BENCH.origin);
                for pair in slices.windows(2) {
                    let seam = pair[1].bounds.left() - pair[0].bounds.right();
                    assert!(seam.abs() < px(0.01), "{seam:?}");
                }
                assert!((slices[2].bounds.right() - BENCH.right()).abs() < px(0.01));
                assert!(
                    slices
                        .iter()
                        .all(|slice| slice.bounds.size.height == BENCH.size.height)
                );
            }
        }
    }

    #[test]
    fn panels_never_overlap_on_the_way() {
        for columns in all_columns() {
            for step in 0..=125 {
                let t = step as f32 * 10.;
                for pose in [folding(t, None, false), unfolding(t + HOLD, t, false)] {
                    let slices = slices(BENCH, &pose, &columns, &mark());
                    for pair in slices.windows(2) {
                        assert!(
                            pair[0].bounds.right() <= pair[1].bounds.left() + px(0.01),
                            "{t}: {pair:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn the_mark_finishes_its_lap() {
        assert_eq!(next_rest(300.), FOLD);
        assert_eq!(next_rest(FOLD), FOLD);
        assert_eq!(next_rest(FOLD + 1.), FOLD + LAP);
        assert_eq!(next_rest(FOLD + 2.5 * LAP), FOLD + 3. * LAP);
        assert_eq!(folding(FOLD, Some(FOLD), false).lap, None);
        assert!(folding(FOLD + 300., Some(FOLD + LAP), false).lap.is_some());
    }

    #[test]
    fn it_opens_once_there_is_something_to_show() {
        let mut transition = Transition::arrive("0.1.0".into(), "0.2.0".into(), false);
        assert_eq!(transition.pose(true).unwrap().roll, 0.);
        assert!(!transition.is_opening());
        transition.stage = Stage::Unfolding {
            since: Instant::now().checked_sub(Duration::from_millis(900)),
            opens: None,
        };
        assert!(transition.pose(false).is_some());
        assert!(!transition.is_opening());
        assert!(transition.pose(true).is_some());
        assert!(transition.is_opening());
        transition.stage = Stage::Unfolding {
            since: Instant::now().checked_sub(Duration::from_millis(3000)),
            opens: Some(600.),
        };
        assert_eq!(transition.pose(true), None);
    }
}
