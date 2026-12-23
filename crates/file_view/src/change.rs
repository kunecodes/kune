use std::{
    ops::Range,
    time::{Duration, Instant},
};

use similar::{Algorithm, DiffOp, capture_diff_slices_deadline};

// Past these one change covers it all: only what's in it loses its place.
const MAX_TIME: Duration = Duration::from_millis(20);
const MAX_CHANGES: usize = 50;

// Lines of the old text, and those of the new one there instead; both as bytes.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Change {
    pub old: Range<usize>,
    pub new: Range<usize>,
}

// From first to last.
pub(crate) fn changes(old: &str, new: &str) -> Vec<Change> {
    if old == new {
        return Vec::new();
    }
    let old_lines: Vec<&str> = old.split_inclusive('\n').collect();
    let new_lines: Vec<&str> = new.split_inclusive('\n').collect();
    let (old_starts, new_starts) = (starts(&old_lines), starts(&new_lines));
    let deadline = Instant::now() + MAX_TIME;
    let ops =
        capture_diff_slices_deadline(Algorithm::Myers, &old_lines, &new_lines, Some(deadline));
    let changes: Vec<Change> = (ops.iter())
        .filter(|op| !matches!(op, DiffOp::Equal { .. }))
        .map(|op| {
            let (old, new) = (op.old_range(), op.new_range());
            Change {
                old: old_starts[old.start]..old_starts[old.end],
                new: new_starts[new.start]..new_starts[new.end],
            }
        })
        .collect();
    match changes.as_slice() {
        [first, .., last] if changes.len() > MAX_CHANGES => vec![Change {
            old: first.old.start..last.old.end,
            new: first.new.start..last.new.end,
        }],
        _ => changes,
    }
}

// Of each line, and the end of the last.
fn starts(lines: &[&str]) -> Vec<usize> {
    let mut at = 0;
    let mut starts = vec![0];
    starts.extend(lines.iter().map(|line| {
        at += line.len();
        at
    }));
    starts
}

// Where `offset` in the old text went.
pub(crate) fn moved(changes: &[Change], offset: usize) -> usize {
    let past = changes.partition_point(|change| change.old.start <= offset);
    let Some(change) = past.checked_sub(1).map(|ix| &changes[ix]) else {
        return offset;
    };
    match offset.checked_sub(change.old.end) {
        Some(after) => change.new.end + after,
        None => change.new.start,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(old: &str, new: &str, changes: &[Change]) -> String {
        let mut text = old.to_owned();
        for change in changes.iter().rev() {
            text.replace_range(change.old.clone(), &new[change.new.clone()]);
        }
        text
    }

    #[test]
    fn changes_lead_to_the_new_text() {
        let many = |mark: &str| -> String {
            (0..400)
                .map(|n| format!("{n}{}\n", if n % 2 == 0 { mark } else { "" }))
                .collect()
        };
        let (many_a, many_b) = (many("a"), many("b"));
        for (old, new, count) in [
            ("same\n", "same\n", 0),
            ("", "new\n", 1),
            ("old\n", "", 1),
            ("a\nb\nc\n", "a\nx\nc\n", 1),
            ("a\nb\nc\nd", "0\na\nb\nc\nx", 2),
            ("é\n", "è", 1),
            (many_a.as_str(), many_b.as_str(), 1),
        ] {
            let changes = changes(old, new);
            assert_eq!(changes.len(), count, "{old:?} to {new:?}");
            assert_eq!(apply(old, new, &changes), new);
        }
    }

    #[test]
    fn offsets_follow_their_lines() {
        let (old, new) = ("one\ntwo\nthree\n", "zero\none\ntwo\nfour\n");
        let changes = changes(old, new);
        let moved = |offset| moved(&changes, offset);
        assert_eq!(&new[moved(4)..moved(7)], "two");
        assert_eq!(moved(0), 5);
        // What it was in is gone.
        assert_eq!(&new[moved(10)..], "four\n");
        assert_eq!(moved(old.len()), new.len());
    }
}
