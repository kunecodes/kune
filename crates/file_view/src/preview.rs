use std::{cell::RefCell, collections::HashMap, ops::Range, rc::Rc};

use client::{Client, FilePlace, FileWatch, FilesChanged, LinkedImage};
use gpui::{
    AnyElement, App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable,
    ImageFormat, InteractiveElement, IntoElement, KeyDownEvent, ListAlignment, ListOffset,
    ListState, ObjectFit, ParentElement, Pixels, Render, SharedString, Styled, StyledImage,
    Subscription, Task, Window, div, img, list, prelude::FluentBuilder, px, white,
};
use markdown::{
    Embeds, ImageLink, Markdown, MarkdownStyle, OpenLink, Section, images, parse_document,
    render_markdown_in, row_content,
};
use mermaid::Diagram;
use percent_encoding::percent_decode_str;
use protocol::{FileRoot, LineRange};
use theme::{ActiveTheme, Theme};
use ui::{IconName, Menu, MenuItem, Scrollbar, TextSelection, keys_text};

use crate::{AddToChat, view::holds};

const MAX_WIDTH: Pixels = px(760.);
const MAX_IMAGE_HEIGHT: Pixels = px(640.);
const MAX_DIAGRAM_HEIGHT: Pixels = px(480.);
const GAP: Pixels = px(10.);
const SIDE: Pixels = px(24.);
// Of a block that hasn't been drawn, for the scrollbar.
const BLOCK_HEIGHT: Pixels = px(48.);
const LINE_STEP: Pixels = px(40.);

pub(crate) enum PreviewEvent {
    AddToChat,
    // A link to a file.
    Open(FilePlace),
}

impl EventEmitter<PreviewEvent> for Preview {}

struct Row {
    section: Section,
    markdown: Markdown,
}

impl Row {
    fn new(section: Section) -> Self {
        Self {
            markdown: Markdown::from_block(section.block.clone()),
            section,
        }
    }
}

struct Picture {
    path: String,
    // The last one stays while it loads again.
    image: Option<LinkedImage>,
    changed: bool,
    _loading: Task<()>,
}

struct Drawing {
    // `None` while it's drawn, and for one that can't be: its code shows instead.
    diagram: Option<Diagram>,
    _drawing: Task<()>,
}

// A Markdown file as it's meant to be read, a row for each block.
pub(crate) struct Preview {
    client: Client,
    root: FileRoot,
    path: String,
    // Shared with the selection, which copies rows that aren't drawn.
    rows: Rc<RefCell<Vec<Row>>>,
    list: ListState,
    pub(crate) selection: TextSelection,
    // By their address in the file.
    pictures: HashMap<SharedString, Picture>,
    // By their source, in the theme's colors.
    drawings: HashMap<SharedString, Drawing>,
    parsing: Option<Task<()>>,
    // To go to once it's parsed.
    line: Option<usize>,
    _subscriptions: [Subscription; 2],
}

impl Preview {
    pub fn new(
        client: Client,
        root: FileRoot,
        path: String,
        watch: &Entity<FileWatch>,
        cx: &mut Context<Self>,
    ) -> Self {
        let rows = Rc::<RefCell<Vec<Row>>>::default();
        let list = ListState::new(0, ListAlignment::Top, px(1024.));
        let selection = TextSelection::default();
        selection.set_list(list.clone());
        selection.set_row_text({
            let rows = rows.clone();
            move |ix, cx| Some(row_content(&rows.borrow().get(ix)?.markdown, &|_| None, cx))
        });
        let _subscriptions = [
            cx.subscribe(watch, |this, _, event, cx| this.files_changed(event, cx)),
            cx.observe_global::<Theme>(|this, cx| {
                this.drawings.clear();
                cx.notify();
            }),
        ];
        Self {
            client,
            root,
            path,
            rows,
            list,
            selection,
            pictures: HashMap::new(),
            drawings: HashMap::new(),
            parsing: None,
            line: None,
            _subscriptions,
        }
    }

