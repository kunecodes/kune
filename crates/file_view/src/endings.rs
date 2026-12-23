use std::borrow::Cow;

use crate::change::changes;

const CRLF: &str = "\r\n";

// The editor's text has only `\n`, as that's what it types. However many `\r` there are before one,
// so doing it again changes nothing.
pub(crate) fn to_lf(text: &str) -> Cow<'_, str> {
    if !text.contains(CRLF) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut lines = text.split('\n').peekable();
    while let Some(line) = lines.next() {
        if lines.peek().is_some() {
            out.push_str(line.trim_end_matches('\r'));
            out.push('\n');
        } else {
            out.push_str(line);
        }
    }
    Cow::Owned(out)
}

// `text` with the line endings of `disk`. In a file that mixes them each line keeps its own, and
// new ones get what most have.
pub(crate) fn restore(disk: &str, text: &str) -> String {
    let old = to_lf(disk);
    if old == disk {
        return text.to_owned();
    }
    if old.replace('\n', CRLF) == disk {
        return text.replace('\n', CRLF);
    }
    let with_cr = disk.matches(CRLF).count();
    let mostly_cr = with_cr * 2 > disk.matches('\n').count();
    let mut disk_lines = disk.split_inclusive('\n');
    let mut out = String::with_capacity(text.len());
    let (mut old_at, mut new_at) = (0, 0);
    let mut same = |from: usize, to: usize, out: &mut String| {
        for _ in old[from..to].split_inclusive('\n') {
            out.push_str(disk_lines.next().unwrap_or_default());
        }
    };
    for change in changes(&old, text) {
        same(old_at, change.old.start, &mut out);
        same(change.old.start, change.old.end, &mut String::new());
        let new = &text[change.new.clone()];
        match mostly_cr {
            true => out.push_str(&new.replace('\n', CRLF)),
            false => out.push_str(new),
        }
        (old_at, new_at) = (change.old.end, change.new.end);
    }
    debug_assert_eq!(old[old_at..], text[new_at..]);
    same(old_at, old.len(), &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_endings_come_back() {
        for (disk, text, saved) in [
            ("a\nb\n", "a\nB\n", "a\nB\n"),
            ("", "a\n", "a\n"),
            ("a", "a\nb", "a\nb"),
            ("a\r\nb\r\n", "a\nnew\nb", "a\r\nnew\r\nb"),
            // Mixed, mostly one or the other.
            ("a\r\nb\nc\r\nd", "a\nb\nnew\nc\nd", "a\r\nb\nnew\r\nc\r\nd"),
            ("a\r\nb\nc\nd", "new\na\nc\nD\n", "new\na\r\nc\nD\n"),
            ("a\r\r\nb\n", "a\nb\nc\n", "a\r\r\nb\nc\n"),
            ("a\rb\r\nc\n", "a\rb\nc\n", "a\rb\r\nc\n"),
        ] {
            assert_eq!(restore(disk, text), saved, "{disk:?} to {text:?}");
            assert_eq!(restore(disk, &to_lf(disk)), disk, "nothing changed");
            assert_eq!(to_lf(&to_lf(disk)), to_lf(disk));
        }
    }
}
