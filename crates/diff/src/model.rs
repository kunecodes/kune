use std::{borrow::Cow, ops::Range, time::Duration};

use gpui::{ScrollHandle, SharedString};
use markdown::{Token, highlight_code};
use similar::{Algorithm, ChangeTag, DiffOp, TextDiff, capture_diff_slices};
use ui::TextSelection;

const CONTEXT: usize = 3;
// Past this the rest counts as replaced, so a huge rewrite can't hang the UI.
const TIMEOUT: Duration = Duration::from_millis(200);
// How much of two lines must match for one to be an edit of the other.
const ALIKE: f32 = 0.5;
// Replaced blocks with more line pairs than this aren't searched for edited lines.
const MAX_PAIRS: usize = 2_500;
// Sources up to this many lines are highlighted on the spot, which takes a frame or less.
const HIGHLIGHT_NOW: usize = 40;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LineKind {
    Context,
    Added,
    Removed,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Line {
    pub kind: LineKind,
    /// Its line in the old file if removed, else in the new one. `None` for snippets, whose
    /// place in the file isn't known.
    pub number: Option<usize>,
    pub text: SharedString,
    pub tokens: Vec<(Range<usize>, Token)>,
    /// The words that changed, when the line is an edited version of another.
    pub changed: Vec<Range<usize>>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Hunk {
    /// Unchanged lines left out since the hunk before. `None` if unknown, 0 for the first hunk.
    pub skipped: Option<usize>,
    pub lines: Vec<Line>,
}

/// One file's changes, worked out once; keep it across renders. Long ones start out without
/// their syntax colors, see `take_highlighting`.
pub struct Diff {
    pub(crate) hunks: Vec<Hunk>,
    pub(crate) created: bool,
    pub(crate) scroll: ScrollHandle,
    pub(crate) selection: TextSelection,
    added: usize,
    removed: usize,
    highlighting: Option<Highlighting>,
}

impl Diff {
    /// Two versions of a whole file. `path` picks the language.
    pub fn between(path: &str, old: &str, new: &str) -> Self {
        let (hunks, source) = hunks(path, old, new, true);
        Self::new(hunks, vec![source], false)
    }

    /// Replaced snippets (`old`, `new`) of a file, in order, without line numbers.
    pub fn snippets<'a>(path: &str, edits: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        let mut all = Vec::new();
        let mut sources = Vec::new();
        for (old, new) in edits {
            let (mut hunks, source) = hunks(path, old, new, false);
            sources.push(source);
            if let Some(first) = hunks.first_mut()
                && !all.is_empty()
            {
                first.skipped = None;
            }
            all.extend(hunks);
        }
        Self::new(all, sources, false)
    }

    /// A new file: every line is added, so the view doesn't tint them.
    pub fn created(path: &str, text: &str) -> Self {
        let (hunks, source) = hunks(path, "", text, true);
        Self::new(hunks, vec![source], true)
    }

    fn new(hunks: Vec<Hunk>, sources: Vec<Source>, created: bool) -> Self {
        let count = |kind| {
            (hunks.iter().flat_map(|hunk| &hunk.lines))
                .filter(|line| line.kind == kind)
                .count()
        };
        let size: usize = (sources.iter())
            .map(|source| source.old.lines().count() + source.new.lines().count())
            .sum();
        let mut diff = Self {
            added: count(LineKind::Added),
            removed: count(LineKind::Removed),
            hunks,
            created,
            scroll: ScrollHandle::new(),
            selection: TextSelection::default(),
            highlighting: Some(Highlighting(sources)),
        };
        if size <= HIGHLIGHT_NOW
            && let Some(highlighting) = diff.take_highlighting()
        {
            diff.set_highlights(highlighting.run());
        }
        diff
    }

    /// A long diff's highlighting, left to run on another thread; what it returns goes to
    /// `set_highlights`. `None` if it's done or taken.
    pub fn take_highlighting(&mut self) -> Option<Highlighting> {
        self.highlighting.take()
    }

    pub fn set_highlights(&mut self, highlights: Highlights) {
        let lines = self.hunks.iter_mut().flat_map(|hunk| &mut hunk.lines);
        for (line, tokens) in lines.zip(highlights.0) {
            line.tokens = tokens;
        }
    }

    pub fn hunks(&self) -> &[Hunk] {
        &self.hunks
    }

    pub fn added(&self) -> usize {
        self.added
    }

    pub fn removed(&self) -> usize {
        self.removed
    }

    /// The code as a selection copies it, down to the first `max_lines`.
    pub fn text(&self, max_lines: Option<usize>) -> String {
        let lines: Vec<&str> = (self.hunks.iter().flat_map(|hunk| &hunk.lines))
            .take(max_lines.unwrap_or(usize::MAX))
            .map(|line| line.text.as_ref())
            .collect();
        lines.join("\n")
    }
}

/// Whether a `Diff` of the two has anything to show.
pub fn differs(old: &str, new: &str) -> bool {
    terminated(old) != terminated(new)
}

/// How many lines a `Diff` of the two adds and removes, without making one.
pub fn line_changes(old: &str, new: &str) -> (usize, usize) {
    let (old, new) = (terminated(old), terminated(new));
    let diff = by_line(&old, &new);
    (diff.ops().iter())
        .filter(|op| !matches!(op, DiffOp::Equal { .. }))
        .fold((0, 0), |(added, removed), op| {
            (added + op.new_range().len(), removed + op.old_range().len())
        })
}

/// Lines, from 0, that were replaced by others. Either side can be empty: lines only added or only
/// removed.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Change {
    pub old: Range<usize>,
    pub new: Range<usize>,
}

