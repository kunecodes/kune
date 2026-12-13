use std::borrow::Cow;

use crate::lines::{Fence, closes_fence, is_blank, opens_fence};

// Makes the unfinished end of a streaming message parse the way it will once finished:
// closes open emphasis and code spans, and holds back what would render as something else
// for a moment (a half-typed fence or setext underline, a table before its delimiter row,
// a link's partial URL).
pub(crate) fn repair(tail: &str) -> Cow<'_, str> {
    let last_start = tail.rfind('\n').map_or(0, |ix| ix + 1);
    let (fence, para_start) = scan(&tail[..last_start]);
    let last = &tail[last_start..];
    let trimmed = last.trim();

    let mut end = tail.len();
    if !trimmed.is_empty() {
        let fence_like = trimmed.bytes().all(|b| b == b'`') || trimmed.bytes().all(|b| b == b'~');
        if fence.is_some() {
            if fence_like {
                end = last_start;
            }
            return Cow::Borrowed(&tail[..end]);
        }
        if opens_fence(last).is_some() {
            return Cow::Borrowed(tail);
        }
        let underline = trimmed.bytes().all(|b| b == b'-') || trimmed.bytes().all(|b| b == b'=');
        let after_text =
            last_start > 0 && !is_blank(tail[..last_start - 1].rsplit('\n').next().unwrap_or(""));
        if fence_like || (underline && after_text) {
            end = last_start;
        }
    } else if fence.is_some() {
        return Cow::Borrowed(tail);
    }

    let text = &tail[..end];
    let para_start = para_start.min(end);
    let paragraph = &text[para_start..];
    if paragraph.trim_start().starts_with('|') {
        if paragraph.matches('\n').count() < 2 {
            return Cow::Borrowed(&text[..para_start]);
        }
        if end == tail.len() && trimmed == "|" {
            return Cow::Borrowed(&text[..last_start]);
        }
    }
    match close_inline(paragraph) {
        Some(closed) => Cow::Owned(format!("{}{closed}", &text[..para_start])),
        None => Cow::Borrowed(text),
    }
}

// The fence open at the end of these whole lines, and where the last paragraph starts.
fn scan(lines: &str) -> (Option<Fence>, usize) {
    let mut fence = None;
    let mut para_start = 0;
    let mut pos = 0;
    for line in lines.split_inclusive('\n') {
        let next = pos + line.len();
        let line = line.trim_end_matches('\n');
        match fence {
            Some(open) => {
                if closes_fence(line, open) {
                    fence = None;
                    para_start = next;
                }
            }
            None if is_blank(line) => para_start = next,
            None => {
                fence = opens_fence(line);
                if fence.is_some() {
                    para_start = next;
                }
            }
        }
        pos = next;
    }
    (fence, para_start)
}

struct Delimiter {
    marker: u8,
    len: usize,
    at: usize,
}

fn close_inline(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut stack: Vec<Delimiter> = Vec::new();
    let mut bracket: Option<usize> = None;
    let mut link_end: Option<usize> = None;
    let mut code: Option<(usize, usize)> = None;
    let mut partial_closer: Option<usize> = None;
    let mut ix = 0;
    while ix < bytes.len() {
        let byte = bytes[ix];
        if link_end.is_some() {
            if byte == b')' || byte == b'\n' {
                link_end = None;
            }
            ix += 1;
            continue;
        }
        match byte {
            b'\\' => {
                ix += 2;
                continue;
            }
            b'`' => {
                let len = run_len(bytes, ix);
                match find_run(bytes, ix + len, b'`', len) {
                    Some(close) => ix = close + len,
                    None => {
                        code = Some((ix, len));
                        break;
                    }
                }
                continue;
            }
            b'[' => bracket = Some(ix),
            b']' if bracket.is_some() => {
                bracket = None;
                if ix + 1 == bytes.len() {
                    link_end = Some(ix);
                    break;
                }
                if bytes.get(ix + 1) == Some(&b'(') {
                    link_end = Some(ix);
                    ix += 2;
                    continue;
                }
            }
            b'*' | b'_' | b'~' => {
                let len = run_len(bytes, ix);
                let before = text[..ix].chars().next_back().unwrap_or('\n');
                // At the very end, what follows hasn't streamed in yet.
                let after = text[ix + len..].chars().next().unwrap_or('x');
                let (can_open, can_close) = match byte {
                    b'~' if len != 2 => (false, false),
                    b'_' => (
                        !after.is_whitespace() && !before.is_alphanumeric(),
                        !before.is_whitespace() && !after.is_alphanumeric(),
                    ),
                    _ => (
                        !after.is_whitespace() && !before.is_alphanumeric(),
                        !before.is_whitespace(),
                    ),
                };
                let opener = (stack.iter())
                    .rposition(|d| d.marker == byte && d.len == len)
                    .filter(|_| can_close);
                let at_end = ix + len == bytes.len();
                if at_end && !before.is_whitespace() && opener.is_none() {
                    // Half of a closer: `**bold*`.
                    if stack.iter().any(|d| d.marker == byte && d.len > len) {
                        partial_closer = Some(ix);
                        break;
                    }
                }
                if let Some(opener) = opener {
                    stack.truncate(opener);
                } else if can_open {
                    stack.push(Delimiter {
                        marker: byte,
                        len,
                        at: ix,
                    });
                }
                ix += len;
                continue;
            }
            _ => {}
        }
        ix += 1;
    }

    if stack.is_empty() && bracket.is_none() && link_end.is_none() && code.is_none() {
        return None;
    }

    let mut cut = partial_closer.unwrap_or(text.len());
    let mut code_closer = None;
    if let Some((at, len)) = code {
        if text[at + len..].trim().is_empty() {
            cut = at;
        } else {
            code_closer = Some(len);
        }
    }
    if let Some(at) = link_end {
        cut = at + 1;
    }
    while let Some(last) = stack.last() {
        if code_closer.is_none() && text[last.at + last.len..cut].trim().is_empty() {
            cut = last.at;
            stack.pop();
        } else {
            break;
        }
    }

    let mut out = String::with_capacity(cut + 16);
    match bracket.filter(|&at| at < cut) {
        Some(at) => {
            let start = if at > 0 && bytes[at - 1] == b'!' {
                at - 1
            } else {
                at
            };
            out.push_str(&text[..start]);
            out.push_str(&text[at + 1..cut]);
        }
        None => out.push_str(&text[..cut]),
    }
    if link_end.is_some() {
        out.push_str("()");
    } else if let Some(len) = code_closer {
        out.extend(std::iter::repeat_n('`', len));
    } else if !stack.is_empty() {
        out.truncate(out.trim_end().len());
    }
    for delimiter in stack.iter().rev() {
        out.extend(std::iter::repeat_n(delimiter.marker as char, delimiter.len));
    }
    Some(out)
}

