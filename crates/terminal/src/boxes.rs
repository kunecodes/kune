use std::f32::consts::FRAC_1_SQRT_2;

use gpui::{Bounds, Hsla, PathBuilder, Pixels, Point, Window, fill, point, px, size};

// Lines, blocks and prompt separators are drawn rather than typeset: they have to meet across
// cells, which a font's glyphs only do at its own line height.
pub(crate) fn is_drawn(c: char) -> bool {
    shape(c).is_some()
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Shape {
    // How thick each arm from the middle is: up, right, down, left. 0 for none, 2 for heavy.
    Lines([u8; 4]),
    // `count` dashes, across or down.
    Dashes { count: u8, down: bool, heavy: bool },
    // A rounded corner between an arm up or down and one to the left or right.
    Corner { down: bool, right: bool },
    // Left, top, right and bottom edges, in eighths of the cell.
    Block([u8; 4]),
    Shade(f32),
    // Quarters: top left, top right, bottom left, bottom right.
    Quarters([bool; 4]),
    // Pointing right or left; an outline of one if not filled.
    Arrow { right: bool, filled: bool },
}

// U+250C to U+254B: up, right, down, left.
const LINES: [&[u8; 4]; 64] = [
    b"0110", b"0210", b"0120", b"0220", b"0011", b"0012", b"0021", b"0022", b"1100", b"1200",
    b"2100", b"2200", b"1001", b"1002", b"2001", b"2002", b"1110", b"1210", b"2110", b"1120",
    b"2120", b"2210", b"1220", b"2220", b"1011", b"1012", b"2011", b"1021", b"2021", b"2012",
    b"1022", b"2022", b"0111", b"0112", b"0211", b"0212", b"0121", b"0122", b"0221", b"0222",
    b"1101", b"1102", b"1201", b"1202", b"2101", b"2102", b"2201", b"2202", b"1111", b"1112",
    b"1211", b"1212", b"2111", b"1121", b"2121", b"2112", b"2211", b"1122", b"1221", b"2212",
    b"1222", b"2122", b"2221", b"2222",
];

fn shape(c: char) -> Option<Shape> {
    let code = u32::from(c);
    let dashes = |count, from: u32| Shape::Dashes {
        count,
        down: (code - from) & 2 != 0,
        heavy: (code - from) & 1 != 0,
    };
    let quarters = |tl: u8, tr: u8, bl: u8, br: u8| {
        Shape::Quarters([tl, tr, bl, br].map(|quarter| quarter != 0))
    };
    let shape = match code {
        0x2500 => Shape::Lines([0, 1, 0, 1]),
        0x2501 => Shape::Lines([0, 2, 0, 2]),
        0x2502 => Shape::Lines([1, 0, 1, 0]),
        0x2503 => Shape::Lines([2, 0, 2, 0]),
        0x2504..=0x2507 => dashes(3, 0x2504),
        0x2508..=0x250b => dashes(4, 0x2508),
        0x250c..=0x254b => Shape::Lines(LINES[(code - 0x250c) as usize].map(|arm| arm - b'0')),
        0x254c..=0x254f => dashes(2, 0x254c),
        0x256d..=0x2570 => Shape::Corner {
            down: code <= 0x256e,
            right: matches!(code, 0x256d | 0x2570),
        },
        0x2574 => Shape::Lines([0, 0, 0, 1]),
        0x2575 => Shape::Lines([1, 0, 0, 0]),
        0x2576 => Shape::Lines([0, 1, 0, 0]),
        0x2577 => Shape::Lines([0, 0, 1, 0]),
        0x2578 => Shape::Lines([0, 0, 0, 2]),
        0x2579 => Shape::Lines([2, 0, 0, 0]),
        0x257a => Shape::Lines([0, 2, 0, 0]),
        0x257b => Shape::Lines([0, 0, 2, 0]),
        0x257c => Shape::Lines([0, 2, 0, 1]),
        0x257d => Shape::Lines([1, 0, 2, 0]),
        0x257e => Shape::Lines([0, 1, 0, 2]),
        0x257f => Shape::Lines([2, 0, 1, 0]),
        0x2580 => Shape::Block([0, 0, 8, 4]),
        0x2581..=0x2588 => Shape::Block([0, 8 - (code - 0x2580) as u8, 8, 8]),
        0x2589..=0x258f => Shape::Block([0, 0, 8 - (code - 0x2588) as u8, 8]),
        0x2590 => Shape::Block([4, 0, 8, 8]),
        0x2591 => Shape::Shade(0.25),
        0x2592 => Shape::Shade(0.5),
        0x2593 => Shape::Shade(0.75),
        0x2594 => Shape::Block([0, 0, 8, 1]),
        0x2595 => Shape::Block([7, 0, 8, 8]),
        0x2596 => quarters(0, 0, 1, 0),
        0x2597 => quarters(0, 0, 0, 1),
        0x2598 => quarters(1, 0, 0, 0),
        0x2599 => quarters(1, 0, 1, 1),
        0x259a => quarters(1, 0, 0, 1),
        0x259b => quarters(1, 1, 1, 0),
        0x259c => quarters(1, 1, 0, 1),
        0x259d => quarters(0, 1, 0, 0),
        0x259e => quarters(0, 1, 1, 0),
        0x259f => quarters(0, 1, 1, 1),
        0xe0b0..=0xe0b3 => Shape::Arrow {
            right: code <= 0xe0b1,
            filled: code & 1 == 0,
        },
        _ => return None,
    };
    Some(shape)
}

pub(crate) fn paint(c: char, cell: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let Some(shape) = shape(c) else {
        return;
    };
    let scale = window.scale_factor();
    let snap = |at: Pixels| px((f32::from(at) * scale).round() / scale);
    // On the edges of pixels, so neighbours neither overlap nor leave a gap.
    let left = snap(cell.left());
    let right = snap(cell.right());
    let top = snap(cell.top());
    let bottom = snap(cell.bottom());
    let (width, height) = (right - left, bottom - top);
    let light = px(scale.round().max(1.) / scale);
    let thickness = |weight: u8| light * f32::from(weight);
    let middle = point(
        snap(left + (width - light) / 2.) + light / 2.,
        snap(top + (height - light) / 2.) + light / 2.,
    );
    let mut rect = |from: Point<Pixels>, to: Point<Pixels>, color: Hsla| {
        let area = size(to.x - from.x, to.y - from.y);
        window.paint_quad(fill(Bounds::new(from, area), color));
    };

    match shape {
        Shape::Lines([up, over, down, back]) => {
            let across = thickness(over.max(back)) / 2.;
            let along = thickness(up.max(down)) / 2.;
            let mut vertical = |weight: u8, from: Pixels, to: Pixels| {
                if weight > 0 {
                    let half = thickness(weight) / 2.;
                    rect(
                        point(middle.x - half, from),
                        point(middle.x + half, to),
                        color,
                    );
                }
            };
            if up == down {
                vertical(up, top, bottom);
            } else {
                vertical(up, top, middle.y + across);
                vertical(down, middle.y - across, bottom);
            }
            let mut horizontal = |weight: u8, from: Pixels, to: Pixels| {
                if weight > 0 {
                    let half = thickness(weight) / 2.;
                    rect(
                        point(from, middle.y - half),
                        point(to, middle.y + half),
                        color,
                    );
                }
            };
            if over == back {
                horizontal(over, left, right);
            } else {
                horizontal(back, left, middle.x + along);
                horizontal(over, middle.x - along, right);
            }
        }
        Shape::Dashes { count, down, heavy } => {
            let half = thickness(1 + u8::from(heavy)) / 2.;
            let length = if down { height } else { width };
            let step = length / f32::from(count);
            for dash in 0..count {
                let from = step * (f32::from(dash) + 0.2);
                let to = from + step * 0.6;
                match down {
                    true => rect(
                        point(middle.x - half, top + from),
                        point(middle.x + half, top + to),
                        color,
                    ),
                    false => rect(
                        point(left + from, middle.y - half),
                        point(left + to, middle.y + half),
                        color,
                    ),
                }
            }
        }
        Shape::Corner {
            down,
            right: to_right,
        } => {
            let radius = width.min(height) / 2.;
            let (end_y, y) = match down {
                true => (bottom, middle.y + radius),
                false => (top, middle.y - radius),
            };
            let (end_x, x) = match to_right {
                true => (right, middle.x + radius),
                false => (left, middle.x - radius),
            };
            let mut path = PathBuilder::stroke(light);
            path.move_to(point(middle.x, end_y));
            path.line_to(point(middle.x, y));
            path.curve_to(point(x, middle.y), middle);
            path.line_to(point(end_x, middle.y));
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        }
        Shape::Block([x0, y0, x1, y1]) => {
            let x = |eighths: u8| left + snap(width * (f32::from(eighths) / 8.));
            let y = |eighths: u8| top + snap(height * (f32::from(eighths) / 8.));
            rect(point(x(x0), y(y0)), point(x(x1), y(y1)), color);
        }
        Shape::Shade(share) => {
            rect(point(left, top), point(right, bottom), color.opacity(share));
        }
        Shape::Quarters(quarters) => {
            let (half_x, half_y) = (left + snap(width / 2.), top + snap(height / 2.));
            let corners = [
                (point(left, top), point(half_x, half_y)),
                (point(half_x, top), point(right, half_y)),
                (point(left, half_y), point(half_x, bottom)),
                (point(half_x, half_y), point(right, bottom)),
            ];
            for ((from, to), filled) in corners.into_iter().zip(quarters) {
                if filled {
                    rect(from, to, color);
                }
            }
        }
        Shape::Arrow {
            right: to_right,
            filled,
        } => {
            // An outline's corners would stick out of the cell by half its thickness.
            let inset = if filled {
                px(0.)
            } else {
                light * FRAC_1_SQRT_2
            };
            let (base, tip) = match to_right {
                true => (left, right - inset),
                false => (right, left + inset),
            };
            let mut path = match filled {
                true => PathBuilder::fill(),
                false => PathBuilder::stroke(light),
            };
            path.move_to(point(base, top));
            path.line_to(point(tip, top + height / 2.));
            path.line_to(point(base, bottom));
            if filled {
                path.close();
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_its_characters() {
        let lines = [
            ('┌', [0, 1, 1, 0]),
            ('┘', [1, 0, 0, 1]),
            ('├', [1, 1, 1, 0]),
            ('┤', [1, 0, 1, 1]),
            ('┬', [0, 1, 1, 1]),
            ('┴', [1, 1, 0, 1]),
            ('┼', [1, 1, 1, 1]),
            ('╋', [2, 2, 2, 2]),
            ('┻', [2, 2, 0, 2]),
            ('╇', [2, 2, 1, 2]),
        ];
        for (c, arms) in lines {
            assert_eq!(shape(c), Some(Shape::Lines(arms)), "{c}");
        }
        let corner = |down, right| Some(Shape::Corner { down, right });
        assert_eq!(
            ['╭', '╮', '╯', '╰'].map(shape),
            [
                corner(true, true),
                corner(true, false),
                corner(false, false),
                corner(false, true)
            ]
        );
        assert_eq!(shape('▄'), Some(Shape::Block([0, 4, 8, 8])));
        assert_eq!(shape('█'), Some(Shape::Block([0, 0, 8, 8])));
        assert_eq!(shape('▌'), Some(Shape::Block([0, 0, 4, 8])));
        assert_eq!(shape('a'), None);
        // Left to the font.
        assert_eq!(shape('═'), None);
    }
}