/// Where the two differ, first to last. Blocking: up to `TIMEOUT`.
pub fn changes(old: &str, new: &str) -> Vec<Change> {
    let (old, new) = (terminated(old), terminated(new));
    let mut changes: Vec<Change> = Vec::new();
    for op in by_line(&old, &new).ops() {
        if matches!(op, DiffOp::Equal { .. }) {
            continue;
        }
        let (old, new) = (op.old_range(), op.new_range());
        match changes.last_mut() {
            Some(last) if last.old.end == old.start && last.new.end == new.start => {
                last.old.end = old.end;
                last.new.end = new.end;
            }
            _ => changes.push(Change { old, new }),
        }
    }
    changes
}

fn by_line<'a>(old: &'a str, new: &'a str) -> TextDiff<'a, 'a, str> {
    TextDiff::configure()
        .algorithm(Algorithm::Patience)
        .indent_heuristic(true)
        .timeout(TIMEOUT)
        .diff_lines(old, new)
}

fn language(path: &str) -> &str {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    name.rsplit_once('.')
        .map_or(name, |(_, extension)| extension)
}

// Without it, "a" → "a\nb" would replace the first line: "a" isn't "a\n".
fn terminated(text: &str) -> Cow<'_, str> {
    match text.is_empty() || text.ends_with('\n') {
        true => text.into(),
        false => format!("{text}\n").into(),
    }
}

type Tokens = Vec<(Range<usize>, Token)>;

pub struct Highlighting(Vec<Source>);

/// Each line's tokens, in order across the hunks.
pub struct Highlights(Vec<Tokens>);

impl Highlighting {
    pub fn run(self) -> Highlights {
        Highlights(self.0.iter().flat_map(Source::tokens).collect())
    }
}

// Both texts are highlighted as a whole, so strings and comments spanning lines come out
// right, and then cut into the diff's lines.
struct Source {
    language: String,
    old: String,
    new: String,
    // Where each line is: in `old` if removed, else in `new`.
    lines: Vec<(LineKind, Range<usize>)>,
}

impl Source {
    fn tokens(&self) -> Vec<Tokens> {
        let old = highlight_code(&self.language, &self.old);
        let new = highlight_code(&self.language, &self.new);
        (self.lines.iter())
            .map(|(kind, line)| match kind {
                LineKind::Removed => cut(&old, line),
                LineKind::Context | LineKind::Added => cut(&new, line),
            })
            .collect()
    }
}

fn cut(tokens: &Tokens, line: &Range<usize>) -> Tokens {
    let first = tokens.partition_point(|(range, _)| range.end <= line.start);
    (tokens[first..].iter())
        .take_while(|(range, _)| range.start < line.end)
        .map(|(range, token)| {
            let start = range.start.max(line.start) - line.start;
            (start..range.end.min(line.end) - line.start, *token)
        })
        .collect()
}

