use std::{
    collections::{HashMap, HashSet},
    ops::Range,
};

use pulldown_cmark::{Event, Parser, TextMergeWithOffset};

use crate::{
    parse::{Block, Builder, OPTIONS},
    stream::highlight,
};

// One top-level block of a file. A paragraph around a picture is a few, on the same lines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Section {
    // In the source, from 0.
    pub lines: Range<usize>,
    // What `#…` links call a heading.
    pub anchor: Option<String>,
    pub block: Block,
}

// All at once, so a link's address can be anywhere in the file; `Markdown` parses piece by piece.
// Blocking: a big file with code takes a while.
pub fn parse_document(source: &str) -> Vec<Section> {
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    let mut sections = Vec::new();
    let mut from = 0;
    if let Some((yaml, end)) = front_matter(source) {
        sections.push(Section {
            lines: 0..source[..end].lines().count(),
            anchor: None,
            block: Block::Code {
                lang: Some("yaml".into()),
                text: yaml.to_owned().into(),
                highlights: Vec::new(),
            },
        });
        from = end;
    }

    let body = &source[from..];
    let mut builder = Builder::for_document();
    let mut lines = LineCounter {
        body,
        at: 0,
        line: source[..from].matches('\n').count(),
    };
    let mut anchors = Anchors::default();
    let mut depth = 0;
    let events = Parser::new_ext(body, OPTIONS).into_offset_iter();
    let mut start = 0;
    for (event, range) in TextMergeWithOffset::new(events) {
        if depth == 0 {
            start = range.start;
        }
        match event {
            Event::Start(_) => depth += 1,
            Event::End(_) => depth -= 1,
            _ => {}
        }
        builder.event(event, &body[range.clone()]);
        if depth > 0 {
            continue;
        }
        let end = start + body[start..range.end.max(start)].trim_end().len();
        let first = lines.at(start);
        let lines = first..lines.at(end).max(first) + 1;
        sections.extend(builder.take_blocks().into_iter().map(|block| Section {
            lines: lines.clone(),
            anchor: match &block {
                Block::Heading { content, .. } => Some(anchors.of(&content.text)),
                _ => None,
            },
            block,
        }));
    }
    for section in &mut sections {
        let block = std::slice::from_mut(&mut section.block);
        highlight(block, &mut 0, &mut HashMap::new(), true, None);
    }
    sections
}

// The YAML at the top, and where what's after it starts. CommonMark reads it as a rule and a
// heading.
fn front_matter(source: &str) -> Option<(&str, usize)> {
    let mut lines = source.split_inclusive('\n');
    let first = lines.next()?;
    if first.trim_end() != "---" {
        return None;
    }
    let start = first.len();
    let mut end = start;
    for line in lines {
        if matches!(line.trim_end(), "---" | "...") {
            let yaml = source[start..end].trim_end();
            return Some((yaml, end + line.len()));
        }
        // A rule at the top has text after it, not a key.
        if end == start && !line.contains(':') {
            return None;
        }
        end += line.len();
    }
    None
}

// Counts on from where it was, so a file is read once.
struct LineCounter<'a> {
    body: &'a str,
    at: usize,
    line: usize,
}

impl LineCounter<'_> {
    fn at(&mut self, offset: usize) -> usize {
        if offset > self.at {
            self.line += self.body[self.at..offset].matches('\n').count();
            self.at = offset;
        }
        self.line
    }
}

// As GitHub names headings.
#[derive(Default)]
struct Anchors(HashSet<String>);

impl Anchors {
    fn of(&mut self, heading: &str) -> String {
        let name: String = (heading.trim().to_lowercase().chars())
            .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
            .map(|c| if c == ' ' { '-' } else { c })
            .collect();
        let mut anchor = name.clone();
        let mut number = 0;
        while !self.0.insert(anchor.clone()) {
            number += 1;
            anchor = format!("{name}-{number}");
        }
        anchor
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(source: &str) -> Vec<Range<usize>> {
        let sections = parse_document(source);
        sections.into_iter().map(|section| section.lines).collect()
    }

    #[test]
    fn sections_know_their_lines() {
        let source = "# Title\n\nOne\ntwo\n\n\n- a\n  - b\n\n- c\n\n\n```rs\nlet a;\n\n```\n\
            > q\n\n---\n| a |\n|---|\n| 1 |\n";
        assert_eq!(
            lines(source),
            [0..1, 2..4, 6..10, 12..16, 16..17, 18..19, 19..22]
        );
        assert_eq!(
            lines("Setext\n===\nafter ![a](a.png) it"),
            [0..2, 2..3, 2..3, 2..3]
        );
        assert_eq!(lines("\u{feff}a\r\n\r\nb"), [0..1, 2..3]);
        assert!(lines("\n\n").is_empty());
    }
}
