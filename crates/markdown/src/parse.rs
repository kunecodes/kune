use std::{mem, ops::Range};

use gpui::SharedString;
use pulldown_cmark::{
    Alignment as CmarkAlignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd,
    TextMergeStream,
};

use crate::highlight::Token;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InlineStyle {
    pub bold: bool,
    pub italic: bool,
    pub strikethrough: bool,
    pub code: bool,
    pub link: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub range: Range<usize>,
    pub style: InlineStyle,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub range: Range<usize>,
    pub url: SharedString,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Inline {
    pub text: SharedString,
    pub spans: Vec<Span>,
    pub links: Vec<Link>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alignment {
    None,
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListItem {
    pub checked: Option<bool>,
    pub blocks: Vec<Block>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    Paragraph(Inline),
    Heading {
        level: u8,
        content: Inline,
    },
    Code {
        lang: Option<SharedString>,
        text: SharedString,
        // Filled in by `Markdown`; `parse` leaves it empty.
        highlights: Vec<(Range<usize>, Token)>,
    },
    List {
        start: Option<u64>,
        items: Vec<ListItem>,
    },
    Quote(Vec<Block>),
    Table {
        alignments: Vec<Alignment>,
        head: Vec<Inline>,
        rows: Vec<Vec<Inline>>,
    },
    Rule,
}

pub fn parse(source: &str) -> Vec<Block> {
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut builder = Builder::default();
    for event in TextMergeStream::new(Parser::new_ext(source, options)) {
        builder.event(event);
    }
    builder.finish()
}

#[derive(Default)]
struct InlineBuilder {
    text: String,
    spans: Vec<Span>,
    links: Vec<Link>,
    bold: u32,
    italic: u32,
    strikethrough: u32,
    open_links: Vec<(usize, String)>,
}

impl InlineBuilder {
    fn style(&self, code: bool) -> InlineStyle {
        InlineStyle {
            bold: self.bold > 0,
            italic: self.italic > 0,
            strikethrough: self.strikethrough > 0,
            code,
            link: !self.open_links.is_empty(),
        }
    }

    fn push(&mut self, text: &str, code: bool) {
        if code || !self.open_links.is_empty() {
            self.push_styled(text, self.style(code));
            return;
        }
        let mut rest = text;
        while let Some(url) = find_url(rest) {
            self.push_styled(&rest[..url.start], self.style(false));
            let start = self.text.len();
            let style = InlineStyle {
                link: true,
                ..self.style(false)
            };
            self.push_styled(&rest[url.clone()], style);
            self.links.push(Link {
                range: start..self.text.len(),
                url: rest[url.clone()].to_owned().into(),
            });
            rest = &rest[url.end..];
        }
        self.push_styled(rest, self.style(false));
    }

    fn push_styled(&mut self, text: &str, style: InlineStyle) {
        if text.is_empty() {
            return;
        }
        let start = self.text.len();
        self.text.push_str(text);
        if style == InlineStyle::default() {
            return;
        }
        let end = self.text.len();
        match self.spans.last_mut() {
            Some(last) if last.range.end == start && last.style == style => last.range.end = end,
            _ => self.spans.push(Span {
                range: start..end,
                style,
            }),
        }
    }

    fn start_link(&mut self, url: &str) {
        self.open_links.push((self.text.len(), url.to_owned()));
    }

    fn end_link(&mut self) {
        if let Some((start, url)) = self.open_links.pop()
            && start < self.text.len()
        {
            self.links.push(Link {
                range: start..self.text.len(),
                url: url.into(),
            });
        }
    }

    fn finish(self) -> Inline {
        Inline {
            text: self.text.into(),
            spans: self.spans,
            links: self.links,
        }
    }
}

// Bare URLs, which CommonMark leaves as text but GFM (and every chat UI) links.
fn find_url(text: &str) -> Option<Range<usize>> {
    let mut from = 0;
    while let Some(found) = text[from..].find("http") {
        let start = from + found;
        from = start + 4;
        let rest = &text[start..];
        let scheme = if rest.starts_with("https://") {
            8
        } else if rest.starts_with("http://") {
            7
        } else {
            continue;
        };
        if text[..start]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric())
        {
            continue;
        }
        let mut end = rest
            .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '`'))
            .unwrap_or(rest.len());
        loop {
            let url = &rest[..end];
            let Some(last) = url.chars().next_back() else {
                break;
            };
            let unbalanced = last == ')' && url.matches(')').count() > url.matches('(').count();
            if unbalanced || matches!(last, '.' | ',' | ':' | ';' | '!' | '?' | '\'' | '*' | '_') {
                end -= last.len_utf8();
            } else {
                break;
            }
        }
        if end > scheme {
            return Some(start..start + end);
        }
    }
    None
}

enum Frame {
    Quote(Vec<Block>),
    List {
        start: Option<u64>,
        items: Vec<ListItem>,
    },
    Item(ListItem),
    Table {
        alignments: Vec<Alignment>,
        head: Vec<Inline>,
        rows: Vec<Vec<Inline>>,
        row: Vec<Inline>,
    },
}