fn starts<'a>(lines: impl Iterator<Item = &'a str>) -> Vec<usize> {
    let mut end = 0;
    lines
        .map(|line| {
            let start = end;
            end += line.len();
            start
        })
        .collect()
}

fn hunks(path: &str, old: &str, new: &str, numbered: bool) -> (Vec<Hunk>, Source) {
    let (old, new) = (terminated(old), terminated(new));
    let diff = by_line(&old, &new);
    let old_starts = starts(diff.iter_old_slices());
    let new_starts = starts(diff.iter_new_slices());

    let mut hunks = Vec::new();
    let mut places = Vec::new();
    let mut last_end = 0;
    for group in diff.grouped_ops(CONTEXT) {
        let (Some(first), Some(last)) = (group.first(), group.last()) else {
            continue;
        };
        let skipped = match hunks.is_empty() {
            true => 0,
            false => first.new_range().start - last_end,
        };
        last_end = last.new_range().end;
        let mut lines = Vec::new();
        for op in &group {
            let (old_range, new_range) = (op.old_range(), op.new_range());
            let (mut old_changed, mut new_changed) = match op {
                DiffOp::Replace { .. } => edited(
                    &old_range
                        .clone()
                        .filter_map(|ix| diff.old_slice(ix))
                        .collect::<Vec<_>>(),
                    &new_range
                        .clone()
                        .filter_map(|ix| diff.new_slice(ix))
                        .collect::<Vec<_>>(),
                ),
                _ => Default::default(),
            };
            for change in diff.iter_changes(op) {
                let (kind, starts, index) =
                    match (change.tag(), change.old_index(), change.new_index()) {
                        (ChangeTag::Equal, _, Some(ix)) => (LineKind::Context, &new_starts, ix),
                        (ChangeTag::Insert, _, Some(ix)) => (LineKind::Added, &new_starts, ix),
                        (ChangeTag::Delete, Some(ix), _) => (LineKind::Removed, &old_starts, ix),
                        _ => continue,
                    };
                let changed = match kind {
                    LineKind::Context => None,
                    LineKind::Added => new_changed.get_mut(index - new_range.start),
                    LineKind::Removed => old_changed.get_mut(index - old_range.start),
                };
                let text = change.value().trim_end_matches(['\n', '\r']);
                places.push((kind, starts[index]..starts[index] + text.len()));
                lines.push(Line {
                    kind,
                    number: numbered.then_some(index + 1),
                    tokens: Vec::new(),
                    changed: changed.map(std::mem::take).unwrap_or_default(),
                    text: text.to_owned().into(),
                });
            }
        }
        hunks.push(Hunk {
            skipped: Some(skipped),
            lines,
        });
    }
    let source = Source {
        language: language(path).to_owned(),
        old: old.into_owned(),
        new: new.into_owned(),
        lines: places,
    };
    (hunks, source)
}

type Ranges = Vec<Range<usize>>;

// Pairs each removed line with the added one most like it, in order, for the words that changed
// between them. Lines without a match have none: their tint already says they're new or gone.
fn edited(old: &[&str], new: &[&str]) -> (Vec<Ranges>, Vec<Ranges>) {
    let mut old_changed = vec![Vec::new(); old.len()];
    let mut new_changed = vec![Vec::new(); new.len()];
    if old.len() * new.len() > MAX_PAIRS {
        return (old_changed, new_changed);
    }
    let mut next = 0;
    for (old_ix, old_line) in old.iter().enumerate() {
        let mut best: Option<(f32, usize, Ranges, Ranges)> = None;
        for (new_ix, new_line) in new.iter().enumerate().skip(next) {
            let (alike, old_words, new_words) = compare(old_line.trim_end(), new_line.trim_end());
            if alike >= ALIKE && best.as_ref().is_none_or(|(most, ..)| alike > *most) {
                best = Some((alike, new_ix, old_words, new_words));
            }
        }
        if let Some((_, new_ix, old_words, new_words)) = best {
            old_changed[old_ix] = old_words;
            new_changed[new_ix] = new_words;
            next = new_ix + 1;
        }
    }
    (old_changed, new_changed)
}

