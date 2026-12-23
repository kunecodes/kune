use std::{mem, ops::Range};

use gpui::SharedString;
use pulldown_cmark::{
    Alignment as CmarkAlignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd,
    TextMergeWithOffset,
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
    // A picture's alt text.
    pub image: bool,
}

// A picture in a file on the agent's machine: `url` is a path or a `file://` URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageLink {
    pub alt: SharedString,
    pub url: SharedString,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Inline {
    pub text: SharedString,
    pub spans: Vec<Span>,
    pub links: Vec<Link>,
}

impl Inline {
    // By their span.
    pub(crate) fn codes(&self) -> impl Iterator<Item = (usize, &str)> {
        (self.spans.iter().enumerate())
            .filter(|(_, span)| span.style.code && !span.style.link)
            .map(|(ix, span)| (ix, &self.text[span.range.clone()]))
    }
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
    Image(ImageLink),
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

pub(crate) const OPTIONS: Options = Options::ENABLE_TABLES
    .union(Options::ENABLE_STRIKETHROUGH)
    .union(Options::ENABLE_TASKLISTS);

pub fn parse(source: &str) -> Vec<Block> {
    let mut builder = Builder::default();
    let events = Parser::new_ext(source, OPTIONS).into_offset_iter();
    for (event, range) in TextMergeWithOffset::new(events) {
        builder.event(event, &source[range]);
    }
    builder.finish()
}

pub fn images<'a>(blocks: impl IntoIterator<Item = &'a Block>) -> Vec<ImageLink> {
    let mut found = Vec::new();
    for block in blocks {
        match block {
            Block::Image(image) => found.push(image.clone()),
            Block::List { items, .. } => {
                found.extend(items.iter().flat_map(|item| images(&item.blocks)))
            }
            Block::Quote(blocks) => found.extend(images(blocks)),
            _ => {}
        }
    }
    found
}

pub(crate) fn is_diagram(lang: &str) -> bool {
    lang.eq_ignore_ascii_case("mermaid") || lang.eq_ignore_ascii_case("mmd")
}

pub(crate) fn diagrams<'a>(blocks: impl IntoIterator<Item = &'a Block>) -> Vec<SharedString> {
    let mut found = Vec::new();
    for block in blocks {
        match block {
            Block::Code {
                lang: Some(lang),
                text,
                ..
            } if is_diagram(lang) => found.push(text.clone()),
            Block::List { items, .. } => {
                found.extend(items.iter().flat_map(|item| diagrams(&item.blocks)))
            }
            Block::Quote(blocks) => found.extend(diagrams(blocks)),
            _ => {}
        }
    }
    found
}

// The links to the web in them, without pictures'.
pub(crate) fn web_links<'a>(blocks: impl IntoIterator<Item = &'a Block>) -> Vec<SharedString> {
    (inlines(blocks).into_iter())
        .flat_map(|inline| &inline.links)
        .filter(|link| !link.image)
        .map(|link| link.url.clone())
        .filter(|url| url.starts_with("https://") || url.starts_with("http://"))
        .collect()
}

// Inline code that isn't a link already.
pub(crate) fn inline_codes<'a>(blocks: impl IntoIterator<Item = &'a Block>) -> Vec<SharedString> {
    (inlines(blocks).into_iter())
        .flat_map(|inline| inline.codes().map(|(_, code)| code.to_owned().into()))
        .collect()
}

fn inlines<'a>(blocks: impl IntoIterator<Item = &'a Block>) -> Vec<&'a Inline> {
    let mut found = Vec::new();
    for block in blocks {
        match block {
            Block::Paragraph(inline)
            | Block::Heading {
                content: inline, ..
            } => found.push(inline),
            Block::List { items, .. } => {
                found.extend(items.iter().flat_map(|item| inlines(&item.blocks)))
            }
            Block::Quote(blocks) => found.extend(inlines(blocks)),
            Block::Table { head, rows, .. } => {
                found.extend(head.iter().chain(rows.iter().flatten()))
            }
            Block::Code { .. } | Block::Image(_) | Block::Rule => {}
        }
    }
    found
}

