use crate::{
    lines::Scanner,
    parse::{Block, parse},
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
    tail: Vec<Block>,
    scanner: Scanner,
}

impl Markdown {
    pub fn new(source: &str, streaming: bool) -> Self {
        let mut markdown = Self::default();
        markdown.set_source(source, streaming);
        markdown
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    pub fn set_source(&mut self, source: &str, streaming: bool) {
        if source == self.source && streaming == self.streaming {
            return;
        }
        if !source.starts_with(self.source.as_str()) {
            *self = Self::default();
        }
        self.source.push_str(&source[self.source.len()..]);
        self.streaming = streaming;
        if let Some(boundary) = self.scanner.advance(&self.source)
            && boundary > self.stable_len
        {
            (self.stable).extend(parse(&self.source[self.stable_len..boundary]));
            self.stable_len = boundary;
        }
        let tail = &self.source[self.stable_len..];
        self.tail = if streaming {
            parse(&repair(tail))
        } else {
            parse(tail)
        };
    }

    pub fn blocks(&self) -> impl Iterator<Item = &Block> {
        self.stable.iter().chain(&self.tail)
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
        assert_eq!(streamed, parse(DOC));
        assert!(markdown.stable.len() > 5);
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
                Block::Code { .. } | Block::Rule => {}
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
    fn a_rewritten_source_starts_over() {
        let mut markdown = Markdown::new("a\n\nb\n\nc", true);
        markdown.set_source("x", false);
        assert_eq!(markdown.blocks().cloned().collect::<Vec<_>>(), parse("x"));
    }
}