// How much two lines share (0 to 1, spaces aside) and what differs in each.
fn compare(old: &str, new: &str) -> (f32, Ranges, Ranges) {
    let (old_words, new_words) = (words(old), words(new));
    let weight = |word: &&str| {
        if word.trim().is_empty() {
            0
        } else {
            word.len()
        }
    };
    let total: usize = old_words.iter().chain(&new_words).map(weight).sum();
    let (mut shared, mut old_at, mut new_at) = (0, 0, 0);
    let (mut old_changed, mut new_changed) = (Vec::new(), Vec::new());
    for op in capture_diff_slices(Algorithm::Myers, &old_words, &new_words) {
        let (old_part, new_part) = (&old_words[op.old_range()], &new_words[op.new_range()]);
        let old_end = old_at + old_part.iter().map(|word| word.len()).sum::<usize>();
        let new_end = new_at + new_part.iter().map(|word| word.len()).sum::<usize>();
        if let DiffOp::Equal { .. } = op {
            shared += old_part.iter().map(weight).sum::<usize>();
        } else {
            mark(old, &mut old_changed, old_at..old_end);
            mark(new, &mut new_changed, new_at..new_end);
        }
        (old_at, new_at) = (old_end, new_end);
    }
    let alike = 2. * shared as f32 / total.max(1) as f32;
    (alike, old_changed, new_changed)
}

// Joined to the one before when only spaces are between them, so a phrase is one mark.
fn mark(text: &str, changed: &mut Ranges, range: Range<usize>) {
    if range.is_empty() {
        return;
    }
    match changed.last_mut() {
        Some(last) if text[last.end..range.start].trim().is_empty() => last.end = range.end,
        _ => changed.push(range),
    }
}