enum Leaf {
    Paragraph,
    Heading(u8),
    Cell,
}

#[derive(Default)]
struct Builder {
    blocks: Vec<Block>,
    frames: Vec<Frame>,
    inline: Option<(Leaf, InlineBuilder)>,
    // Tight list items have text without a paragraph around it.
    implicit: bool,
    code: Option<(Option<SharedString>, String)>,
    html: Option<String>,
}

impl Builder {
    fn event(&mut self, event: Event) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(text) => {
                if let Some((_, code)) = &mut self.code {
                    code.push_str(&text);
                } else if let Some(html) = &mut self.html {
                    html.push_str(&text);
                } else {
                    self.inline().push(&text, false);
                }
            }
            Event::Code(text) => self.inline().push(&text, true),
            Event::Html(html) => match &mut self.html {
                Some(block) => block.push_str(&html),
                None => self.inline().push(&html, false),
            },
            Event::InlineHtml(html) => {
                let tag = html.trim().to_ascii_lowercase();
                let text = if matches!(tag.as_str(), "<br>" | "<br/>" | "<br />") {
                    "\n"
                } else {
                    &html
                };
                self.inline().push(text, false);
            }
            Event::SoftBreak => self.inline().push(" ", false),
            Event::HardBreak => self.inline().push("\n", false),
            Event::Rule => {
                self.flush_implicit();
                self.push_block(Block::Rule);
            }
            Event::TaskListMarker(checked) => {
                if let Some(Frame::Item(item)) = self.frames.last_mut() {
                    item.checked = Some(checked);
                }
            }
            _ => {}
        }
    }

    fn start(&mut self, tag: Tag) {
        match tag {
            Tag::Paragraph => self.open_leaf(Leaf::Paragraph),
            Tag::Heading { level, .. } => self.open_leaf(Leaf::Heading(heading_level(level))),
            Tag::TableCell => self.open_leaf(Leaf::Cell),
            Tag::CodeBlock(kind) => {
                self.flush_implicit();
                let lang = match kind {
                    CodeBlockKind::Fenced(info) => info
                        .split(|c: char| c.is_whitespace() || c == ',' || c == '{')
                        .next()
                        .filter(|lang| !lang.is_empty())
                        .map(|lang| SharedString::from(lang.to_owned())),
                    CodeBlockKind::Indented => None,
                };
                self.code = Some((lang, String::new()));
            }
            Tag::HtmlBlock => {
                self.flush_implicit();
                self.html = Some(String::new());
            }
            Tag::BlockQuote(_) => {
                self.flush_implicit();
                self.frames.push(Frame::Quote(Vec::new()));
            }
            Tag::List(start) => {
                self.flush_implicit();
                self.frames.push(Frame::List {
                    start,
                    items: Vec::new(),
                });
            }
            Tag::Item => self.frames.push(Frame::Item(ListItem {
                checked: None,
                blocks: Vec::new(),
            })),
            Tag::Table(alignments) => {
                self.flush_implicit();
                self.frames.push(Frame::Table {
                    alignments: alignments.into_iter().map(alignment).collect(),
                    head: Vec::new(),
                    rows: Vec::new(),
                    row: Vec::new(),
                });
            }
            Tag::Emphasis => self.inline().italic += 1,
            Tag::Strong => self.inline().bold += 1,
            Tag::Strikethrough => self.inline().strikethrough += 1,
            Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } => {
                self.inline().start_link(&dest_url)
            }
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::TableCell => self.close_leaf(),
            TagEnd::CodeBlock => {
                if let Some((lang, mut text)) = self.code.take() {
                    if text.ends_with('\n') {
                        text.pop();
                    }
                    self.push_block(Block::Code {
                        lang,
                        text: text.into(),
                        highlights: Vec::new(),
                    });
                }
            }
            TagEnd::HtmlBlock => {
                if let Some(html) = self.html.take() {
                    let text = html.trim_end();
                    if !text.is_empty() {
                        self.push_block(Block::Paragraph(Inline {
                            text: text.to_owned().into(),
                            ..Inline::default()
                        }));
                    }
                }
            }
            TagEnd::BlockQuote(_) => {
                self.flush_implicit();
                if let Some(Frame::Quote(blocks)) = self.frames.pop() {
                    self.push_block(Block::Quote(blocks));
                }
            }
            TagEnd::List(_) => {
                if let Some(Frame::List { start, items }) = self.frames.pop() {
                    self.push_block(Block::List { start, items });
                }
            }
            TagEnd::Item => {
                self.flush_implicit();
                if let Some(Frame::Item(item)) = self.frames.pop()
                    && let Some(Frame::List { items, .. }) = self.frames.last_mut()
                {
                    items.push(item);
                }
            }
            TagEnd::TableHead => {
                if let Some(Frame::Table { head, row, .. }) = self.frames.last_mut() {
                    *head = mem::take(row);
                }
            }
            TagEnd::TableRow => {
                if let Some(Frame::Table { rows, row, .. }) = self.frames.last_mut() {
                    rows.push(mem::take(row));
                }
            }
            TagEnd::Table => {
                if let Some(Frame::Table {
                    alignments,
                    head,
                    rows,
                    ..
                }) = self.frames.pop()
                {
                    self.push_block(Block::Table {
                        alignments,
                        head,
                        rows,
                    });
                }
            }
            TagEnd::Emphasis => self.inline().italic -= 1,
            TagEnd::Strong => self.inline().bold -= 1,
            TagEnd::Strikethrough => self.inline().strikethrough -= 1,
            TagEnd::Link | TagEnd::Image => self.inline().end_link(),
            _ => {}
        }
    }

    fn inline(&mut self) -> &mut InlineBuilder {
        if self.inline.is_none() {
            self.inline = Some((Leaf::Paragraph, InlineBuilder::default()));
            self.implicit = true;
        }
        &mut self.inline.as_mut().unwrap().1
    }

    fn open_leaf(&mut self, leaf: Leaf) {
        self.flush_implicit();
        self.inline = Some((leaf, InlineBuilder::default()));
    }

    fn close_leaf(&mut self) {
        let Some((leaf, inline)) = self.inline.take() else {
            return;
        };
        let content = inline.finish();
        match leaf {
            Leaf::Paragraph => self.push_block(Block::Paragraph(content)),
            Leaf::Heading(level) => self.push_block(Block::Heading { level, content }),
            Leaf::Cell => {
                if let Some(Frame::Table { row, .. }) = self.frames.last_mut() {
                    row.push(content);
                }
            }
        }
    }

    fn flush_implicit(&mut self) {
        if mem::take(&mut self.implicit) {
            self.close_leaf();
        }
    }

    fn push_block(&mut self, block: Block) {
        match self.frames.last_mut() {
            Some(Frame::Quote(blocks)) | Some(Frame::Item(ListItem { blocks, .. })) => {
                blocks.push(block)
            }
            _ => self.blocks.push(block),
        }
    }

    fn finish(mut self) -> Vec<Block> {
        self.flush_implicit();
        self.blocks
    }
}

