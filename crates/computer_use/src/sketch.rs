const COLUMNS: usize = 48;
const ROWS: usize = 32;
/// Points across and down each cell.
const POINTS: usize = 8;
const CELL: usize = POINTS * POINTS;
/// How far apart two shades are before they count as different.
const SHADE: u8 = 24;
/// Of a cell's points, before it counts as changed.
const CHANGED: usize = 4;

/// Roughly how a window looked, to tell whether it still shows the same page.
#[derive(Clone, Debug)]
pub(crate) struct Sketch {
    title: String,
    shades: Vec<u8>,
}

impl Sketch {
    /// `shade` gives the brightness at a point of a picture of that size.
    pub fn new(title: &str, (width, height): (u32, u32), shade: impl Fn(u32, u32) -> u8) -> Self {
        let along = |at: usize, points: usize, size: u32| {
            ((at * 2 + 1) as u64 * size as u64 / (points * 2) as u64) as u32
        };
        let mut shades = Vec::with_capacity(COLUMNS * ROWS * CELL);
        for cell in 0..COLUMNS * ROWS {
            for point in 0..CELL {
                let x = cell % COLUMNS * POINTS + point % POINTS;
                let y = cell / COLUMNS * POINTS + point / POINTS;
                shades.push(shade(
                    along(x, COLUMNS * POINTS, width),
                    along(y, ROWS * POINTS, height),
                ));
            }
        }
        Self {
            // Without counts of unread messages and marks of unsaved changes.
            title: title
                .chars()
                .filter(|letter| letter.is_alphabetic())
                .collect(),
            shades,
        }
    }

    pub fn same_title(&self, other: &Self) -> bool {
        self.title == other.title
    }

    /// Whether most of what it showed is something else by now. With another title, less is enough.
    pub fn is_other_page(&self, now: &Self) -> bool {
        let (mut changed, mut filled) = (0, 0);
        for (was, is) in self.shades.chunks(CELL).zip(now.shades.chunks(CELL)) {
            let differ = (was.iter().zip(is))
                .filter(|(was, is)| was.abs_diff(**is) > SHADE)
                .count();
            if differ >= CHANGED {
                changed += 1;
                filled += 1;
            } else if !is_plain(was) || !is_plain(is) {
                filled += 1;
            }
        }
        // An almost empty page changes a lot when an agent draws one thing on it.
        let least = COLUMNS * ROWS / if self.same_title(now) { 4 } else { 20 };
        changed >= least && changed * 2 > filled
    }
}

fn is_plain(cell: &[u8]) -> bool {
    let (least, most) = cell.iter().fold((u8::MAX, 0), |(least, most), &shade| {
        (least.min(shade), most.max(shade))
    });
    most - least <= SHADE
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (u32, u32) = (1200, 800);

    /// Lines of "text" under a toolbar, on a white page.
    fn text(title: &str, seed: u32) -> Sketch {
        Sketch::new(title, SIZE, |x, y| match (y < 60, y / 10 % 2) {
            (true, _) => (x / 20 % 2 * 200) as u8,
            (_, 0) if (x / 5 * 7919 + y / 10 * 104_729 + seed * 31) % 5 < 2 => 20,
            _ => 255,
        })
    }

    /// An empty page under a toolbar, with something drawn on it.
    fn drawn(title: &str, width: u32) -> Sketch {
        Sketch::new(title, SIZE, |x, y| match (x, y) {
            (_, ..60) => (x / 20 % 2 * 200) as u8,
            (300.., 300..600) if x < 300 + width => 180,
            _ => 255,
        })
    }

    #[test]
    fn another_page_is_told_even_by_text_alone() {
        assert!(text("Mail", 1).is_other_page(&text("Notes", 2)));
        assert!(text("Mail", 1).is_other_page(&text("Mail", 2)));
        assert!(drawn("Board", 0).is_other_page(&text("Feed", 1)));
        assert!(drawn("Board", 200).is_other_page(&drawn("Feed", 600)));
    }

    #[test]
    fn the_same_page_may_change_in_parts() {
        assert!(!text("Mail", 1).is_other_page(&text("Mail", 1)));
        assert!(!text("(2) Mail", 1).is_other_page(&text("(3) Mail", 1)));
        assert!(!drawn("Board", 0).is_other_page(&drawn("Board", 400)));
        assert!(!drawn("Board", 0).is_other_page(&drawn("Board, edited", 50)));
    }
}