// Identifiers and runs of spaces whole, everything else a character each. Unicode's words
// would keep `attempt.min` together.
fn words(text: &str) -> Vec<&str> {
    let kind = |c: char| match c {
        c if c.is_alphanumeric() || c == '_' => Some(0),
        c if c.is_whitespace() => Some(1),
        _ => None,
    };
    let mut words = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let end = at + c.len_utf8();
        let goes_on =
            (chars.peek()).is_some_and(|(_, next)| kind(c).is_some() && kind(c) == kind(*next));
        if !goes_on {
            words.push(&text[start..end]);
            start = end;
        }
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(hunk: &Hunk) -> Vec<String> {
        (hunk.lines.iter())
            .map(|line| {
                let sign = match line.kind {
                    LineKind::Context => ' ',
                    LineKind::Added => '+',
                    LineKind::Removed => '-',
                };
                let number = line.number.map(|n| n.to_string()).unwrap_or_default();
                format!("{number}{sign}{}", line.text)
            })
            .collect()
    }

    #[test]
    fn changes_are_the_lines_that_differ() {
        for (old, new, expected) in [
            ("a\nb\n", "a\nb\n", vec![]),
            ("a", "a\n", vec![]),
            ("a\nb\nc\n", "a\nx\ny\nc\n", vec![(1..2, 1..3)]),
            ("a\nb\nc\n", "a\nc\nd\n", vec![(1..2, 1..1), (3..3, 2..3)]),
            ("", "a\n", vec![(0..0, 0..1)]),
            ("a\nb", "", vec![(0..2, 0..0)]),
        ] {
            let found: Vec<_> = (changes(old, new).into_iter())
                .map(|change| (change.old, change.new))
                .collect();
            assert_eq!(found, expected, "{old:?} to {new:?}");
        }
    }

    #[test]
    fn far_apart_changes_are_hunks_of_their_own() {
        let old: String = (1..=20).map(|n| format!("line {n}\n")).collect();
        let new = old.replace("line 2\n", "").replace("line 18\n", "LINE\n");
        let diff = Diff::between("a.txt", &old, &new);
        assert_eq!((diff.added(), diff.removed()), (1, 2));
        assert_eq!(diff.hunks().len(), 2);
        assert_eq!(
            shown(&diff.hunks()[0]),
            ["1 line 1", "2-line 2", "2 line 3", "3 line 4", "4 line 5"]
        );
        assert_eq!(diff.hunks()[0].skipped, Some(0));
        assert_eq!(diff.hunks()[1].skipped, Some(9));
        assert_eq!(shown(&diff.hunks()[1])[3..5], ["18-line 18", "17+LINE"]);
    }

    #[test]
    fn a_line_added_after_an_unterminated_one_is_the_only_change() {
        let diff = Diff::snippets("a.txt", [("a", "a\nb")]);
        assert_eq!(shown(&diff.hunks()[0]), [" a", "+b"]);
    }

    #[test]
    fn snippets_have_no_numbers_and_unknown_gaps() {
        let diff = Diff::snippets("a.txt", [("a", "b"), ("same", "same"), ("c\r\n", "d\r\n")]);
        let skipped: Vec<_> = diff.hunks().iter().map(|hunk| hunk.skipped).collect();
        assert_eq!(skipped, [Some(0), None]);
        assert_eq!(shown(&diff.hunks()[1]), ["-c", "+d"]);
    }

    #[test]
    fn line_changes_match_the_diff() {
        let pairs = [
            ("a\nb\nc", "a\nB\nc"),
            ("a\nc", "a\nb\nc"),
            ("a\nb\nc\nd", "a\nd"),
            ("", "x\ny"),
            ("x\ny\n", ""),
            ("a", "a\n"),
            ("same", "same"),
        ];
        for (old, new) in pairs {
            let diff = Diff::snippets("a.txt", [(old, new)]);
            assert_eq!(line_changes(old, new), (diff.added(), diff.removed()));
            assert_eq!(differs(old, new), !diff.hunks().is_empty());
        }
        assert_eq!(line_changes("a\nb\nc", "a\nB\nc"), (1, 1));
    }

    #[test]
    fn a_created_file_is_all_added() {
        let diff = Diff::created("a.txt", "one\n\ntwo\n");
        assert_eq!(shown(&diff.hunks()[0]), ["1+one", "2+", "3+two"]);
        assert!(Diff::created("a.txt", "").hunks().is_empty());
    }

    fn changed(line: &Line) -> Vec<&str> {
        (line.changed.iter())
            .map(|range| &line.text[range.clone()])
            .collect()
    }

    #[test]
    fn an_edited_line_marks_its_changed_words() {
        let diff = Diff::snippets(
            "a.rs",
            [(
                "let wait = attempt.min(5);\nwait.min(self.max)",
                "let wait = attempt.min(8);\nlet jitter = rand();\nwait.mul(jitter).min(self.max)",
            )],
        );
        let lines: Vec<_> = diff.hunks()[0].lines.iter().map(changed).collect();
        let expected: [&[&str]; 5] = [&["5"], &[], &["8"], &[], &["mul(jitter)."]];
        assert_eq!(lines, expected);
    }

    #[test]
    fn unrelated_lines_have_no_changed_words() {
        let diff = Diff::snippets("a.txt", [("alpha beta", "something else entirely")]);
        assert!((diff.hunks()[0].lines.iter()).all(|line| line.changed.is_empty()));
    }

    #[test]
    fn words_next_to_each_other_are_one_mark() {
        let (_, old, new) = compare("a réd fox ran off", "a big dog ran on");
        assert_eq!((old, new), (vec![2..10, 15..18], vec![2..9, 14..16]));
    }

    #[test]
    fn long_diffs_are_highlighted_later() {
        let mut diff = Diff::created("a.rs", &"fn x() {}\n".repeat(100));
        let colored = |diff: &Diff| {
            (diff.hunks()[0].lines.iter())
                .filter(|line| line.tokens.first() == Some(&(0..2, Token::Keyword)))
                .count()
        };
        assert_eq!(colored(&diff), 0);
        let highlights = diff.take_highlighting().unwrap().run();
        diff.set_highlights(highlights);
        assert_eq!(colored(&diff), 100);
        assert!(diff.take_highlighting().is_none());
        assert!(
            Diff::created("a.rs", "fn x() {}")
                .take_highlighting()
                .is_none()
        );
    }

    #[test]
    fn tokens_follow_a_comment_across_lines() {
        let diff = Diff::between("a.rs", "/* one\ntwo */\n", "/* one\nthree */\nfn x() {}\n");
        let lines = &diff.hunks()[0].lines;
        let removed = lines.iter().find(|line| &*line.text == "two */").unwrap();
        assert_eq!(removed.tokens, [(0..6, Token::Comment)]);
        let added = lines
            .iter()
            .find(|line| &*line.text == "fn x() {}")
            .unwrap();
        assert_eq!(added.tokens[0], (0..2, Token::Keyword));
    }
}