fn heading_level(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

fn alignment(alignment: CmarkAlignment) -> Alignment {
    match alignment {
        CmarkAlignment::None => Alignment::None,
        CmarkAlignment::Left => Alignment::Left,
        CmarkAlignment::Center => Alignment::Center,
        CmarkAlignment::Right => Alignment::Right,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paragraph(blocks: &[Block]) -> &Inline {
        match &blocks[0] {
            Block::Paragraph(inline) => inline,
            other => panic!("expected a paragraph, got {other:?}"),
        }
    }

    #[test]
    fn nested_styles_flatten_into_disjoint_spans() {
        let blocks = parse("a **b *c* d** `e`");
        let inline = paragraph(&blocks);
        assert_eq!(inline.text.as_ref(), "a b c d e");
        let styles: Vec<_> = inline
            .spans
            .iter()
            .map(|s| (&inline.text[s.range.clone()], s.style))
            .collect();
        let bold = InlineStyle {
            bold: true,
            ..Default::default()
        };
        assert_eq!(
            styles,
            [
                ("b ", bold),
                (
                    "c",
                    InlineStyle {
                        italic: true,
                        ..bold
                    }
                ),
                (" d", bold),
                (
                    "e",
                    InlineStyle {
                        code: true,
                        ..Default::default()
                    }
                ),
            ]
        );
    }

    #[test]
    fn links_and_bare_urls() {
        let blocks = parse("see [docs](https://a.dev) or https://b.dev/x_(y). done");
        let inline = paragraph(&blocks);
        let links: Vec<_> = inline
            .links
            .iter()
            .map(|l| (&inline.text[l.range.clone()], l.url.as_ref()))
            .collect();
        assert_eq!(
            links,
            [
                ("docs", "https://a.dev"),
                ("https://b.dev/x_(y)", "https://b.dev/x_(y)")
            ]
        );
    }

    #[test]
    fn tight_list_items_get_paragraphs() {
        let blocks = parse("- one\n  - nested\n- [x] two\n");
        let Block::List { start, items } = &blocks[0] else {
            panic!("expected a list");
        };
        assert_eq!(*start, None);
        assert_eq!(items.len(), 2);
        assert!(matches!(items[0].blocks[0], Block::Paragraph(_)));
        assert!(matches!(items[0].blocks[1], Block::List { .. }));
        assert_eq!(items[1].checked, Some(true));
    }

    #[test]
    fn code_blocks_and_tables() {
        let blocks = parse("```rust title\nfn main() {}\n```\n\n| a | b |\n|:-|-:|\n| 1 | 2 |\n");
        assert_eq!(
            blocks[0],
            Block::Code {
                lang: Some("rust".into()),
                text: "fn main() {}".into(),
                highlights: Vec::new(),
            }
        );
        let Block::Table {
            alignments,
            head,
            rows,
        } = &blocks[1]
        else {
            panic!("expected a table");
        };
        assert_eq!(alignments, &[Alignment::Left, Alignment::Right]);
        assert_eq!(head.len(), 2);
        assert_eq!(rows[0][1].text.as_ref(), "2");
    }
}
