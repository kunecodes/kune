use std::{ops::Range, rc::Rc};

use gpui::{
    AnyElement, App, Corners, Div, ElementId, FontStyle, FontWeight, HighlightStyle,
    InteractiveElement, InteractiveText, IntoElement, ParentElement, Pixels, SharedString,
    StatefulInteractiveElement, StrikethroughStyle, Styled, TransformationMatrix, UnderlineStyle,
    Window, div, fill, prelude::FluentBuilder, px, relative,
};
use link_preview::LinkIcon;
use theme::{ActiveTheme, SyntaxColors, ThemeColors};
use ui::{
    ButtonSize, Color, CopyButton, Icon, IconName, IconSize, InlineIcon, MONOSPACE, PaintIcon,
    RowContent, Scrollbar, ScrollbarSize, Text, TextSelection, TextSize, Tooltip, TooltipExt,
};

use crate::{
    Markdown,
    highlight::Token,
    links::{self, FindPreview},
    parse::{Alignment, Block, ImageLink, Inline, InlineStyle, ListItem, is_diagram},
};

const LINE_HEIGHT: f32 = 1.55;
const BLOCK_GAP: Pixels = px(10.);
const ITEM_GAP: Pixels = px(4.);
// An icon this close to the background in lightness gets a tile in the text's color under it.
const FAINT: f32 = 0.25;
const MAX_TOOLTIP: usize = 120;
const BULLETS: [&str; 3] = ["•", "◦", "▪"];

#[derive(Clone, Copy, Debug)]
pub struct MarkdownStyle {
    pub text_size: Pixels,
}

impl Default for MarkdownStyle {
    fn default() -> Self {
        Self {
            text_size: TextSize::Medium.px(),
        }
    }
}

// Draws an image, given its number in the message. `None` leaves its alt text in its place: it's
// loading, or can't be shown.
pub type DrawImage<'a> = &'a dyn Fn(usize, &ImageLink) -> Option<AnyElement>;

// Draws a mermaid code block, given its number among the code blocks and its source. `None`
// leaves the code: it's loading, or isn't valid.
pub type DrawDiagram<'a> = &'a dyn Fn(usize, &SharedString) -> Option<AnyElement>;

// What the caller draws or looks up for what a message refers to.
#[derive(Clone, Copy)]
pub struct Embeds<'a> {
    pub image: DrawImage<'a>,
    pub diagram: DrawDiagram<'a>,
    pub preview: FindPreview<'a>,
    // For a link that isn't a web page's or an email address.
    pub open: Option<&'a OpenLink>,
    pub files: Option<CodeFiles<'a>>,
}

// Inline code that names a file is a link to it.
#[derive(Clone, Copy)]
pub struct CodeFiles<'a> {
    // Where the code leads, for its tooltip. `None` leaves it as code.
    pub find: &'a dyn Fn(&str) -> Option<SharedString>,
    pub open: &'a OpenLink,
}

pub type OpenLink = Rc<dyn Fn(&str, &mut Window, &mut App)>;

impl Default for Embeds<'_> {
    fn default() -> Self {
        Self {
            image: &|_, _| None,
            diagram: &|_, _| None,
            preview: &|_| None,
            open: None,
            files: None,
        }
    }
}

// Text color comes from the parent, so a muted container gives muted markdown. `id` must be
// unique among its siblings; links, code blocks' scrolling and copy buttons key off it.
pub fn render_markdown(
    markdown: &Markdown,
    id: impl Into<SharedString>,
    style: MarkdownStyle,
    cx: &App,
) -> AnyElement {
    let id = id.into();
    markdown
        .selection()
        .area(ElementId::NamedInteger(id.clone(), 0), cx, |selection| {
            render_blocks(markdown, id, style, selection, Embeds::default(), cx)
        })
        .text_size(style.text_size)
        .line_height(relative(LINE_HEIGHT))
        .into_any_element()
}

