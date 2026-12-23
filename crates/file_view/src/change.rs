use std::{
    ops::Range,
    time::{Duration, Instant},
};

use similar::{Algorithm, DiffOp, capture_diff_slices_deadline};

// Past these one change covers it all: only what's in it loses its place.
const MAX_TIME: Duration = Duration::from_millis(20);
const MAX_CHANGES: usize = 50;
// For merging, where a coarser answer would ask the user about lines that don't clash.
const MAX_MERGE_TIME: Duration = Duration::from_millis(200);

// Lines of the old text, and those of the new one there instead; both as bytes.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Change {
    pub old: Range<usize>,
    pub new: Range<usize>,
}

// From first to last.
pub(crate) fn changes(old: &str, new: &str) -> Vec<Change> {
    let changes = every_change(old, new, MAX_TIME);
    match changes.as_slice() {
        [first, .., last] if changes.len() > MAX_CHANGES => vec![Change {
            old: first.old.start..last.old.end,
            new: first.new.start..last.new.end,
        }],
        _ => changes,
    }
}

fn every_change(old: &str, new: &str, max_time: Duration) -> Vec<Change> {
    if old == new {
        return Vec::new();
    }
    let old_lines: Vec<&str> = old.split_inclusive('\n').collect();
    let new_lines: Vec<&str> = new.split_inclusive('\n').collect();
    let (old_starts, new_starts) = (starts(&old_lines), starts(&new_lines));
    let deadline = Instant::now() + max_time;
    let ops =
        capture_diff_slices_deadline(Algorithm::Myers, &old_lines, &new_lines, Some(deadline));
    (ops.iter())
        .filter(|op| !matches!(op, DiffOp::Equal { .. }))
        .map(|op| {
            let (old, new) = (op.old_range(), op.new_range());
            Change {
                old: old_starts[old.start]..old_starts[old.end],
                new: new_starts[new.start]..new_starts[new.end],
            }
        })
        .collect()
}

// Both sides' changes to `base`. Where they touch the same or neighboring lines it's `None`, or
// mine with `prefer_mine`.
pub(crate) fn merge(base: &str, mine: &str, theirs: &str, prefer_mine: bool) -> Option<String> {
    let ours = every_change(base, mine, MAX_MERGE_TIME);
    let others = every_change(base, theirs, MAX_MERGE_TIME);
    let (mut next_ours, mut next_other) = (0, 0);
    let mut merged = String::with_capacity(mine.len().max(theirs.len()));
    let mut at = 0;
    loop {
        let next = [ours.get(next_ours), others.get(next_other)];
        let Some(start) = next.into_iter().flatten().map(|c| c.old.start).min() else {
            break;
        };
        let mut span = start..start;
        let (first_ours, first_other) = (next_ours, next_other);
        loop {
            let ends = (next_ours, next_other);
            for (changes, next) in [(&ours, &mut next_ours), (&others, &mut next_other)] {
                while let Some(change) = changes.get(*next).filter(|c| c.old.start <= span.end) {
                    span.end = span.end.max(change.old.end);
                    *next += 1;
                }
            }
            if ends == (next_ours, next_other) {
                break;
            }
        }
        merged.push_str(&base[at..span.start]);
        at = span.end;
        let mine = side(mine, &ours[first_ours..next_ours], &span);
        let theirs = side(theirs, &others[first_other..next_other], &span);
        merged.push_str(match (mine, theirs) {
            (Some(mine), Some(theirs)) if mine != theirs && !prefer_mine => return None,
            (Some(mine), _) => mine,
            (None, theirs) => theirs.unwrap_or_default(),
        });
    }
    merged.push_str(&base[at..]);
    Some(merged)
}

// What `span` of the base became in `text`, if any of `changes`, all of them in it, did that.
fn side<'a>(text: &'a str, changes: &[Change], span: &Range<usize>) -> Option<&'a str> {
    let (first, last) = (changes.first()?, changes.last()?);
    let start = first.new.start - (first.old.start - span.start);
    let end = last.new.end + (span.end - last.old.end);
    Some(&text[start..end])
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
    fn both_sides_changes_come_together() {
        let base = "a\nb\nc\nd\ne\nf\n";
        for (mine, theirs, merged) in [
            // Only one side changed something.
            ("A\nb\nc\nd\ne\nf\n", base, Some("A\nb\nc\nd\ne\nf\n")),
            (base, "", Some("")),
            // Apart, with lines more and fewer.
            (
                "0\na\nb\nc\nd\ne\nf\n",
                "a\nb\nc\ne\nF",
                Some("0\na\nb\nc\ne\nF"),
            ),
            (
                "a\nb\nd\ne\nf\ng",
                "A\nb\nc\nd\ne\nf\n",
                Some("A\nb\nd\ne\nf\ng"),
            ),
            // The same on both.
            (
                "a\nX\nc\nd\ne\n",
                "a\nX\nc\nd\ne\nf\n",
                Some("a\nX\nc\nd\ne\n"),
            ),
            // On the same line, next to each other, in the same place.
            ("a\nX\nc\nd\ne\nf\n", "a\nY\nc\nd\ne\nf\n", None),
            ("a\nX\nc\nd\ne\nf\n", "a\nb\nY\nd\ne\nf\n", None),
            ("a\nX\nb\nc\nd\ne\nf\n", "a\nY\nb\nc\nd\ne\nf\n", None),
        ] {
            let got = merge(base, mine, theirs, false);
            assert_eq!(got.as_deref(), merged, "{mine:?} and {theirs:?}");
            assert_eq!(merge(base, theirs, mine, false), got, "either way");
        }
        // Mine where they clash, theirs everywhere else.
        let mine = "a\nX\nc\nd\ne\nf\n";
        let theirs = "a\nY\nc\nd\ne\nF\n";
        let merged = merge(base, mine, theirs, true);
        assert_eq!(merged.as_deref(), Some("a\nX\nc\nd\ne\nF\n"));
    }

    #[test]
    fn merging_never_loses_a_line() {
        let mut state = 7_u32;
        let mut random = |below: u32| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (state >> 16) % below
        };
        for _ in 0..2_000 {
            let base: Vec<String> = (0..random(12)).map(|n| format!("{n}\n")).collect();
            let mut edited = |name: &str| {
                let mut lines = base.clone();
                for n in 0..random(4) {
                    let at = random(lines.len() as u32 + 1) as usize;
                    match random(2) {
                        0 => lines.insert(at, format!("{name}{n}\n")),
                        _ if at < lines.len() => drop(lines.remove(at)),
                        _ => {}
                    }
                }
                lines
            };
            let (mine, theirs) = (edited("m"), edited("t"));
            let (base_text, mine_text, theirs_text) =
                (base.concat(), mine.concat(), theirs.concat());
            let kept = merge(&base_text, &mine_text, &theirs_text, true).unwrap();
            for line in mine.iter().filter(|line| line.starts_with('m')) {
                assert!(kept.contains(line.as_str()), "{base:?} {mine:?} {theirs:?}");
            }
            if let Some(merged) = merge(&base_text, &mine_text, &theirs_text, false) {
                assert_eq!(merged, kept);
                let new = mine
                    .iter()
                    .chain(&theirs)
                    .filter(|line| !base.contains(line));
                for line in new {
                    assert!(
                        merged.contains(line.as_str()),
                        "{base:?} {mine:?} {theirs:?}"
                    );
                }
            }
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
