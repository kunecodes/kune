use protocol::{ToolCall, ToolKind};
use serde_json::Value;

use crate::tools::{Tone, path_of, tone};

// Fewer passes in a row than this stay in view.
const FOLDED_PASSES: usize = 4;
// Of one failure, if no blank line ends it before.
const FAILURE_LINES: usize = 20;

/// A stretch of a command's output as its card shows it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum Piece<'a> {
    Lines(Vec<&'a str>),
    Failure(Vec<&'a str>),
    // `passes` if passing tests are all it is.
    Hidden { lines: usize, passes: bool },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Plain,
    Pass,
    Failure,
}

/// Cuts output to about `max` lines: passing tests go first, what went wrong last, and else the
/// end stays, where a command says how it went. `whole` only leaves out what's past `max`.
pub(crate) fn digest(output: &str, failed: bool, whole: bool, max: usize) -> Vec<Piece<'_>> {
    let output = match output.trim_start().strip_prefix("Exit code ") {
        // The row says it.
        Some(rest) if failed => rest.split_once('\n').map_or("", |(_, rest)| rest),
        _ => output,
    };
    let lines: Vec<&str> = (output.trim_end().lines())
        .skip_while(|line| line.trim().is_empty())
        .collect();
    let kinds = kinds(&lines, failed);

    let mut shown = vec![true; lines.len()];
    if !whole {
        let mut from = 0;
        for run in kinds.chunk_by(|a, b| a == b) {
            if run[0] == Kind::Pass && run.len() >= FOLDED_PASSES {
                shown[from..from + run.len()].fill(false);
            }
            from += run.len();
        }
    }
    let left: Vec<usize> = (0..lines.len()).filter(|ix| shown[*ix]).collect();
    if left.len() > max {
        shown.fill(false);
        let failures = (left.iter()).filter(|ix| kinds[**ix] == Kind::Failure);
        for ix in failures.take(max * 2 / 3) {
            shown[*ix] = true;
        }
        let mut room = max - shown.iter().filter(|shown| **shown).count();
        for ix in left.iter().rev() {
            if room == 0 {
                break;
            }
            if !shown[*ix] {
                shown[*ix] = true;
                room -= 1;
            }
        }
    }

    let mut pieces = Vec::new();
    for ix in 0..lines.len() {
        let pass = kinds[ix] == Kind::Pass;
        match (shown[ix], kinds[ix], pieces.last_mut()) {
            (false, _, Some(Piece::Hidden { lines, passes })) => {
                *lines += 1;
                *passes &= pass;
            }
            (false, ..) => pieces.push(Piece::Hidden {
                lines: 1,
                passes: pass,
            }),
            (true, Kind::Failure, Some(Piece::Failure(block))) => block.push(lines[ix]),
            (true, Kind::Failure, _) => pieces.push(Piece::Failure(vec![lines[ix]])),
            (true, _, Some(Piece::Lines(block))) => block.push(lines[ix]),
            (true, ..) => pieces.push(Piece::Lines(vec![lines[ix]])),
        }
    }
    pieces
}

fn kinds(lines: &[&str], failed: bool) -> Vec<Kind> {
    let mut failure = 0;
    lines
        .iter()
        .map(|line| {
            if is_pass(line) {
                failure = 0;
                return Kind::Pass;
            }
            if failed && starts_failure(line) {
                failure = FAILURE_LINES;
            } else if line.trim().is_empty() {
                failure = 0;
            }
            if failure == 0 {
                return Kind::Plain;
            }
            failure -= 1;
            Kind::Failure
        })
        .collect()
}

fn is_pass(line: &str) -> bool {
    let summary = line.trim_start().starts_with("test result");
    !summary && (tone(line) == Some(Tone::Pass) || line.contains(" PASSED"))
}