    pub fn set_text(&mut self, text: String, cx: &mut Context<Self>) {
        let parsed = cx.background_spawn(async move { parse_document(&text) });
        self.parsing = Some(cx.spawn(async move |this, cx| {
            let sections = parsed.await;
            this.update(cx, |this, cx| this.parsed(sections, cx)).ok();
        }));
    }

    // Blocks that stay the same keep their rows, and with them the place and the selection.
    fn parsed(&mut self, sections: Vec<Section>, cx: &mut Context<Self>) {
        {
            let mut rows = self.rows.borrow_mut();
            let (old, new) = changed(&rows, &sections);
            let count = sections.len();
            if rows.is_empty() {
                self.list.reset_with_uniform_height(count, BLOCK_HEIGHT);
            } else if !old.is_empty() || !new.is_empty() {
                self.list.splice(old.clone(), new.len());
                self.selection.remap_rows(|row| match row {
                    row if row < old.start => Some(row),
                    row if row >= old.end => Some(row - old.end + new.end),
                    _ => None,
                });
            }
            let mut kept: Vec<Option<Row>> = rows.drain(..).map(Some).collect();
            let shown = kept.len();
            rows.extend(sections.into_iter().enumerate().map(|(ix, section)| {
                let was = match ix {
                    ix if ix < new.start => Some(ix),
                    ix if ix >= new.end => Some(shown - (count - ix)),
                    _ => None,
                };
                match was.and_then(|was| kept[was].take()) {
                    Some(row) => Row { section, ..row },
                    None => Row::new(section),
                }
            }));

            let blocks = rows.iter().map(|row| &row.section.block);
            let urls: Vec<_> = images(blocks).into_iter().map(|link| link.url).collect();
            self.pictures.retain(|url, _| urls.contains(url));
            let sources: Vec<_> = (rows.iter())
                .flat_map(|row| row.markdown.diagrams())
                .collect();
            self.drawings.retain(|source, _| sources.contains(source));
        }
        if let Some(line) = self.line.take() {
            self.scroll_to_line(line);
        }
        cx.notify();
        // The last thing here: it drops the task this runs in.
        self.parsing = None;
    }

    // Lines count from 0 here.
    pub fn show_line(&mut self, line: usize, cx: &mut Context<Self>) {
        self.line = self.parsing.is_some().then_some(line);
        self.scroll_to_line(line);
        cx.notify();
    }

    fn scroll_to_line(&self, line: usize) {
        let rows = self.rows.borrow();
        let after = rows.partition_point(|row| row.section.lines.start <= line);
        self.scroll_to_row(after.saturating_sub(1));
    }

    fn scroll_to_row(&self, row: usize) {
        self.list.scroll_to(ListOffset {
            item_ix: row,
            offset_in_item: px(0.),
        });
    }

    // The first line of what's at the top.
    pub fn top_line(&self) -> usize {
        if let Some(line) = self.line {
            return line;
        }
        let rows = self.rows.borrow();
        let top = self.list.logical_scroll_top().item_ix;
        (rows.get(top).or(rows.last())).map_or(0, |row| row.section.lines.start)
    }

    // A block's whole lines, however much of it is selected.
    pub fn selected_lines(&self) -> Option<LineRange> {
        let selected = self.selection.selected_rows()?;
        let rows = self.rows.borrow();
        let last = (*selected.end()).min(rows.len().checked_sub(1)?);
        Some(LineRange {
            start: rows.get(*selected.start())?.section.lines.start as u32 + 1,
            end: rows[last].section.lines.end as u32,
        })
    }

    fn files_changed(&mut self, event: &FilesChanged, cx: &mut Context<Self>) {
        for picture in self.pictures.values_mut() {
            picture.changed |=
                event.rescan || event.paths.iter().any(|path| holds(path, &picture.path));
        }
        cx.notify();
    }

    fn place(&self, link: &str, cx: &App) -> Option<FilePlace> {
        let store = self.client.host_store();
        let folder = store.read(cx).folder(self.root)?;
        FilePlace::of_document_link(link, &self.path, folder.as_str())
    }