fn run_len(bytes: &[u8], at: usize) -> usize {
    bytes[at..].iter().take_while(|&&b| b == bytes[at]).count()
}

fn find_run(bytes: &[u8], from: usize, marker: u8, len: usize) -> Option<usize> {
    let mut ix = from;
    while ix < bytes.len() {
        if bytes[ix] == marker {
            let run = run_len(bytes, ix);
            if run == len {
                return Some(ix);
            }
            ix += run;
        } else {
            ix += 1;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closes_open_emphasis_and_code() {
        assert_eq!(repair("some **bold"), "some **bold**");
        assert_eq!(repair("some **bold *and"), "some **bold *and***");
        assert_eq!(repair("a ~~gone"), "a ~~gone~~");
        assert_eq!(repair("a **bold*"), "a **bold**");
        assert_eq!(repair("a ~~gone~"), "a ~~gone~~");
        assert_eq!(repair("run `cargo te"), "run `cargo te`");
        assert_eq!(repair("**bold `code"), "**bold `code`**");
        assert_eq!(repair("trailing space **bold "), "trailing space **bold**");
    }

    #[test]
    fn drops_openers_with_nothing_after_them() {
        assert_eq!(repair("text **"), "text ");
        assert_eq!(repair("text `"), "text ");
        assert_eq!(repair("**a** and *"), "**a** and ");
    }

    #[test]
    fn leaves_finished_and_non_emphasis_text_alone() {
        assert!(matches!(repair("**done** and `x`"), Cow::Borrowed(_)));
        assert!(matches!(repair("snake_case and 2 * 3"), Cow::Borrowed(_)));
        assert!(matches!(repair("* item\n* other"), Cow::Borrowed(_)));
    }

    #[test]
    fn links() {
        assert_eq!(repair("see [the do"), "see the do");
        assert_eq!(repair("see [docs](https://exa"), "see [docs]()");
        assert_eq!(repair("see [docs]"), "see [docs]()");
        assert_eq!(repair("![alt"), "alt");
    }

    #[test]
    fn fences() {
        assert_eq!(repair("text\n``"), "text\n");
        assert_eq!(repair("```rust\nfn a() {\n  `x"), "```rust\nfn a() {\n  `x");
        assert_eq!(repair("```\ncode\n``"), "```\ncode\n");
        assert_eq!(repair("```\n**x\n```\n\n**y"), "```\n**x\n```\n\n**y**");
        assert_eq!(repair("```py"), "```py");
    }

    #[test]
    fn holds_back_ambiguous_lines() {
        assert_eq!(repair("Title\n--"), "Title\n");
        assert_eq!(repair("a\n\n| x | y |\n|--"), "a\n\n");
        assert_eq!(
            repair("| x | y |\n|---|---|\n| 1 | 2"),
            "| x | y |\n|---|---|\n| 1 | 2"
        );
    }
}