fn starts_failure(line: &str) -> bool {
    let line = line.trim_start();
    let lower = line.to_ascii_lowercase();
    ["error:", "error[", "error ", "traceback (most recent"]
        .iter()
        .any(|start| lower.starts_with(start))
        || ["✗", "×", "✘", "FAIL "].iter().any(|s| line.starts_with(s))
        || [": error ", "Error: ", " panicked at "]
            .iter()
            .any(|part| line.contains(part))
        || line.ends_with("... FAILED")
}

/// A line a search found, with its number if that's known.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Hit<'a> {
    pub line: Option<u32>,
    pub text: &'a str,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct FoundFile<'a> {
    pub path: &'a str,
    // None for a search that only names files.
    pub hits: Vec<Hit<'a>>,
}

/// What a search found, by file; `None` if its output doesn't read as paths or `path:line:text`.
pub(crate) fn found_files(call: &ToolCall) -> Option<Vec<FoundFile<'_>>> {
    if call.tool != ToolKind::Search {
        return None;
    }
    let searched = call.input.get("path").and_then(Value::as_str);
    let mut files: Vec<FoundFile> = Vec::new();
    for line in call.output.as_deref()?.lines() {
        let line = line.trim_end();
        let note = line.starts_with("Found ") || line.starts_with('(') || line.starts_with('[');
        if line.is_empty() || line == "--" || note {
            continue;
        }
        let context = (files.last()).and_then(|file| {
            let (number, text) = numbered(line.strip_prefix(file.path)?.strip_prefix('-')?, '-')?;
            Some((file.path, Some(number), text))
        });
        let hit = context
            .or_else(|| split_hit(line).map(|(path, line, text)| (path, Some(line), text)))
            .or_else(|| {
                let (number, text) = numbered(line, ':')?;
                Some((searched?, Some(number), text))
            });
        let (path, hit) = match hit {
            Some((path, line, text)) => (path, Some(Hit { line, text })),
            None if is_path(line) => (line, None),
            None => return None,
        };
        let known = files.iter().rposition(|file| file.path == path);
        let at = known.unwrap_or_else(|| {
            files.push(FoundFile {
                path,
                hits: Vec::new(),
            });
            files.len() - 1
        });
        files[at].hits.extend(hit);
    }
    (!files.is_empty()).then_some(files)
}

// "src/a.rs:12:text", past the colon of a drive.
fn split_hit(line: &str) -> Option<(&str, u32, &str)> {
    (line.match_indices(':'))
        .filter(|(at, _)| *at > 1)
        .find_map(|(at, _)| {
            let (number, text) = numbered(&line[at + 1..], ':')?;
            Some((&line[..at], number, text))
        })
        .filter(|(path, ..)| is_path(path))
}

fn numbered(text: &str, end: char) -> Option<(u32, &str)> {
    let (number, text) = text.split_once(end)?;
    Some((number.parse().ok()?, text))
}

fn is_path(text: &str) -> bool {
    let past_drive = match text.as_bytes() {
        [drive, b':', ..] if drive.is_ascii_alphabetic() => &text[2..],
        _ => text,
    };
    let name = past_drive.rsplit(['/', '\\']).next().unwrap_or_default();
    let odd = |c: char| "<>|\"?*:{}();=".contains(c);
    !past_drive.contains(odd)
        && !past_drive.starts_with(char::is_whitespace)
        && (name.contains('.') || name.len() < past_drive.len())
}

/// Where a search's pattern is in a line it found. Only for patterns that are plain text, or a
/// choice between some: others show unmarked.
pub(crate) fn matches(pattern: &str, text: &str, any_case: bool) -> Vec<std::ops::Range<usize>> {
    let fold = |text: &str| match any_case {
        true => text.to_ascii_lowercase(),
        false => text.to_owned(),
    };
    let text = fold(text);
    let mut found: Vec<_> = (plain_choices(pattern).iter())
        .flat_map(|plain| {
            let plain = fold(plain);
            (text.match_indices(plain.as_str()))
                .map(|(at, found)| at..at + found.len())
                .collect::<Vec<_>>()
        })
        .collect();
    found.sort_by_key(|range| (range.start, std::cmp::Reverse(range.end)));
    let mut end = 0;
    found.retain(|range| {
        let apart = range.start >= end;
        if apart {
            end = range.end;
        }
        apart
    });
    found
}