    fn load_picture(&mut self, url: SharedString, cx: &mut Context<Self>) {
        let image = match self.pictures.get_mut(&url) {
            Some(picture) if !picture.changed => return,
            Some(picture) => picture.image.take(),
            None => None,
        };
        let Some(FilePlace { path, .. }) = self.place(&url, cx) else {
            return;
        };
        let load = self.client.linked_image(self.root, path.clone(), cx);
        let loading = cx.spawn({
            let url = url.clone();
            async move |this, cx| {
                let image = load.await.ok().flatten();
                this.update(cx, |this, cx| {
                    if let Some(picture) = this.pictures.get_mut(&url) {
                        picture.image = image;
                        cx.notify();
                    }
                })
                .ok();
            }
        });
        let picture = Picture {
            path,
            image,
            changed: false,
            _loading: loading,
        };
        self.pictures.insert(url, picture);
    }

    fn draw_diagram(&mut self, source: SharedString, cx: &mut Context<Self>) {
        if self.drawings.contains_key(&source) {
            return;
        }
        let (theme, renderer) = (cx.theme().clone(), cx.svg_renderer());
        let drawn = cx.background_spawn({
            let source = source.clone();
            async move { mermaid::render(&source, &theme, &renderer) }
        });
        let drawing = cx.spawn({
            let source = source.clone();
            async move |this, cx| {
                let Ok(diagram) = drawn.await else {
                    return;
                };
                this.update(cx, |this, cx| {
                    if let Some(drawing) = this.drawings.get_mut(&source) {
                        drawing.diagram = Some(diagram);
                        cx.notify();
                    }
                })
                .ok();
            }
        });
        let drawing = Drawing {
            diagram: None,
            _drawing: drawing,
        };
        self.drawings.insert(source, drawing);
    }

    pub(crate) fn open_link(&mut self, link: &str, cx: &mut Context<Self>) {
        let anchor = link.split_once('#').map(|(_, anchor)| anchor);
        let here = link.starts_with('#');
        let place = match here {
            true => None,
            false => self.place(link, cx),
        };
        // A line is one of the source, which isn't here.
        let in_it = |place: &FilePlace| place.path == self.path && place.line.is_none();
        if here || place.as_ref().is_some_and(in_it) {
            self.go_to_anchor(anchor.unwrap_or_default());
            cx.notify();
        } else if let Some(place) = place {
            cx.emit(PreviewEvent::Open(place));
        }
    }

    fn go_to_anchor(&self, anchor: &str) {
        let anchor = percent_decode_str(anchor)
            .decode_utf8_lossy()
            .to_lowercase();
        let row = match anchor.as_str() {
            "" | "top" => Some(0),
            anchor => (self.rows.borrow().iter())
                .position(|row| row.section.anchor.as_deref() == Some(anchor)),
        };
        if let Some(row) = row {
            self.scroll_to_row(row);
        }
    }

