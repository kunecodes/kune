use std::{cell::RefCell, collections::HashMap};

use gpui::{ScrollHandle, SharedString};
use ui::TextSelection;

use crate::{
    highlight::CodeHighlighter,
    lines::Scanner,
    parse::{Block, diagrams, inline_codes, parse, web_links},
    repair::repair,
};

// Parsed once per finished block: text that only grows keeps everything before the last
// block boundary and re-parses just the tail.
#[derive(Default)]
pub struct Markdown {
    source: String,
    streaming: bool,
    stable: Vec<Block>,
    stable_len: usize,
    stable_code_blocks: usize,
    tail: Vec<Block>,
    scanner: Scanner,
    // By code block number in the message, for blocks still in the tail.
    highlighters: HashMap<usize, CodeHighlighter>,
    selection: TextSelection,
    // By code block number in the message; created as blocks are first rendered.
    code_scrolls: RefCell<Vec<ScrollHandle>>,
}

impl Markdown {
    pub fn new(source: &str, streaming: bool) -> Self {
        let mut markdown = Self::default();
        markdown.set_source(source, streaming);
        markdown
    }

    // One that's parsed already, such as a `Section`'s. It has no source.
    pub fn from_block(block: Block) -> Self {
        Self {
            stable: vec![block],
            ..Self::default()
        }
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    pub fn set_source(&mut self, source: &str, streaming: bool) {
        if source == self.source && streaming == self.streaming {
            return;
        }
        if !source.starts_with(self.source.as_str()) {
            let selection = std::mem::take(&mut self.selection);
            selection.clear();
            *self = Self {
                selection,
                ..Self::default()
            };
        }
        self.source.push_str(&source[self.source.len()..]);
        self.streaming = streaming;
        if let Some(boundary) = self.scanner.advance(&self.source)
            && boundary > self.stable_len
        {
            let mut blocks = parse(&self.source[self.stable_len..boundary]);
            let mut number = self.stable_code_blocks;
            highlight(&mut blocks, &mut number, &mut self.highlighters, true);
            self.stable_code_blocks = number;
            self.stable.extend(blocks);
            self.stable_len = boundary;
        }
        let tail = &self.source[self.stable_len..];
        let mut blocks = if streaming {
            parse(&repair(tail))
        } else {
            parse(tail)
        };
        let mut number = self.stable_code_blocks;
        highlight(&mut blocks, &mut number, &mut self.highlighters, false);
        self.tail = blocks;
    }

    pub fn blocks(&self) -> impl Iterator<Item = &Block> {
        self.stable.iter().chain(&self.tail)
    }

    // In what's finished: one still being written may be cut off.
    pub fn web_links(&self) -> Vec<SharedString> {
        match self.streaming {
            true => web_links(&self.stable),
            false => web_links(self.blocks()),
        }
    }

    // In what's finished, as `web_links`.
    pub fn inline_codes(&self) -> Vec<SharedString> {
        match self.streaming {
            true => inline_codes(&self.stable),
            false => inline_codes(self.blocks()),
        }
    }

    // The mermaid sources in what's finished.
    pub fn diagrams(&self) -> Vec<SharedString> {
        match self.streaming {
            true => diagrams(&self.stable),
            false => diagrams(self.blocks()),
        }
    }

    pub fn selection(&self) -> &TextSelection {
        &self.selection
    }

    pub(crate) fn code_scroll(&self, number: usize) -> ScrollHandle {
        let mut scrolls = self.code_scrolls.borrow_mut();
        if scrolls.len() <= number {
            scrolls.resize_with(number + 1, ScrollHandle::new);
        }
        scrolls[number].clone()
    }
}

pub(crate) fn highlight(
    blocks: &mut [Block],
    number: &mut usize,
    highlighters: &mut HashMap<usize, CodeHighlighter>,
    finished: bool,
) {
    for block in blocks {
        match block {
            Block::Code {
                lang,
                text,
                highlights,
            } => {
                let ix = *number;
                *number += 1;
                let Some(lang) = lang else {
                    highlighters.remove(&ix);
                    continue;
                };
                let continues = (highlighters.get(&ix)).is_some_and(|h| h.continues(lang, text));
                if !continues {
                    match CodeHighlighter::new(lang) {
                        Some(highlighter) => highlighters.insert(ix, highlighter),
                        None => {
                            highlighters.remove(&ix);
                            continue;
                        }
                    };
                }
                if let Some(highlighter) = highlighters.get_mut(&ix) {
                    *highlights = highlighter.highlight(text);
                }
                if finished {
                    highlighters.remove(&ix);
                }
            }
            Block::List { items, .. } => {
                for item in items {
                    highlight(&mut item.blocks, number, highlighters, finished);
                }
            }
            Block::Quote(blocks) => highlight(blocks, number, highlighters, finished),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: &str = "# Plan\n\nFirst **bold** and `code`.\n\n- one\n- two\n\n  still two\n\n\
        ```rust\nfn main() {\n\n    println!(\"hi\");\n}\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n\
        > quoted\n> more\n\n1. x\n2. y\n\n---\n\nSome *italic*, _under_, ***both*** and ~~gone~~ text.\n\n- [ ] task\n- [x] **done**\n\n\
        ## Sub `x`\n\nSee https://example.com/a and ![img](x.png).\n\n\
        Last [link](https://kune.codes) here.\n";

    #[test]
    fn streaming_ends_up_the_same_as_parsing_at_once() {
        let mut markdown = Markdown::default();
        for (ix, _) in DOC.char_indices().skip(1) {
            markdown.set_source(&DOC[..ix], true);
        }
        markdown.set_source(DOC, false);
        let streamed: Vec<_> = markdown.blocks().cloned().collect();
        let at_once: Vec<_> = Markdown::new(DOC, false).blocks().cloned().collect();
        assert_eq!(streamed, at_once);
        assert!(markdown.stable.len() > 5);
        assert!(markdown.highlighters.is_empty());

        let mut plain = streamed;
        for block in &mut plain {
            if let Block::Code { highlights, .. } = block {
                assert!(!highlights.is_empty());
                highlights.clear();
            }
        }
        assert_eq!(plain, parse(DOC));
    }

    #[test]
    fn inline_codes_are_the_finished_ones_outside_links() {
        let source = "See `a.rs` and [`b.rs`](x).\n\n- **`c.rs`**\n\n```\nd.rs\n```\n\nThen `e.rs`";
        assert_eq!(
            Markdown::new(source, false).inline_codes(),
            ["a.rs", "c.rs", "e.rs"]
        );
        assert_eq!(Markdown::new(source, true).inline_codes(), ["a.rs", "c.rs"]);
    }

    fn inline_texts(blocks: &[Block], out: &mut Vec<String>) {
        for block in blocks {
            match block {
                Block::Paragraph(inline)
                | Block::Heading {
                    content: inline, ..
                } => out.push(inline.text.to_string()),
                Block::List { items, .. } => {
                    for item in items {
                        inline_texts(&item.blocks, out);
                    }
                }
                Block::Quote(blocks) => inline_texts(blocks, out),
                Block::Table { head, rows, .. } => (out).extend(
                    head.iter()
                        .chain(rows.iter().flatten())
                        .map(|c| c.text.to_string()),
                ),
                Block::Code { .. } | Block::Image(_) | Block::Rule => {}
            }
        }
    }

    #[test]
    fn markup_never_shows_while_streaming() {
        let mut markdown = Markdown::default();
        for (ix, _) in DOC.char_indices().skip(1) {
            markdown.set_source(&DOC[..ix], true);
            let blocks: Vec<_> = markdown.blocks().cloned().collect();
            let mut texts = Vec::new();
            inline_texts(&blocks, &mut texts);
            for text in texts {
                assert!(
                    !text.contains(['*', '`', '|', '[']) && text != "-",
                    "{text:?} at {:?}",
                    &DOC[..ix]
                );
            }
        }
    }

    #[test]
    fn a_link_counts_once_its_finished() {
        let mut markdown = Markdown::new("See https://a.dev/lo", true);
        assert!(markdown.web_links().is_empty());
        markdown.set_source(
            "See https://a.dev/long\n\n| [b](https://b.dev) |\n|---|\n",
            true,
        );
        assert_eq!(markdown.web_links(), ["https://a.dev/long"]);
        let rest = "\n\n- [c](src/c.rs) ![d](https://d.dev/d.png) <mailto:e@e.dev>";
        let source = format!("{}{rest}", markdown.source());
        markdown.set_source(&source, false);
        assert_eq!(
            markdown.web_links(),
            ["https://a.dev/long", "https://b.dev"]
        );
    }

    #[test]
    fn a_diagram_counts_once_its_finished() {
        let mut markdown = Markdown::new("```mermaid\ngraph TD\nA-->B\n", true);
        assert!(markdown.diagrams().is_empty());
        let source = "```mermaid\ngraph TD\nA-->B\n```\n\n```rust\nfn a() {}\n```\n\n\
            - in a list\n\n  ```mmd\n  pie\n  ```\n";
        markdown.set_source(source, true);
        assert_eq!(markdown.diagrams(), ["graph TD\nA-->B"]);
        markdown.set_source(source, false);
        assert_eq!(markdown.diagrams(), ["graph TD\nA-->B", "pie"]);
    }

    #[test]
    fn a_rewritten_source_starts_over() {
        let mut markdown = Markdown::new("a\n\nb\n\nc", true);
        markdown.set_source("x", false);
        assert_eq!(markdown.blocks().cloned().collect::<Vec<_>>(), parse("x"));
    }
}