// The choices of a pattern that need no regex, unescaped.
fn plain_choices(pattern: &str) -> Vec<String> {
    let mut choices = vec![Some(String::new())];
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        let plain = match c {
            '|' => {
                choices.push(Some(String::new()));
                continue;
            }
            '\\' => match chars.next() {
                Some('b') => continue,
                Some(c) if !c.is_alphanumeric() => Some(c),
                _ => None,
            },
            '.' | '*' | '+' | '?' | '(' | ')' | '[' | ']' | '{' | '}' | '^' | '$' => None,
            c => Some(c),
        };
        if let Some(last) = choices.last_mut() {
            match (last.as_mut(), plain) {
                (Some(text), Some(c)) => text.push(c),
                _ => *last = None,
            }
        }
    }
    (choices.into_iter().flatten())
        .filter(|choice| !choice.trim().is_empty())
        .collect()
}

/// The lines a read gave the agent and the first one's number, if that's known. `None` for a
/// read that gave no text.
pub(crate) fn read_lines(call: &ToolCall) -> Option<(Option<usize>, String)> {
    if call.tool != ToolKind::Read {
        return None;
    }
    let output = call.output.as_deref()?;
    // Codex reads with a command, which gives the bare text.
    if call.name == "commandExecution" {
        return (!output.trim().is_empty()).then(|| (None, output.to_owned()));
    }
    // Claude Code's lines are numbered, with reminders to the agent around them.
    let mut lines = output.lines().map(read_line).skip_while(Option::is_none);
    let (first, text) = lines.next()??;
    let mut all = text.to_owned();
    for (_, text) in lines.map_while(|line| line) {
        all.push('\n');
        all.push_str(text);
    }
    Some((Some(first), all))
}

pub(crate) fn has_read_lines(call: &ToolCall) -> bool {
    let Some(output) = call
        .output
        .as_deref()
        .filter(|_| call.tool == ToolKind::Read)
    else {
        return false;
    };
    match call.name == "commandExecution" {
        true => !output.trim().is_empty(),
        false => output.lines().any(|line| read_line(line).is_some()),
    }
}

fn read_line(line: &str) -> Option<(usize, &str)> {
    let (number, text) = line.trim_start().split_once(['\t', '→'])?;
    Some((number.parse().ok()?, text))
}