    fn on_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        let page = (self.list.viewport_bounds().size.height - LINE_STEP).max(LINE_STEP);
        match event.keystroke.key.as_str() {
            "up" => self.list.scroll_by(-LINE_STEP),
            "down" => self.list.scroll_by(LINE_STEP),
            "pageup" => self.list.scroll_by(-page),
            "pagedown" | "space" => self.list.scroll_by(page),
            "home" => self.scroll_to_row(0),
            "end" => self.list.scroll_to_end(),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    #[cfg(test)]
    pub fn row_count(&self) -> usize {
        self.rows.borrow().len()
    }

    // Their widths.
    #[cfg(test)]
    pub fn shown_pictures(&self) -> Vec<u32> {
        let pictures = self.pictures.values();
        let shown = pictures.filter_map(|picture| picture.image.as_ref());
        shown.map(|image| image.width).collect()
    }

    #[cfg(test)]
    pub fn shown_diagrams(&self) -> usize {
        let drawings = self.drawings.values();
        drawings.filter(|drawing| drawing.diagram.is_some()).count()
    }

    fn menu(&self, cx: &mut Context<Self>) -> Menu {
        let label = match self.selection.has_selection() {
            true => "Add to Chat",
            false => "Add File to Chat",
        };
        let this = cx.entity().downgrade();
        let mut add = MenuItem::new(label)
            .icon(IconName::ChatRound)
            .on_click(move |_, cx| {
                this.update(cx, |_, cx| cx.emit(PreviewEvent::AddToChat))
                    .ok();
            });
        if let Some(keys) = keymap::keys_for(&AddToChat, cx) {
            add = add.keybinding(keys_text(&keys));
        }
        self.selection.menu().item(add)
    }

    fn render_row(&mut self, ix: usize, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.rows.clone();
        let rows = rows.borrow();
        let Some(Row { markdown, .. }) = rows.get(ix) else {
            return div().into_any_element();
        };
        for image in images(markdown.blocks()) {
            self.load_picture(image.url, cx);
        }
        for source in markdown.diagrams() {
            self.draw_diagram(source, cx);
        }
        let this = cx.entity().downgrade();
        let open: OpenLink = Rc::new(move |link, _, cx| {
            this.update(cx, |this, cx| this.open_link(link, cx)).ok();
        });
        let embeds = Embeds {
            image: &|_, link: &ImageLink| {
                Some(picture(self.pictures.get(&link.url)?.image.as_ref()?))
            },
            diagram: &|_, source| Some(diagram(self.drawings.get(source)?.diagram.as_ref()?)),
            open: Some(&open),
            ..Embeds::default()
        };
        self.selection.row(ix);
        let content = render_markdown_in(
            markdown,
            format!("preview-{ix}"),
            MarkdownStyle::default(),
            &self.selection,
            embeds,
            cx,
        );
        div()
            .w_full()
            .flex()
            .justify_center()
            .px(SIDE)
            .pt(GAP)
            .when(ix + 1 == rows.len(), |row| row.pb(SIDE))
            .child(div().w_full().max_w(MAX_WIDTH).min_w_0().child(content))
            .into_any_element()
    }
}

impl Focusable for Preview {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.selection.focus_handle(cx)
    }
}

impl Render for Preview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = list(self.list.clone(), cx.processor(Self::render_row)).size_full();
        let this = cx.entity();
        div()
            .size_full()
            .relative()
            .text_color(cx.theme().colors.text)
            .on_key_down(cx.listener(Self::on_key))
            .child(
                (self.selection)
                    .area("preview", cx, |_| rows)
                    .menu(move |_, cx| this.update(cx, |this, cx| this.menu(cx)))
                    .size_full(),
            )
            .child(Scrollbar::vertical(&self.list))
    }
}

// What has to be drawn again, in the old rows and in the new.
fn changed(rows: &[Row], sections: &[Section]) -> (Range<usize>, Range<usize>) {
    let same = |(row, section): &(&Row, &Section)| row.section.block == section.block;
    let start = rows.iter().zip(sections).take_while(same).count();
    let rest = rows[start..]
        .iter()
        .rev()
        .zip(sections[start..].iter().rev());
    let end = rest.take_while(same).count();
    (start..rows.len() - end, start..sections.len() - end)
}

fn picture(linked: &LinkedImage) -> AnyElement {
    let (width, height) = (linked.width.max(1) as f32, linked.height.max(1) as f32);
    let picture = img(linked.image.clone())
        // An SVG is mostly drawn for a white page, and has no background of its own.
        .when(linked.image.format() == ImageFormat::Svg, |img| {
            img.bg(white())
        });
    fitted(picture, width, height, MAX_IMAGE_HEIGHT).into_any_element()
}

fn diagram(diagram: &Diagram) -> AnyElement {
    let picture = img(diagram.picture.clone());
    let picture = fitted(picture, diagram.width, diagram.height, MAX_DIAGRAM_HEIGHT);
    div()
        .w_full()
        .p(px(12.))
        .flex()
        .justify_center()
        .child(picture)
        .into_any_element()
}

// As large as it is, unless there's less space.
fn fitted(picture: gpui::Img, width: f32, height: f32, max_height: Pixels) -> gpui::Div {
    let ratio = width / height;
    div()
        .w(px(width).min(max_height * ratio))
        .max_w_full()
        .aspect_ratio(ratio)
        .child(picture.size_full().object_fit(ObjectFit::Contain))
}