// Its text goes into `selection`, an area around more than this markdown (a thread).
pub fn render_markdown_in(
    markdown: &Markdown,
    id: impl Into<SharedString>,
    style: MarkdownStyle,
    selection: &TextSelection,
    embeds: Embeds,
    cx: &App,
) -> AnyElement {
    div()
        .text_size(style.text_size)
        .line_height(relative(LINE_HEIGHT))
        .child(render_blocks(
            markdown,
            id.into(),
            style,
            selection,
            embeds,
            cx,
        ))
        .into_any_element()
}

// What copies of it while it isn't drawn, with the offsets a selection gives it when it is.
pub fn row_content(markdown: &Markdown, find_preview: FindPreview, cx: &App) -> RowContent {
    let selection = TextSelection::default();
    render_blocks(
        markdown,
        "row".into(),
        MarkdownStyle::default(),
        &selection,
        Embeds {
            preview: find_preview,
            ..Embeds::default()
        },
        cx,
    );
    RowContent::Texts(selection)
}

fn render_blocks(
    markdown: &Markdown,
    id: SharedString,
    style: MarkdownStyle,
    selection: &TextSelection,
    embeds: Embeds,
    cx: &App,
) -> Div {
    let mut renderer = Renderer {
        markdown,
        id,
        next: 0,
        code_blocks: 0,
        images: 0,
        embeds,
        style,
        colors: cx.theme().colors.clone(),
        syntax: cx.theme().syntax.clone(),
        selection: selection.clone(),
    };
    renderer.blocks(markdown.blocks(), 0, BLOCK_GAP)
}

struct Renderer<'a> {
    markdown: &'a Markdown,
    id: SharedString,
    next: u64,
    code_blocks: usize,
    images: usize,
    embeds: Embeds<'a>,
    style: MarkdownStyle,
    colors: ThemeColors,
    syntax: SyntaxColors,
    selection: TextSelection,
}