// Pictures on the web stay links: loading one tells its server whatever an agent was talked
// into putting in the URL.
fn is_file(url: &str) -> bool {
    if url.is_empty() || url.starts_with("//") || url.starts_with(r"\\") {
        return false;
    }
    let scheme = url.split_once(':').map(|(scheme, _)| scheme);
    let scheme = scheme.filter(|s| {
        s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
    });
    scheme.is_none_or(|scheme| scheme.len() == 1 || scheme.eq_ignore_ascii_case("file"))
}

// Markdown reads the backslashes of `C:\app\.out\a.png` as escapes; this has them all.
// `markup` is the whole image.
fn windows_path<'a>(markup: &'a str, url: &str) -> Option<&'a str> {
    if !matches!(url.as_bytes(), [drive, b':', ..] if drive.is_ascii_alphabetic()) {
        return None;
    }
    let (_, rest) = markup.rsplit_once("](")?;
    let rest = rest.trim_start();
    match rest.strip_prefix('<') {
        Some(rest) => rest.split('>').next(),
        None => match rest.split_once(char::is_whitespace) {
            Some((path, _)) => Some(path),
            None => rest.strip_suffix(')'),
        },
    }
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
    // Also in `links`, for where a picture can't go: headings and table cells.
    images: Vec<Link>,
    open_images: usize,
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
                image: false,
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

    fn end_link(&mut self, image: bool) {
        if let Some((start, url)) = self.open_links.pop()
            && start < self.text.len()
        {
            self.links.push(Link {
                range: start..self.text.len(),
                url: url.into(),
                image,
            });
        }
    }

    fn start_image(&mut self, url: &str) {
        self.open_images += 1;
        self.start_link(url);
    }

    fn end_image(&mut self) {
        self.open_images = self.open_images.saturating_sub(1);
        if self.open_images == 0
            && let Some((start, url)) = self.open_links.last()
            && is_file(url)
        {
            self.images.push(Link {
                range: *start..self.text.len(),
                url: url.clone().into(),
                image: true,
            });
        }
        self.end_link(true);
    }

    // The paragraph, split around its images.
    fn paragraphs(mut self) -> Vec<Block> {
        let images = mem::take(&mut self.images);
        let inline = self.finish();
        if images.is_empty() {
            return vec![Block::Paragraph(inline)];
        }
        let mut blocks = Vec::new();
        let mut from = 0;
        for Link { range, url, .. } in images {
            blocks.extend(inline.slice(from..range.start).map(Block::Paragraph));
            from = range.end;
            let alt = inline.text[range].to_owned().into();
            blocks.push(Block::Image(ImageLink { alt, url }));
        }
        blocks.extend(inline.slice(from..inline.text.len()).map(Block::Paragraph));
        blocks
    }

    fn finish(self) -> Inline {
        Inline {
            text: self.text.into(),
            spans: self.spans,
            links: self.links,
        }
    }
}

