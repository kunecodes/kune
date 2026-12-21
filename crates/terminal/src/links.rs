use alacritty_terminal::{
    Term,
    index::{Column, Line, Point},
    term::cell::Flags,
};

const SCHEMES: [&str; 3] = ["https://", "http://", "mailto:"];

// `start` and `end` are both part of it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Link {
    pub uri: String,
    pub start: Point,
    pub end: Point,
}

impl Link {
    pub fn contains(&self, point: Point) -> bool {
        (self.start..=self.end).contains(&point)
    }
}

// The link at `point`: one the program marked (OSC 8), or a URL in the text. Only ones that are
// safe to open.
pub(crate) fn at<T>(term: &Term<T>, point: Point) -> Option<Link> {
    let line = wrapped_line(term, point);
    let at = line.iter().position(|(_, cell)| *cell == point)?;
    let grid = term.grid();
    if let Some(marked) = grid[point].hyperlink() {
        let same = |(_, cell): &&(char, Point)| grid[*cell].hyperlink().as_ref() == Some(&marked);
        let before = line[..at].iter().rev().take_while(same).count();
        let after = line[at..].iter().take_while(same).count();
        let uri = marked.uri().to_string();
        return openable(&uri).then(|| Link {
            uri,
            start: line[at - before].1,
            end: line[at + after - 1].1,
        });
    }

    let text: Vec<char> = line.iter().map(|(c, _)| *c).collect();
    let (start, end) = url(&text, at)?;
    Some(Link {
        uri: text[start..end].iter().collect(),
        start: line[start].1,
        end: line[end - 1].1,
    })
}

fn openable(uri: &str) -> bool {
    SCHEMES.iter().any(|scheme| {
        (uri.get(..scheme.len())).is_some_and(|start| start.eq_ignore_ascii_case(scheme))
    })
}

fn wrapped_line<T>(term: &Term<T>, point: Point) -> Vec<(char, Point)> {
    let grid = term.grid();
    let (start, end) = (term.line_search_left(point), term.line_search_right(point));
    let mut cells = Vec::new();
    for line in start.line.0..=end.line.0 {
        let row = &grid[Line(line)];
        for column in (0..row.len()).map(Column) {
            let cell = &row[column];
            if !(cell.flags).intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                cells.push((cell.c, Point::new(Line(line), column)));
            }
        }
    }
    cells
}

// The URL `at` is in, as a range of `text`.
fn url(text: &[char], at: usize) -> Option<(usize, usize)> {
    let ends = |c: char| c.is_whitespace() || c.is_control() || "<>\"'`|{}\\^".contains(c);
    if ends(*text.get(at)?) {
        return None;
    }
    let word = (text[..at].iter().rposition(|c| ends(*c))).map_or(0, |end| end + 1);
    let word_end = (text[at..].iter().position(|c| ends(*c))).map_or(text.len(), |end| at + end);
    let starts = |from: usize| {
        SCHEMES.iter().any(|scheme| {
            let rest = &text[from..word_end];
            rest.len() > scheme.len()
                && (scheme.chars().zip(rest)).all(|(a, b)| a == b.to_ascii_lowercase())
        })
    };
    let start = (word..=at).rev().find(|from| starts(*from))?;
    let mut end = word_end;
    // What follows a URL in a sentence isn't part of it, nor a bracket it doesn't open.
    while end > start {
        let count = |c: char| text[start..end].iter().filter(|other| **other == c).count();
        let trailing = match text[end - 1] {
            '.' | ',' | ';' | ':' | '!' | '?' => true,
            ')' => count(')') > count('('),
            ']' => count(']') > count('['),
            _ => false,
        };
        if !trailing {
            break;
        }
        end -= 1;
    }
    (at < end).then_some((start, end))
}

#[cfg(test)]
mod tests {
    use protocol::TerminalSize;

    use super::*;
    use crate::emulator::Emulator;

    fn link(output: &str, line: i32, column: usize) -> Option<Link> {
        let mut emulator = Emulator::new(TerminalSize { cols: 20, rows: 4 }, Default::default());
        emulator.feed(output.as_bytes(), false);
        at(emulator.term(), Point::new(Line(line), Column(column)))
    }

    #[test]
    fn finds_urls_across_wrapped_lines() {
        let output = "see (https://kune.codes/docs), ok";
        for (line, column) in [(0, 5), (0, 19), (1, 6)] {
            let link = link(output, line, column).unwrap();
            assert_eq!(link.uri, "https://kune.codes/docs");
            assert_eq!(link.start, Point::new(Line(0), Column(5)));
            assert_eq!(link.end, Point::new(Line(1), Column(7)));
        }
        assert_eq!(link(output, 0, 4), None);
        assert_eq!(link(output, 1, 8), None);
        assert_eq!(link("nothing here", 0, 3), None);
    }

    #[test]
    fn marked_links_open_only_when_safe() {
        let marked = |uri: &str| link(&format!("\x1b]8;;{uri}\x07docs\x1b]8;;\x07 more"), 0, 2);
        let link = marked("https://kune.codes").unwrap();
        assert_eq!(link.uri, "https://kune.codes");
        assert_eq!((link.start.column, link.end.column), (Column(0), Column(3)));
        assert_eq!(marked("file:///C:/Windows/System32/calc.exe"), None);
    }
}
