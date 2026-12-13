#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Fence {
    marker: u8,
    len: usize,
}

pub(crate) fn opens_fence(line: &str) -> Option<Fence> {
    let trimmed = line.trim_start();
    let marker = *trimmed.as_bytes().first()?;
    if marker != b'`' && marker != b'~' {
        return None;
    }
    let len = trimmed.bytes().take_while(|&b| b == marker).count();
    // A backtick fence's info string can't contain backticks.
    let valid = len >= 3 && (marker == b'~' || !trimmed[len..].contains('`'));
    valid.then_some(Fence { marker, len })
}

pub(crate) fn closes_fence(line: &str, fence: Fence) -> bool {
    let trimmed = line.trim();
    trimmed.len() >= fence.len && trimmed.bytes().all(|b| b == fence.marker)
}

pub(crate) fn is_blank(line: &str) -> bool {
    line.trim().is_empty()
}

// After a blank line, whether this line surely starts a new top-level block, so everything
// before it parses the same on its own. Indented lines and list markers may continue a list.
pub(crate) fn starts_block(line: &str) -> bool {
    let bytes = line.as_bytes();
    let spaced = |ix: usize| bytes.get(ix).is_none_or(|b| matches!(b, b' ' | b'\t'));
    match bytes.first() {
        None | Some(b' ' | b'\t') => return false,
        Some(b'-' | b'*' | b'+') if spaced(1) => return false,
        _ => {}
    }
    let digits = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
    let ordered = (1..=9).contains(&digits)
        && matches!(bytes.get(digits), Some(b'.' | b')'))
        && spaced(digits + 1);
    !ordered
}

// Splits markdown that grows at the end into a prefix that's final and a tail, without
// re-reading the prefix. Only whole lines are scanned.
#[derive(Clone, Debug, Default)]
pub(crate) struct Scanner {
    pos: usize,
    fence: Option<Fence>,
    after_blank: bool,
}

impl Scanner {
    pub(crate) fn advance(&mut self, source: &str) -> Option<usize> {
        let mut boundary = None;
        while let Some(newline) = source[self.pos..].find('\n') {
            let start = self.pos;
            let line = &source[start..start + newline];
            self.pos = start + newline + 1;
            if let Some(fence) = self.fence {
                if closes_fence(line, fence) {
                    self.fence = None;
                }
                continue;
            }
            if is_blank(line) {
                self.after_blank = true;
                continue;
            }
            if std::mem::take(&mut self.after_blank) && starts_block(line) {
                boundary = Some(start);
            }
            self.fence = opens_fence(line);
        }
        boundary
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boundaries(source: &str) -> Vec<usize> {
        let mut scanner = Scanner::default();
        let mut found = Vec::new();
        for end in 1..=source.len() {
            if let Some(boundary) = scanner.advance(&source[..end]) {
                found.push(boundary);
            }
        }
        found
    }

    #[test]
    fn splits_at_blank_lines_before_new_blocks() {
        assert_eq!(boundaries("a\n\nb\n\nc"), [3]);
        assert_eq!(boundaries("a\n\nb\n\nc\n"), [3, 6]);
    }

    #[test]
    fn keeps_lists_and_indented_continuations_together() {
        assert!(boundaries("- a\n\n- b\n\n  more\n").is_empty());
        assert!(boundaries("1. a\n\n2. b\n").is_empty());
        assert_eq!(boundaries("- a\n\ntext\n"), [5]);
    }

    #[test]
    fn ignores_blank_lines_in_fences() {
        let source = "```\na\n\nb\n```\n\nc\n";
        assert_eq!(boundaries(source), [source.len() - 2]);
        assert!(boundaries("~~~~\n\n```\n\nx\n").is_empty());
    }
}