impl Renderer<'_> {
    fn next_id(&mut self) -> ElementId {
        self.next += 1;
        ElementId::NamedInteger(self.id.clone(), self.next)
    }

    fn line_height(&self) -> Pixels {
        self.style.text_size * LINE_HEIGHT
    }

    fn blocks<'b>(
        &mut self,
        blocks: impl IntoIterator<Item = &'b Block>,
        depth: usize,
        gap: Pixels,
    ) -> Div {
        let children: Vec<_> = (blocks.into_iter().enumerate())
            .map(|(ix, block)| {
                if ix > 0 && gap == BLOCK_GAP {
                    self.selection.block_break();
                }
                self.block(block, depth)
            })
            .collect();
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(gap)
            .children(children)
    }

    fn block(&mut self, block: &Block, depth: usize) -> AnyElement {
        match block {
            Block::Paragraph(inline) => self.inline(inline, "\n"),
            Block::Image(image) => self.image(image),
            Block::Heading { level, content } => self.heading(*level, content),
            Block::Code {
                lang,
                text,
                highlights,
            } => self.code_block(lang.clone(), text.clone(), highlights),
            Block::List { start, items } => self.list(*start, items, depth),
            Block::Quote(blocks) => div()
                .border_l_2()
                .border_color(self.colors.border)
                .pl(px(12.))
                .text_color(self.colors.muted)
                .child(self.blocks(blocks, depth, BLOCK_GAP))
                .into_any_element(),
            Block::Table {
                alignments,
                head,
                rows,
            } => self.table(alignments, head, rows),
            Block::Rule => div()
                .my(px(4.))
                .h(px(1.))
                .bg(self.colors.border)
                .into_any_element(),
        }
    }

    fn inline(&mut self, inline: &Inline, separator: &'static str) -> AnyElement {
        let titled = links::titled(inline, self.embeds.preview);
        let has_previews = titled.is_some();
        let shown;
        let (inline, copies, icons) = match titled {
            Some(titled) => {
                shown = titled.inline;
                (&shown, titled.copies, titled.icons)
            }
            None => (inline, Vec::new(), Vec::new()),
        };
        let files: Vec<(usize, SharedString)> = match self.embeds.files {
            Some(files) => (inline.codes())
                .filter_map(|(span, code)| Some((span, (files.find)(code)?)))
                .collect(),
            None => Vec::new(),
        };
        let highlights: Vec<_> = (inline.spans.iter().enumerate())
            .map(|(ix, span)| {
                let mut style = span.style;
                style.link |= files.iter().any(|(file, _)| *file == ix);
                (span.range.clone(), self.highlight(style))
            })
            .collect();
        let monospace: Vec<_> = (inline.spans.iter())
            .filter(|span| span.style.code)
            .map(|span| (span.range.clone(), SharedString::new_static(MONOSPACE)))
            .collect();
        let icons = (icons.into_iter())
            .map(|(range, icon)| InlineIcon {
                range,
                paint: self.paint_icon(icon),
            })
            .collect();
        let mut text = (self.selection)
            .text_copying(inline.text.clone(), highlights, separator, copies)
            .with_icons(icons);
        if !monospace.is_empty() {
            text = text.with_font_family_overrides(monospace);
        }
        if inline.links.is_empty() && files.is_empty() {
            return text.into_any_element();
        }
        let mut ranges: Vec<_> = inline.links.iter().map(|link| link.range.clone()).collect();
        let urls: Vec<SharedString> = inline.links.iter().map(|link| link.url.clone()).collect();
        let id = self.next_id();
        let selection = self.selection.clone();
        let open = self.embeds.open.cloned();
        let mut tooltips = Vec::new();
        // A title can say anything; this is where it goes.
        if has_previews {
            let addresses = (urls.iter()).map(|url| Tooltip::new(links::shorten(url, MAX_TOOLTIP)));
            tooltips.extend(ranges.iter().cloned().zip(addresses));
        }
        let open_file = self.embeds.files.map(|files| files.open.clone());
        let mut codes: Vec<SharedString> = Vec::new();
        for (span, leads_to) in files {
            let range = inline.spans[span].range.clone();
            codes.push(inline.text[range.clone()].to_owned().into());
            tooltips.push((range.clone(), Tooltip::new(leads_to)));
            ranges.push(range);
        }
        if !tooltips.is_empty() {
            text = text.with_tooltips(self.next_id(), tooltips);
        }
        text.wrap(|text| {
            InteractiveText::new(id, text).on_click(ranges, move |ix, window, cx| {
                // A drag that starts and ends on the same link selects rather than opens it.
                if selection.has_selection() {
                    return;
                }
                let Some(url) = urls.get(ix) else {
                    if let (Some(code), Some(open)) = (codes.get(ix - urls.len()), &open_file) {
                        open(code, window, cx);
                    }
                    return;
                };
                if opens_in_browser(url) {
                    cx.open_url(url);
                } else if let Some(open) = &open {
                    open(url, window, cx);
                }
            })
        })
        .into_any_element()
    }

    fn paint_icon(&self, icon: Option<LinkIcon>) -> PaintIcon {
        let (muted, text, background) = (self.colors.muted, self.colors.text, self.colors.bg);
        Box::new(move |bounds, window, cx| {
            let Some(LinkIcon { image, lightness }) = icon else {
                let globe = IconName::Globe.path().into();
                let unit = TransformationMatrix::unit();
                window.paint_svg(bounds, globe, None, unit, muted, cx).ok();
                return;
            };
            let radius = bounds.size.width * 0.2;
            let faint = lightness.is_some_and(|l| (l - background.l).abs() < FAINT);
            let inner = match faint {
                true => {
                    window.paint_quad(fill(bounds, text).corner_radii(radius));
                    bounds.dilate(-bounds.size.width * 0.1)
                }
                false => bounds,
            };
            window
                .paint_image(inner, inner, Corners::all(radius), image, 0, false)
                .ok();
        })
    }

    // Not part of the selection, whether it's drawn or not: the offsets after it would move once
    // it loads.
    fn image(&mut self, image: &ImageLink) -> AnyElement {
        let number = self.images;
        self.images += 1;
        if let Some(drawn) = (self.embeds.image)(number, image) {
            return drawn;
        }
        let name = match image.alt.is_empty() {
            true => image.url.clone(),
            false => image.alt.clone(),
        };
        div()
            .id(self.next_id())
            .flex()
            .items_center()
            .gap(px(6.))
            .max_w_full()
            .text_color(self.colors.muted)
            .child(
                Icon::new(IconName::Image)
                    .icon_size(IconSize::Small)
                    .color(Color::Muted),
            )
            .child(div().min_w_0().truncate().child(name))
            .with_tooltip(Tooltip::new(image.url.clone()))
            .into_any_element()
    }

    fn highlight(&self, style: InlineStyle) -> HighlightStyle {
        let link = self.colors.info;
        HighlightStyle {
            color: style.link.then_some(link),
            font_weight: style.bold.then_some(FontWeight::SEMIBOLD),
            font_style: style.italic.then_some(FontStyle::Italic),
            background_color: style.code.then_some(self.colors.raised),
            underline: style.link.then_some(UnderlineStyle {
                thickness: px(1.),
                color: Some(link.opacity(0.4)),
                wavy: false,
            }),
            strikethrough: style.strikethrough.then_some(StrikethroughStyle {
                thickness: px(1.),
                color: None,
            }),
            fade_out: None,
        }
    }

    fn heading(&mut self, level: u8, content: &Inline) -> AnyElement {
        let scale = match level {
            1 => 1.45,
            2 => 1.25,
            3 => 1.1,
            _ => 1.,
        };
        div()
            .when(level <= 2, |this| this.pt(px(4.)))
            .text_size(self.style.text_size * scale)
            .line_height(relative(1.35))
            .font_weight(FontWeight::SEMIBOLD)
            .child(self.inline(content, "\n"))
            .into_any_element()
    }

    fn code_block(
        &mut self,
        lang: Option<SharedString>,
        text: SharedString,
        highlights: &[(Range<usize>, Token)],
    ) -> AnyElement {
        let number = self.code_blocks;
        self.code_blocks += 1;
        // By its number, as `next_id` moves when a link before it gets its preview.
        let copy_id = SharedString::from(format!("{}-copy", self.id));
        let copy = CopyButton::new((copy_id, number), text.clone()).size(ButtonSize::XSmall);
        let diagram = (lang.as_deref().is_some_and(is_diagram))
            .then(|| (self.embeds.diagram)(number, &text))
            .flatten();
        let highlights: Vec<_> = (highlights.iter())
            .map(|(range, token)| (range.clone(), token_style(*token, &self.syntax)))
            .collect();
        // Added for a diagram too, so selecting across one copies its source and the offsets stay.
        let code = self.selection.text(text, highlights, "\n");
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .h(px(28.))
            .pl(px(12.))
            .pr(px(4.))
            .border_b_1()
            .border_color(self.colors.border)
            .child(
                Text::new(lang.unwrap_or_default())
                    .size(TextSize::XSmall)
                    .color(Color::Muted),
            )
            .child(copy);
        let frame = div()
            .flex()
            .flex_col()
            .rounded(px(8.))
            .border_1()
            .border_color(self.colors.border)
            .bg(self.colors.surface)
            .overflow_hidden()
            .child(header);
        if let Some(diagram) = diagram {
            return frame.child(diagram).into_any_element();
        }
        let scroll = self.markdown.code_scroll(number);
        let body = div()
            .id(self.next_id())
            .flex()
            .overflow_x_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&scroll)
            .px(px(12.))
            .py(px(10.))
            .child(
                div()
                    .flex_none()
                    .font_family(MONOSPACE)
                    .text_size(self.style.text_size - px(1.))
                    .line_height(relative(1.5))
                    .whitespace_nowrap()
                    .child(code),
            );
        frame
            .child(body)
            .child(Scrollbar::horizontal(&scroll).size(ScrollbarSize::Small))
            .into_any_element()
    }

    fn list(&mut self, start: Option<u64>, items: &[ListItem], depth: usize) -> AnyElement {
        let marker_width = match start {
            Some(start) => {
                let last = start + items.len().saturating_sub(1) as u64;
                px(last.to_string().len() as f32 * 7.5 + 12.)
            }
            None => px(18.),
        };
        let line_height = self.line_height();
        let muted = self.colors.muted;
        let rows: Vec<_> = (items.iter().enumerate())
            .map(|(ix, item)| {
                let marker = div()
                    .flex_none()
                    .w(marker_width)
                    .h(line_height)
                    .flex()
                    .items_center()
                    .text_color(muted);
                let marker = match (item.checked, start) {
                    (Some(checked), _) => marker.child(self.checkbox(checked)),
                    (None, Some(start)) => marker
                        .justify_end()
                        .pr(px(6.))
                        .child(format!("{}.", start + ix as u64)),
                    (None, None) => marker.pl(px(4.)).child(BULLETS[depth % BULLETS.len()]),
                };
                div()
                    .flex()
                    .items_start()
                    .child(marker)
                    .child(div().flex_1().min_w_0().child(self.blocks(
                        &item.blocks,
                        depth + 1,
                        px(6.),
                    )))
                    .into_any_element()
            })
            .collect();
        div()
            .flex()
            .flex_col()
            .gap(ITEM_GAP)
            .children(rows)
            .into_any_element()
    }

    fn checkbox(&self, checked: bool) -> Div {
        div()
            .size(px(14.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(3.))
            .border_1()
            .border_color(if checked {
                self.colors.accent
            } else {
                self.colors.muted
            })
            .when(checked, |this| {
                this.bg(self.colors.accent).child(
                    Icon::new(IconName::Check)
                        .icon_size(IconSize::XSmall)
                        .text_color(self.colors.accent_fg),
                )
            })
    }

    fn table(
        &mut self,
        alignments: &[Alignment],
        head: &[Inline],
        rows: &[Vec<Inline>],
    ) -> AnyElement {
        let columns = alignments.len().max(head.len());
        let mut children = vec![self.table_row(head, alignments, columns, true, true)];
        for row in rows {
            children.push(self.table_row(row, alignments, columns, false, false));
        }
        div()
            .flex()
            .flex_col()
            .rounded(px(6.))
            .border_1()
            .border_color(self.colors.border)
            .overflow_hidden()
            .children(children)
            .into_any_element()
    }

    fn table_row(
        &mut self,
        cells: &[Inline],
        alignments: &[Alignment],
        columns: usize,
        header: bool,
        first: bool,
    ) -> Div {
        let border = self.colors.border;
        let cells: Vec<_> = (0..columns)
            .map(|ix| {
                let cell = div()
                    .flex_1()
                    .min_w_0()
                    .px(px(10.))
                    .py(px(6.))
                    .when(ix > 0, |this| this.border_l_1().border_color(border));
                let cell = match alignments.get(ix) {
                    Some(Alignment::Center) => cell.text_center(),
                    Some(Alignment::Right) => cell.text_right(),
                    _ => cell,
                };
                let separator = if ix + 1 == columns { "\n" } else { "\t" };
                cell.children(cells.get(ix).map(|content| self.inline(content, separator)))
            })
            .collect();
        div()
            .flex()
            .when(!first, |this| this.border_t_1().border_color(border))
            .when(header, |this| {
                this.bg(self.colors.surface)
                    .font_weight(FontWeight::SEMIBOLD)
            })
            .children(cells)
    }
}

pub fn token_style(token: Token, syntax: &SyntaxColors) -> HighlightStyle {
    let color = match token {
        Token::Comment => syntax.comment,
        Token::Keyword => syntax.keyword,
        Token::String => syntax.string,
        Token::Number => syntax.number,
        Token::Constant => syntax.constant,
        Token::Function => syntax.function,
        Token::Type => syntax.r#type,
        Token::Tag => syntax.tag,
        Token::Attribute => syntax.attribute,
        Token::Property => syntax.property,
        Token::Inserted => syntax.inserted,
        Token::Deleted => syntax.deleted,
    };
    HighlightStyle {
        color: Some(color),
        font_style: (token == Token::Comment).then_some(FontStyle::Italic),
        ..HighlightStyle::default()
    }
}

fn opens_in_browser(url: &str) -> bool {
    ["https://", "http://", "mailto:"]
        .iter()
        .any(|scheme| url.starts_with(scheme))
}