impl Inline {
    // A part of it without the space around it; `None` if that's all there is.
    fn slice(&self, range: Range<usize>) -> Option<Inline> {
        let text = &self.text[range.clone()];
        let start = range.start + text.len() - text.trim_start().len();
        let text = text.trim();
        let end = start + text.len();
        let clip = |range: &Range<usize>| {
            let clipped = range.start.max(start)..range.end.min(end);
            (clipped.start < clipped.end).then(|| clipped.start - start..clipped.end - start)
        };
        (!text.is_empty()).then(|| Inline {
            text: text.to_owned().into(),
            spans: (self.spans.iter())
                .filter_map(|span| {
                    let style = span.style;
                    clip(&span.range).map(|range| Span { range, style })
                })
                .collect(),
            links: (self.links.iter())
                .filter_map(|link| {
                    let link = link.clone();
                    clip(&link.range).map(|range| Link { range, ..link })
                })
                .collect(),
        })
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
pub(crate) struct Builder {
    blocks: Vec<Block>,
    frames: Vec<Frame>,
    inline: Option<(Leaf, InlineBuilder)>,
    // Tight list items have text without a paragraph around it.
    implicit: bool,
    code: Option<(Option<SharedString>, String)>,
    html: Option<String>,
    // Leaves comments out. A message shows them, as what an agent wrote.
    document: bool,
}

impl Builder {
    pub fn for_document() -> Self {
        Self {
            document: true,
            ..Self::default()
        }
    }

    // The top-level blocks finished since the last call.
    pub fn take_blocks(&mut self) -> Vec<Block> {
        self.flush_implicit();
        mem::take(&mut self.blocks)
    }

    // `markup` is the event's source: for a start, up to its end.
    pub fn event(&mut self, event: Event, markup: &str) {
        match event {
            Event::Start(Tag::Image { dest_url, .. }) => {
                let url = windows_path(markup, &dest_url).unwrap_or(&dest_url);
                self.inline().start_image(url)
            }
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
            Event::InlineHtml(html) if self.document && html.starts_with("<!--") => {}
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
            Tag::Link { dest_url, .. } => self.inline().start_link(&dest_url),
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
                if let Some(mut html) = self.html.take() {
                    if self.document {
                        html = without_comments(&html);
                    }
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
            TagEnd::Link => self.inline().end_link(false),
            TagEnd::Image => self.inline().end_image(),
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
        match leaf {
            Leaf::Paragraph => {
                for block in inline.paragraphs() {
                    self.push_block(block);
                }
            }
            Leaf::Heading(level) => {
                let content = inline.finish();
                self.push_block(Block::Heading { level, content })
            }
            Leaf::Cell => {
                if let Some(Frame::Table { row, .. }) = self.frames.last_mut() {
                    row.push(inline.finish());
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

fn without_comments(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    while let Some((before, comment)) = rest.split_once("<!--") {
        out.push_str(before);
        // One without an end goes on to the end.
        rest = comment.split_once("-->").map_or("", |(_, after)| after);
    }
    out.push_str(rest);
    out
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

    fn image(alt: &str, url: &str) -> Block {
        Block::Image(ImageLink {
            alt: alt.to_owned().into(),
            url: url.to_owned().into(),
        })
    }

    #[test]
    fn images_in_files_are_blocks_of_their_own() {
        assert_eq!(
            parse("![Kune logo](assets/logo.svg)"),
            [image("Kune logo", "assets/logo.svg")]
        );
        let blocks =
            parse("Before **b** ![](a.png)![two](<b c.png> \"t\") after [x](https://x.dev)");
        assert_eq!(paragraph(&blocks).text.as_ref(), "Before b");
        assert_eq!(blocks[1..3], [image("", "a.png"), image("two", "b c.png")]);
        let after = paragraph(&blocks[3..]);
        assert_eq!(after.text.as_ref(), "after x");
        assert_eq!(after.links[0].range, 6..7);
        assert_eq!(after.spans[0].range, 6..7);

        let linked = parse("[![a ![b](b.png)](a.png)](https://x.dev)");
        assert_eq!(linked, [image("a b", "a.png")]);
        let nested = parse("- one ![a](a.png)\n\n> ![b](b.png)");
        let urls: Vec<_> = images(&nested).into_iter().map(|i| i.url).collect();
        assert_eq!(urls, ["a.png", "b.png"]);
    }

    #[test]
    fn images_take_every_kind_of_path() {
        for (url, path) in [
            ("/home/me/a.png", "/home/me/a.png"),
            ("C:/app/a.png", "C:/app/a.png"),
            ("/C:/app/a.png", "/C:/app/a.png"),
            ("file:///C:/app/a.png", "file:///C:/app/a.png"),
            (r"C:\app\.out\_a(1).png", r"C:\app\.out\_a(1).png"),
            (r"<C:\my app\.out\a.png>", r"C:\my app\.out\a.png"),
            (r#"C:\app\.out\a.png "Title""#, r"C:\app\.out\a.png"),
            (r"C:\.out\a.png", r"C:\.out\a.png"),
        ] {
            assert_eq!(parse(&format!("![a]({url})")), [image("a", path)]);
        }
    }

    #[test]
    fn images_elsewhere_stay_links() {
        for url in [
            "https://a.dev/a.png",
            "//a.dev/a.png",
            "data:image/png;base64,iVBO",
        ] {
            let blocks = parse(&format!("see ![a]({url}) there"));
            let inline = paragraph(&blocks);
            assert_eq!(inline.text.as_ref(), "see a there");
            assert_eq!(inline.links[0].url.as_ref(), url);
        }
        let heading = parse("# ![a](a.png)");
        assert!(matches!(&heading[0], Block::Heading { content, .. } if content.links.len() == 1));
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