/// The path a read or search was given, if `found_files` can't tell where from.
pub(crate) fn searched_in(call: &ToolCall) -> Option<String> {
    path_of(call).filter(|path| path != ".")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn call(tool: ToolKind, input: Value, output: &str) -> ToolCall {
        ToolCall {
            name: "Tool".into(),
            title: String::new(),
            tool,
            input,
            output: Some(output.into()),
        }
    }

    #[test]
    fn passes_fold_and_failures_stay() {
        let passes =
            |n: usize| -> String { (0..n).map(|n| format!("test a{n} ... ok\n")).collect() };
        let output = format!(
            "Exit code 101\nrunning 7 tests\n{}test b ... FAILED\n\nfailures:\n\n\
            thread 'b' panicked at src/b.rs:1:2:\nleft: 1\n\ntest result: FAILED. 6 passed\n",
            passes(6)
        );
        assert_eq!(
            digest(&output, true, false, 24),
            [
                Piece::Lines(vec!["running 7 tests"]),
                Piece::Hidden {
                    lines: 6,
                    passes: true
                },
                Piece::Failure(vec!["test b ... FAILED"]),
                Piece::Lines(vec!["", "failures:", ""]),
                Piece::Failure(vec!["thread 'b' panicked at src/b.rs:1:2:", "left: 1"]),
                Piece::Lines(vec!["", "test result: FAILED. 6 passed"]),
            ]
        );
        assert!(matches!(&digest(&output, true, true, 24)[0], Piece::Lines(l) if l.len() == 7));
        assert_eq!(digest(&passes(3), false, false, 24).len(), 1);
    }

    #[test]
    fn an_error_far_from_the_end_stays_in_view() {
        let noise: String = (0..50).map(|n| format!("line {n}\n")).collect();
        let output = format!("error[E0308]: mismatched types\n --> a.rs:1\n\n{noise}");
        let pieces = digest(&output, true, false, 10);
        assert_eq!(
            pieces[0],
            Piece::Failure(vec!["error[E0308]: mismatched types", " --> a.rs:1"])
        );
        assert_eq!(
            pieces[1],
            Piece::Hidden {
                lines: 43,
                passes: false
            }
        );
        assert!(matches!(&pieces[2], Piece::Lines(l) if l.len() == 8 && l[7] == "line 49"));
        assert_eq!(
            digest(&noise, false, false, 10)[0],
            Piece::Hidden {
                lines: 40,
                passes: false
            }
        );
    }

    #[test]
    fn searches_group_by_file() {
        let output = "src\\a.rs:9:let x: u8 = 1;\nsrc\\a.rs-10-}\n--\nC:\\w\\b.rs:2:x\n";
        let search = call(ToolKind::Search, json!({ "pattern": "x" }), output);
        let found = found_files(&search).unwrap();
        assert_eq!(found[0].path, "src\\a.rs");
        let lines: Vec<_> = found[0]
            .hits
            .iter()
            .map(|hit| (hit.line, hit.text))
            .collect();
        assert_eq!(lines, [(Some(9), "let x: u8 = 1;"), (Some(10), "}")]);
        assert_eq!((found[1].path, found[1].hits.len()), ("C:\\w\\b.rs", 1));

        let files = call(
            ToolKind::Search,
            json!({}),
            "Found 2 files\nsrc/a.rs\nREADME.md",
        );
        let files = found_files(&files).unwrap();
        assert!(files.len() == 2 && files.iter().all(|file| file.hits.is_empty()));

        let one = call(ToolKind::Search, json!({ "path": "a.rs" }), "3:fn a() {}");
        assert_eq!(found_files(&one).unwrap()[0].path, "a.rs");
        for odd in ["No matches found", "src/a.rs:12", "{\"a\": 1}"] {
            assert_eq!(
                found_files(&call(ToolKind::Search, json!({}), odd)),
                None,
                "{odd}"
            );
        }
    }

    #[test]
    fn plain_patterns_are_marked() {
        let found = |pattern, text, any_case| -> Vec<(usize, usize)> {
            (matches(pattern, text, any_case).iter())
                .map(|range| (range.start, range.end))
                .collect()
        };
        assert_eq!(found("clear_goal", "a.clear_goal()", false), [(2, 12)]);
        assert_eq!(found(r"fn a\(|\bb\b", "fn a(b)", false), [(0, 5), (5, 6)]);
        assert_eq!(found("TODO", "a todo", true), [(2, 6)]);
        assert!(matches("a.*b", "a  b", false).is_empty());
        assert!(matches("", "a", false).is_empty());
    }

    #[test]
    fn reads_give_their_lines() {
        let output = "<system-reminder>Old.</system-reminder>\n   41\tfn a() {\n   42\t}\n\n\
            <system-reminder>\nNo.\n</system-reminder>";
        let read = call(ToolKind::Read, json!({}), output);
        assert!(has_read_lines(&read));
        assert_eq!(read_lines(&read), Some((Some(41), "fn a() {\n}".into())));
        let arrows = call(ToolKind::Read, json!({}), "     1→a\n     2→");
        assert_eq!(read_lines(&arrows), Some((Some(1), "a\n".into())));
        let image = call(ToolKind::Read, json!({}), "[image]");
        assert!(!has_read_lines(&image) && read_lines(&image).is_none());
        let codex = ToolCall {
            name: "commandExecution".into(),
            ..call(ToolKind::Read, json!({}), "a\nb\n")
        };
        assert_eq!(read_lines(&codex), Some((None, "a\nb\n".into())));
    }
}
