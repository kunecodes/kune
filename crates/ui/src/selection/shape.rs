#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
}

// Pieces never overlap, so a translucent fill stays even across them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Piece {
    // Radii: top left, top right, bottom right, bottom left.
    Run {
        rect: Rect,
        radii: [f32; 4],
    },
    // `rect` filled but for the circle of `radius` around `centre`, one of its corners: the
    // concave curve where a line's run meets a longer one.
    Fillet {
        rect: Rect,
        centre: (f32, f32),
        radius: f32,
    },
}

struct Row {
    top: f32,
    bottom: f32,
    runs: std::ops::Range<usize>,
}

// The rects (one per line) as one shape on whole pixels at `scale`: touching lines share an
// edge with no seam or overlap, outer corners round by `radius` (at most half a line), and a
// step too short for the radius takes half of it each way.
pub(super) fn pieces(rects: &[Rect], radius: f32, scale: f32) -> Vec<Piece> {
    let snap = |value: f32| (value * scale).round() / scale;
    let pixel = 1. / scale;
    let mut rects = rects.to_vec();
    rects.sort_by(|a, b| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x)));
    let mut rows: Vec<Row> = Vec::new();
    let mut runs: Vec<(f32, f32)> = Vec::new();
    for r in rects {
        let left = snap(r.x);
        let right = snap(r.x + r.width).max(left + pixel);
        let (mut top, bottom) = (snap(r.y), snap(r.y + r.height));
        match rows.last_mut() {
            Some(row) if r.y + r.height * 0.5 < row.bottom => {
                match runs.last_mut() {
                    Some(last) if left <= last.1 + pixel => last.1 = last.1.max(right),
                    _ => {
                        runs.push((left, right));
                        row.runs.end += 1;
                    }
                }
                continue;
            }
            Some(row) if top <= row.bottom + pixel => {
                row.bottom = snap((row.bottom + top) * 0.5);
                top = row.bottom;
            }
            _ => {}
        }
        if bottom > top {
            rows.push(Row {
                top,
                bottom,
                runs: runs.len()..runs.len() + 1,
            });
            runs.push((left, right));
        }
    }
    let mut pieces = Vec::with_capacity(runs.len() * 2);
    for (i, row) in rows.iter().enumerate() {
        let above = (i.checked_sub(1).map(|k| &rows[k])).filter(|above| above.bottom == row.top);
        let below = rows.get(i + 1).filter(|below| below.top == row.bottom);
        let height = row.bottom - row.top;
        let radius = radius.min(height * 0.5);
        let own = &runs[row.runs.clone()];
        for (k, &run) in own.iter().enumerate() {
            let (left, right) = run;
            let room_left = k.checked_sub(1).map_or(f32::MAX, |k| left - own[k].1);
            let room_right = own.get(k + 1).map_or(f32::MAX, |next| next.0 - right);
            let mut radii = [radius.min((right - left) * 0.5); 4];
            let corners = [(above, true), (above, false), (below, false), (below, true)];
            for (corner, (neighbour, is_left)) in corners.into_iter().enumerate() {
                let reach =
                    neighbour.and_then(|n| neighbour_reach(&runs[n.runs.clone()], run, is_left));
                match reach {
                    None => {}
                    Some(reach) if reach < 0. => radii[corner] = radii[corner].min(-reach * 0.5),
                    Some(reach) => {
                        radii[corner] = 0.;
                        let room = if is_left { room_left } else { room_right };
                        let curve = radius.min(reach * 0.5).min(room * 0.5);
                        let curve = (curve * scale).floor() / scale;
                        if curve <= 0. {
                            continue;
                        }
                        let x = if is_left { left - curve } else { right };
                        let is_top = corner < 2;
                        let y = if is_top { row.top } else { row.bottom - curve };
                        pieces.push(Piece::Fillet {
                            rect: Rect::new(x, y, curve, curve),
                            centre: (
                                if is_left { x } else { x + curve },
                                if is_top { y + curve } else { y },
                            ),
                            radius: curve,
                        });
                    }
                }
            }
            pieces.push(Piece::Run {
                rect: Rect::new(left, row.top, right - left, height),
                radii,
            });
        }
    }
    pieces
}

// How far past the run's left or right edge the first touching run of the neighbouring line
// reaches: negative if it stops short, `None` if none touches.
fn neighbour_reach(neighbours: &[(f32, f32)], run: (f32, f32), left: bool) -> Option<f32> {
    let mut touching = neighbours.iter().filter(|n| n.0 < run.1 && n.1 > run.0);
    if left {
        touching.next().map(|n| run.0 - n.0)
    } else {
        touching.next_back().map(|n| n.1 - run.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runs(pieces: &[Piece]) -> Vec<(Rect, [f32; 4])> {
        (pieces.iter())
            .filter_map(|piece| match piece {
                Piece::Run { rect, radii } => Some((*rect, *radii)),
                Piece::Fillet { .. } => None,
            })
            .collect()
    }

    #[test]
    fn a_single_line_rounds_every_corner() {
        let out = pieces(&[Rect::new(10., 0., 50., 20.)], 3., 1.);
        assert_eq!(
            out,
            [Piece::Run {
                rect: Rect::new(10., 0., 50., 20.),
                radii: [3.; 4]
            }]
        );
    }

    #[test]
    fn touching_lines_share_an_edge_and_square_their_inner_corners() {
        let out = pieces(
            &[Rect::new(40., 0., 60., 20.), Rect::new(0., 20., 100., 20.)],
            3.,
            1.,
        );
        let runs = runs(&out);
        assert_eq!(runs[0].0, Rect::new(40., 0., 60., 20.));
        assert_eq!(runs[0].1, [3., 3., 0., 0.]);
        assert_eq!(runs[1].0, Rect::new(0., 20., 100., 20.));
        assert_eq!(runs[1].1, [3., 0., 3., 3.]);
        assert!(out.contains(&Piece::Fillet {
            rect: Rect::new(37., 17., 3., 3.),
            centre: (37., 17.),
            radius: 3.,
        }));
    }

    #[test]
    fn overlapping_lines_meet_halfway() {
        let out = pieces(
            &[Rect::new(0., 0., 50., 21.), Rect::new(0., 19., 50., 20.)],
            3.,
            1.,
        );
        let runs = runs(&out);
        assert_eq!(runs[0].0.y + runs[0].0.height, 20.);
        assert_eq!(runs[1].0.y, 20.);
    }

    #[test]
    fn lines_with_a_gap_round_apart() {
        let out = pieces(
            &[Rect::new(0., 0., 50., 20.), Rect::new(0., 30., 50., 20.)],
            3.,
            1.,
        );
        assert!(runs(&out).iter().all(|(_, radii)| *radii == [3.; 4]));
    }
}
