use std::{ops::Range, path::PathBuf, sync::Arc};

use client::{Client, ClientError, FilePlace, FileText, FileWatch, FilesChanged, LinkedImage};
use gpui::{
    Action, AnyElement, App, AppContext, ClipboardItem, Context, Entity, EventEmitter, FocusHandle,
    Focusable, InteractiveElement, IntoElement, ObjectFit, ParentElement, Pixels, Render,
    SharedString, Styled, StyledImage, Subscription, Task, Window, div, img, point,
    prelude::FluentBuilder, px,
};
use gpui_base::input::{
    Cut, DiagnosticColors, Editor, EditorState, InputEditorStyle, InputEvent, Paste, RopeExt,
};
use protocol::{ErrorCode, FileRoot, LineRange, MAX_FILE_TEXT};
use theme::ActiveTheme;
use ui::{
    Button, ButtonSize, ButtonVariant, Color, ContextMenu, IconName, InputSize, MONOSPACE, Menu,
    MenuItem, Side, Text, TextInput, TextInputEvent, TextSize, Tooltip, TooltipExt, keys_text,
};

use crate::{
    AddToChat, CONTEXT, FileKey, Find, FindNext, FindPrevious, Replace, Save, TogglePreview,
    change::{changes, moved},
    edit::{OnDisk, Trouble},
    gutter::Marks,
    highlighter::{SyntaxHighlighter, ThemeStyles},
    preview::{Preview, PreviewEvent},
    scrollbar,
};

pub(crate) const ROW: Pixels = px(20.);
// Between a match and the edge it was scrolled in from.
const MARGIN: Pixels = px(40.);

pub(crate) enum Content {
    Loading,
    Text,
    Image(LinkedImage),
    // Its size.
    NotText(u64),
    Failed(SharedString),
}

enum Loaded {
    Text(OnDisk),
    Image(LinkedImage),
    Failed(ClientError),
    NotText { size: u64 },
}

pub enum FileViewEvent {
    // The whole file without lines.
    AddToChat(Option<LineRange>),
    // A link in a preview was clicked.
    Open(FilePlace),
    // How each `FileView::save` ends.
    Saved,
    SaveFailed,
}

impl EventEmitter<FileViewEvent> for FileView {}

pub struct FileView {
    pub(crate) client: Client,
    pub(crate) key: FileKey,
    pub(crate) editor: Entity<EditorState>,
    pub(crate) marks: Entity<Marks>,
    pub(crate) content: Content,
    // Of a Markdown file.
    pub(crate) preview: Option<Entity<Preview>>,
    // Whether that shows instead of the text.
    pub(crate) previewing: bool,
    // It gets edits once it shows.
    pub(crate) preview_behind: bool,
    pub(crate) on_disk: Option<OnDisk>,
    pub(crate) unsaved: bool,
    pub(crate) trouble: Option<Trouble>,
    pub(crate) saving: Option<Task<()>>,
    // Asked for during a save, and once what's on the disk is known.
    pub(crate) save_again: bool,
    pub(crate) save_once_loaded: bool,
    // To go to once there's text.
    line: Option<u32>,
    search: Entity<TextInput>,
    pub(crate) searching: bool,
    replacement: Entity<TextInput>,
    replacing: bool,
    // A match that may still be out of view sideways.
    reveal: Option<Range<usize>>,
    pub(crate) loading: Option<Task<()>>,
    // It changed while it was being loaded or saved.
    pub(crate) stale: bool,
    focus_handle: FocusHandle,
    _watch: Entity<FileWatch>,
    _subscriptions: Vec<Subscription>,
}

impl FileView {
    // `line` counts from 1.
    pub fn new(
        client: Client,
        root: FileRoot,
        path: String,
        line: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let editor = cx.new(|cx| {
            let mut editor = EditorState::new(window, cx)
                .language(language(&path).to_owned())
                .soft_wrap(false)
                .searchable(false);
            editor.set_highlighter_factory(SyntaxHighlighter::factory(), cx);
            editor.set_readonly(true, cx);
            editor
        });
        let search = cx.new(|cx| {
            TextInput::new(window, cx)
                .placeholder("Find")
                .size(InputSize::Small)
        });
        let replacement = cx.new(|cx| {
            TextInput::new(window, cx)
                .placeholder("Replace with")
                .size(InputSize::Small)
        });
        let marks = cx.new(|cx| Marks::new(client.clone(), root, path.clone(), editor.clone(), cx));
        let scrollbars = scrollbar::renderer(&editor, &marks);
        editor.update(cx, |editor, _| {
            editor.set_scrollbar_renderer(Some(scrollbars))
        });
        let watch = client.watch_files(root, cx);
        let preview = is_markdown(&path)
            .then(|| cx.new(|cx| Preview::new(client.clone(), root, path.clone(), &watch, cx)));
        let mut _subscriptions = vec![
            cx.observe(&editor, |this, editor, cx| {
                // Escape in the editor ends its search.
                this.searching &= editor.read(cx).search_session().is_active();
                cx.notify();
            }),
            cx.subscribe(&editor, |this, _, event, cx| {
                if let InputEvent::Change = event {
                    this.edited(cx);
                }
            }),
            cx.subscribe(&search, Self::on_search_event),
            cx.subscribe_in(&replacement, window, |this, _, event, window, cx| {
                if let TextInputEvent::Submitted = event {
                    this.replace_match(window, cx);
                }
            }),
            cx.subscribe_in(
                &watch,
                window,
                |this, _, event: &FilesChanged, window, cx| {
                    if event.rescan || event.paths.iter().any(|path| holds(path, &this.key.path)) {
                        this.load(window, cx);
                    }
                    if event.rescan {
                        this.marks.update(cx, |marks, cx| marks.read(cx));
                    }
                },
            ),
        ];
        if let Some(preview) = &preview {
            let subscription =
                cx.subscribe_in(preview, window, |this, _, event, window, cx| match event {
                    PreviewEvent::AddToChat => this.add_to_chat(window, cx),
                    PreviewEvent::Open(place) => cx.emit(FileViewEvent::Open(place.clone())),
                });
            _subscriptions.push(subscription);
        }
        let key = FileKey {
            host: client.host_id(),
            root,
            path,
        };
        let mut this = Self {
            client,
            key,
            editor,
            marks,
            content: Content::Loading,
            // A line is one of the source.
            previewing: preview.is_some() && line.is_none(),
            preview,
            preview_behind: false,
            on_disk: None,
            unsaved: false,
            trouble: None,
            saving: None,
            save_again: false,
            save_once_loaded: false,
            line: None,
            search,
            searching: false,
            replacement,
            replacing: false,
            reveal: None,
            loading: None,
            stale: false,
            focus_handle: cx.focus_handle(),
            _watch: watch,
            _subscriptions,
        };
        this.restore_unsaved(window, cx);
        if let Some(line) = line {
            this.go_to_line(line, cx);
        }
        this.load(window, cx);
        this
    }

    // Counts from 1.
    pub fn go_to_line(&mut self, line: u32, cx: &mut Context<Self>) {
        self.previewing = false;
        cx.notify();
        if !matches!(self.content, Content::Text) {
            self.line = Some(line);
            return;
        }
        self.editor.update(cx, |editor, cx| {
            let row = (line.saturating_sub(1) as usize).min(editor.text().lines_len() - 1);
            let start = editor.text().line_start_offset(row);
            editor.set_selected_range(start..start, cx);
            // Without a height yet, a few rows are enough to see what it's in.
            let above = (editor.input_bounds().size.height / 3.).max(ROW * 5.);
            let top = (ROW * row as f32 - above).max(px(0.));
            editor.set_scroll_offset(point(px(0.), -top), cx);
        });
    }

    pub(crate) fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.loading.is_some() || self.saving.is_some() {
            self.stale = true;
            return;
        }
        self.stale = false;
        let read = (self.client).read_file(self.key.root, self.key.path.clone(), cx);
        self.loading = Some(cx.spawn_in(window, async move |this, cx| {
            let loaded = match read.await {
                Ok(FileText {
                    text: Some(text),
                    version,
                    ..
                }) => Loaded::Text(OnDisk::new(text, version)),
                Ok(FileText {
                    size, text: None, ..
                }) => {
                    let image = this.update(cx, |this, cx| {
                        let FileKey { root, path, .. } = &this.key;
                        is_image(path).then(|| (this.client).linked_image(*root, path.clone(), cx))
                    });
                    match image {
                        Ok(Some(image)) => match image.await {
                            Ok(Some(image)) => Loaded::Image(image),
                            _ => Loaded::NotText { size },
                        },
                        _ => Loaded::NotText { size },
                    }
                }
                Err(error) => Loaded::Failed(error),
            };
            this.update_in(cx, |this, window, cx| this.loaded(loaded, window, cx))
                .ok();
        }));
    }

    fn loaded(&mut self, loaded: Loaded, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self.focus_handle(cx).is_focused(window);
        match loaded {
            Loaded::Text(disk) => {
                self.disk_changed(disk, window, cx);
                self.content = Content::Text;
                if let Some(line) = self.line.take() {
                    self.go_to_line(line, cx);
                }
            }
            Loaded::Failed(ClientError::Command(error))
                if self.unsaved && error.code == ErrorCode::NotFound =>
            {
                self.trouble = Some(Trouble::Gone);
            }
            Loaded::Image(_) | Loaded::NotText { .. } if self.unsaved => {
                self.trouble = Some(Trouble::Failed("the file isn't text anymore".into()));
            }
            Loaded::Image(image) => self.content = Content::Image(image),
            Loaded::NotText { size } => self.content = Content::NotText(size),
            // Out of reach for now; what's shown is still the best there is. A reconnect loads it
            // again.
            Loaded::Failed(ClientError::Disconnected | ClientError::Timeout)
                if matches!(self.content, Content::Text | Content::Image(_)) =>
            {
                if self.save_once_loaded {
                    let why = "not connected to this device".into();
                    self.trouble = Some(Trouble::Failed(why));
                }
            }
            Loaded::Failed(error) if self.unsaved => {
                self.trouble = Some(Trouble::Failed(failure(error)));
            }
            Loaded::Failed(error) => self.content = Content::Failed(failure(error)),
        }
        if focused {
            window.focus(&self.focus_handle(cx), cx);
        }
        cx.notify();
        // The last thing here: it drops the task this runs in.
        self.loading = None;
        match self.stale {
            true => self.load(window, cx),
            false => self.save_after_load(window, cx),
        }
    }

    // Only what differs is replaced, so the place in it, the selection and the colors stay.
    pub(crate) fn set_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.update(cx, |editor, cx| {
            let old = editor.text().to_string();
            let changes = changes(&old, text);
            if changes.is_empty() {
                return;
            }
            let selection = editor.selected_range();
            let reversed = editor.is_selection_reversed();
            let mut scroll = editor.scroll_offset();
            let first = (-scroll.y / ROW).max(0.) as usize;
            let first = first.min(editor.text().lines_len() - 1);
            let first_start = moved(&changes, editor.text().line_start_offset(first));

            editor.begin_undo_group();
            // From the last on, so the ones before stay where they are.
            for change in changes.iter().rev() {
                editor.set_selected_range(change.old.clone(), cx);
                editor.replace(text[change.new.clone()].to_owned(), window, cx);
            }

            let selection = moved(&changes, selection.start)..moved(&changes, selection.end);
            editor.set_selected_range_with_direction(selection, reversed, cx);
            editor.end_undo_group();
            let row = editor.text().offset_to_point(first_start).row;
            scroll.y -= ROW * (row as f32 - first as f32);
            editor.set_scroll_offset(scroll, cx);
        });
    }

    fn find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.content, Content::Text) {
            return;
        }
        let selected = match self.shown_preview() {
            Some(preview) => {
                let selection = preview.read(cx).selection.clone();
                self.show_source(cx);
                selection.selected_text(cx).unwrap_or_default()
            }
            None => self.editor.read(cx).selected_text().to_string(),
        };
        self.searching = true;
        self.search.update(cx, |search, cx| {
            if !selected.is_empty() && !selected.contains('\n') {
                search.set_text(selected, cx);
            }
            search.select_all_text(cx);
        });
        self.search_changed(cx);
        window.focus(&self.search.focus_handle(cx), cx);
        cx.notify();
    }

    // The preview, if that's what shows.
    pub(crate) fn shown_preview(&self) -> Option<Entity<Preview>> {
        let shows = self.previewing && matches!(self.content, Content::Text);
        self.preview.clone().filter(|_| shows)
    }

    // Both show the same part of the file.
    pub(crate) fn toggle_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(preview) = &self.preview else {
            return cx.propagate();
        };
        if self.previewing {
            self.show_source(cx);
        } else {
            let line = (-self.editor.read(cx).scroll_offset().y / ROW).max(0.) as usize;
            let preview = preview.clone();
            self.update_preview(cx);
            preview.update(cx, |preview, cx| preview.show_line(line, cx));
            self.previewing = true;
            if self.searching {
                self.close_search(window, cx);
            }
        }
        window.focus(&self.focus_handle(cx), cx);
        cx.notify();
    }

    fn show_source(&mut self, cx: &mut Context<Self>) {
        if let Some(preview) = &self.preview {
            let top = ROW * preview.read(cx).top_line() as f32;
            self.editor.update(cx, |editor, cx| {
                editor.set_scroll_offset(point(px(0.), -top), cx)
            });
        }
        self.previewing = false;
    }

    fn is_editable(&self, cx: &App) -> bool {
        self.editor.read(cx).is_editable()
    }

    fn find_and_replace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.searching && self.replacing {
            return window.focus(&self.replacement.focus_handle(cx), cx);
        }
        self.replacing = true;
        self.find(window, cx);
    }

    fn replace_match(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let replacement = self.replacement.read(cx).value().clone();
        self.editor.update(cx, |editor, cx| {
            editor.replace_current_search_match(&replacement, window, cx);
        });
        let matcher = &self.editor.read(cx).search_session().matcher;
        let next = matcher.matched_ranges();
        self.reveal = next.get(matcher.current_match_index()).cloned();
        cx.notify();
    }

    // The engine's own would go to the top of the file.
    pub(crate) fn replace_matches(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let replacement = self.replacement.read(cx).value().clone();
        let editor = self.editor.read(cx);
        let matches = editor.search_session().matcher.matched_ranges();
        if matches.is_empty() || !editor.is_editable() {
            return;
        }
        let mut text = editor.text().to_string();
        for range in matches.iter().rev() {
            text.replace_range(range.clone(), &replacement);
        }
        self.set_text(&text, window, cx);
        cx.notify();
    }

    fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.searching = false;
        self.replacing = false;
        self.editor.update(cx, |editor, cx| editor.close_search(cx));
        window.focus(&self.focus_handle(cx), cx);
        cx.notify();
    }

    fn on_search_event(
        &mut self,
        _: Entity<TextInput>,
        event: &TextInputEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            TextInputEvent::Changed => self.search_changed(cx),
            TextInputEvent::Submitted => self.go_to_match(true, cx),
            _ => {}
        }
    }

    fn search_changed(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value().clone();
        self.reveal = self.editor.update(cx, |editor, cx| {
            editor.set_search_query(query, true, cx);
            // It picks the first match from the top of the view but doesn't scroll to it.
            editor.previous_search_match(cx)?;
            editor.next_search_match(cx)
        });
        cx.notify();
    }

    fn go_to_match(&mut self, next: bool, cx: &mut Context<Self>) {
        if !self.searching {
            return;
        }
        self.reveal = self.editor.update(cx, |editor, cx| match next {
            true => editor.next_search_match(cx),
            false => editor.previous_search_match(cx),
        });
        cx.notify();
    }

    // The editor scrolls sideways only to rows it has laid out, so a match further away needs a
    // second look once its row is.
    fn reveal(&mut self, window: &mut Window) {
        let Some(range) = self.reveal.take() else {
            return;
        };
        let editor = self.editor.downgrade();
        window.on_next_frame(move |_, cx| {
            editor
                .update(cx, |editor, cx| {
                    let Some(found) = editor.range_to_bounds(&range) else {
                        return;
                    };
                    let gutter = editor.text_origin_offset().unwrap_or_default();
                    let view = editor.input_bounds();
                    let mut offset = editor.scroll_offset();
                    if found.left() < view.left() + gutter {
                        offset.x += view.left() + gutter - found.left() + MARGIN;
                    } else if found.right() > view.right() {
                        offset.x -= found.right() - view.right() + MARGIN;
                    } else {
                        return;
                    }
                    offset.x = offset.x.min(px(0.));
                    editor.set_scroll_offset(offset, cx);
                })
                .ok();
        });
    }

    // On this device's disk.
    pub(crate) fn local_path(&self, cx: &App) -> Option<PathBuf> {
        if !self.client.is_local() {
            return None;
        }
        let store = self.client.host_store();
        let folder = store.read(cx).folder(self.key.root)?.as_path().to_owned();
        Some(
            (self.key.path)
                .split('/')
                .fold(folder, |path, name| path.join(name)),
        )
    }

    pub(crate) fn selected_lines(&self, cx: &App) -> Option<LineRange> {
        if !matches!(self.content, Content::Text) {
            return None;
        }
        if let Some(preview) = self.shown_preview() {
            return preview.read(cx).selected_lines();
        }
        let editor = self.editor.read(cx);
        let selected = editor.selected_range();
        if selected.is_empty() {
            return None;
        }
        let start = editor.text().offset_to_point(selected.start).row;
        let end = editor.text().offset_to_point(selected.end);
        // Selected up to a line's start, it's not one of them.
        let end = match end.column {
            0 => end.row - 1,
            _ => end.row,
        };
        Some(LineRange {
            start: start as u32 + 1,
            end: end as u32 + 1,
        })
    }

    // The agent reads the file from the disk, so what's there has to be what's seen here.
    fn add_to_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.content, Content::Loading | Content::Failed(_)) {
            cx.emit(FileViewEvent::AddToChat(self.selected_lines(cx)));
            if self.unsaved {
                self.save(window, cx);
            }
        }
    }

    // The editor puts the caret where it's clicked, unless that's in the selection.
    fn menu(&mut self, window: &Window, cx: &mut Context<Self>) -> Menu {
        // The menu has the focus, and the selection would only show with the editor's.
        self.editor.update(cx, |editor, cx| {
            if !editor.has_selection_focus(window, cx) {
                editor.set_selection_focus(window.focused(cx), cx);
            }
        });
        let selected = self.editor.read(cx).selected_text().to_string();
        let label = match selected.is_empty() {
            true => "Add File to Chat",
            false => "Add to Chat",
        };
        let this = cx.entity().downgrade();
        let mut add = MenuItem::new(label)
            .icon(IconName::ChatRound)
            .on_click(move |window, cx| {
                this.update(cx, |this, cx| this.add_to_chat(window, cx))
                    .ok();
            });
        if let Some(keys) = keymap::keys_for(&AddToChat, cx) {
            add = add.keybinding(keys_text(&keys));
        }
        let editable = self.is_editable(cx);
        // The engine's own, as with the shortcut.
        let editing = |label: &'static str, keys: &str, action: &dyn Action| {
            let (editor, action) = (self.editor.clone(), action.boxed_clone());
            MenuItem::new(label)
                .keybinding(keys_text(keys))
                .on_click(move |window, cx| {
                    let focus = editor.focus_handle(cx);
                    window.focus(&focus, cx);
                    focus.dispatch_action(action.as_ref(), window, cx);
                })
        };
        Menu::new()
            .when(editable, |menu| {
                menu.item(editing("Cut", "secondary-x", &Cut).disabled(selected.is_empty()))
            })
            .item(
                MenuItem::new("Copy")
                    .keybinding(keys_text("secondary-c"))
                    .disabled(selected.is_empty())
                    .on_click({
                        let selected = selected.clone();
                        move |_, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(selected.clone()))
                        }
                    }),
            )
            .when(editable, |menu| {
                menu.item(editing("Paste", "secondary-v", &Paste))
            })
            .separator()
            .item(add)
    }

    fn header(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let mut tooltip = Tooltip::new("Find").side(Side::Bottom);
        if let Some(keys) = keymap::keys_for(&Find, cx) {
            tooltip = tooltip.keybinding(keys_text(&keys));
        }
        let local = match self.content {
            Content::Failed(_) => None,
            _ => self.local_path(cx),
        };
        div()
            .flex_none()
            .h(px(32.))
            .flex()
            .items_center()
            .gap(px(2.))
            .pl(px(12.))
            .pr(px(6.))
            .child(
                div().flex_1().min_w_0().pr(px(6.)).child(
                    Text::new(self.key.path.clone())
                        .size(TextSize::Small)
                        .color(Color::Muted)
                        .truncate(true),
                ),
            )
            .when(matches!(self.content, Content::Text), |el| {
                el.when(!self.is_editable(cx), |el| {
                    let text = Text::new("Read-only")
                        .size(TextSize::Small)
                        .color(Color::Muted);
                    el.child(div().flex_none().px(px(6.)).child(text))
                })
                .when(self.preview.is_some(), |el| {
                    el.child(self.preview_button(cx))
                })
                .child(
                    button("file-find", IconName::Search)
                        .with_tooltip(tooltip)
                        .on_click(cx.listener(|this, _, window, cx| match this.searching {
                            true => this.close_search(window, cx),
                            false => this.find(window, cx),
                        })),
                )
            })
            .when_some(local, |el, path| {
                el.child(
                    button("file-open-default", IconName::OpenNewTab)
                        .with_tooltip(Tooltip::new("Open in default app").side(Side::Bottom))
                        .on_click(move |_, _, cx| cx.open_with_system(&path)),
                )
            })
    }

    fn preview_button(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let mut tooltip = Tooltip::new(match self.previewing {
            true => "Show source",
            false => "Show preview",
        })
        .side(Side::Bottom);
        if let Some(keys) = keymap::keys_for(&TogglePreview, cx) {
            tooltip = tooltip.keybinding(keys_text(&keys));
        }
        button("file-preview", IconName::Eye)
            .selected(self.previewing)
            .with_tooltip(tooltip)
            .on_click(cx.listener(|this, _, window, cx| this.toggle_preview(window, cx)))
    }

    fn search_bar(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let editor = self.editor.read(cx);
        let matcher = &editor.search_session().matcher;
        let count = match self.search.read(cx).value().is_empty() {
            true => String::new(),
            false => matcher.label(),
        };
        let none = matcher.is_empty();
        let row = || {
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(2.))
                .pl(px(12.))
                .pr(px(6.))
                .pb(px(6.))
        };
        let editable = editor.is_editable();
        let mut replace = Tooltip::new("Replace").side(Side::Bottom);
        if let Some(keys) = keymap::keys_for(&Replace, cx) {
            replace = replace.keybinding(keys_text(&keys));
        }
        let find = row()
            .child(div().flex_1().min_w_0().child(self.search.clone()))
            .child(
                div()
                    .flex_none()
                    .px(px(6.))
                    .child(Text::new(count).size(TextSize::Small).color(Color::Muted)),
            )
            .child(
                button("file-find-previous", IconName::ArrowUp)
                    .disabled(none)
                    .on_click(cx.listener(|this, _, _, cx| this.go_to_match(false, cx))),
            )
            .child(
                button("file-find-next", IconName::ArrowDown)
                    .disabled(none)
                    .on_click(cx.listener(|this, _, _, cx| this.go_to_match(true, cx))),
            )
            .when(editable, |el| {
                el.child(
                    button("file-replace", IconName::Pen)
                        .selected(self.replacing)
                        .with_tooltip(replace)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.replacing = !this.replacing;
                            let input = match this.replacing {
                                true => &this.replacement,
                                false => &this.search,
                            };
                            window.focus(&input.focus_handle(cx), cx);
                            cx.notify();
                        })),
                )
            })
            .child(
                button("file-find-close", IconName::WindowClose)
                    .on_click(cx.listener(|this, _, window, cx| this.close_search(window, cx))),
            );
        let action = |id: &'static str, label: &'static str| {
            Button::new(id)
                .label(label)
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::XSmall)
                .disabled(none)
        };
        div()
            .flex_none()
            .child(find)
            .when(self.replacing && editable, |el| {
                el.child(
                    row()
                        .child(div().flex_1().min_w_0().child(self.replacement.clone()))
                        .child(action("file-replace-one", "Replace").on_click(
                            cx.listener(|this, _, window, cx| this.replace_match(window, cx)),
                        ))
                        .child(action("file-replace-all", "All").on_click(
                            cx.listener(|this, _, window, cx| this.replace_matches(window, cx)),
                        )),
                )
            })
    }

    fn editor_style(&self, cx: &App) -> InputEditorStyle {
        let theme = cx.theme();
        let colors = &theme.colors;
        InputEditorStyle {
            foreground: colors.text,
            muted_foreground: colors.muted,
            background: colors.bg,
            border: colors.border,
            selection: colors.info.opacity(0.3),
            caret: colors.text,
            diagnostics: DiagnosticColors {
                error: colors.danger,
                warning: colors.warning,
                info: colors.info,
                hint: colors.muted,
            },
            highlight_styles: Arc::new(ThemeStyles(theme.syntax.clone())),
            editor_active_line: Some(colors.hover.opacity(0.6)),
            ..InputEditorStyle::default()
        }
    }

    fn body(&self, cx: &mut Context<Self>) -> AnyElement {
        if let Some(preview) = self.shown_preview() {
            return preview.into_any_element();
        }
        let message = |text: SharedString| {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .p(px(24.))
                .text_center()
                .child(Text::new(text).size(TextSize::Small).color(Color::Muted))
                .into_any_element()
        };
        match &self.content {
            // Usually too short to say anything.
            Content::Loading => div().into_any_element(),
            Content::NotText(size) => message(not_text(*size)),
            Content::Failed(text) => message(text.clone()),
            Content::Image(image) => div()
                .size_full()
                .p(px(16.))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    img(image.image.clone())
                        .max_w(px(image.width as f32))
                        .max_h(px(image.height as f32))
                        .size_full()
                        .object_fit(ObjectFit::Contain),
                )
                .into_any_element(),
            Content::Text => {
                let style = self.editor_style(cx);
                self.editor
                    .update(cx, |editor, _| editor.set_editor_style(style));
                let this = cx.entity();
                let editor = div()
                    .size_full()
                    // The marks reach the editor's edge.
                    .pl(px(2.))
                    .font_family(MONOSPACE)
                    .text_size(TextSize::Small.px())
                    .line_height(ROW)
                    .text_color(cx.theme().colors.text)
                    .child(Editor::new(&self.editor));
                // Around the code's font, or the menu would have it too.
                let editor = ContextMenu::new("file-menu")
                    .menu(move |window, cx| this.update(cx, |this, cx| this.menu(window, cx)))
                    .size_full()
                    .child(editor);
                div()
                    .size_full()
                    .relative()
                    .child(editor)
                    .child(self.marks.clone())
                    .into_any_element()
            }
        }
    }
}

impl Focusable for FileView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match (&self.content, self.shown_preview()) {
            (_, Some(preview)) => preview.focus_handle(cx),
            (Content::Text, None) => self.editor.focus_handle(cx),
            _ => self.focus_handle.clone(),
        }
    }
}

impl Render for FileView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.reveal(window);
        let searching = self.searching && matches!(self.content, Content::Text);
        div()
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &AddToChat, window, cx| this.add_to_chat(window, cx)))
            .on_action(cx.listener(|this, _: &Save, window, cx| this.save(window, cx)))
            .on_action(
                cx.listener(|this, _: &Replace, window, cx| this.find_and_replace(window, cx)),
            )
            .on_action(cx.listener(|this, _: &Find, window, cx| this.find(window, cx)))
            .on_action(cx.listener(|this, _: &FindNext, _, cx| this.go_to_match(true, cx)))
            .on_action(cx.listener(|this, _: &FindPrevious, _, cx| this.go_to_match(false, cx)))
            .on_action(
                cx.listener(|this, _: &TogglePreview, window, cx| this.toggle_preview(window, cx)),
            )
            .size_full()
            .flex()
            .flex_col()
            .child(self.header(cx))
            .children(self.trouble_bar(cx))
            .when(searching, |el| {
                el.on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.close_search(window, cx);
                    }
                }))
                .child(self.search_bar(cx))
            })
            .child(div().flex_1().min_h_0().child(self.body(cx)))
    }
}

fn button(id: &'static str, icon: IconName) -> Button {
    Button::new(id)
        .icon(icon)
        .variant(ButtonVariant::Ghost)
        .size(ButtonSize::XSmall)
}

fn name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn extension(path: &str) -> Option<&str> {
    let (stem, extension) = name(path).rsplit_once('.')?;
    (!stem.is_empty()).then_some(extension)
}

// `Makefile` and `.bashrc` are known by their names.
pub(crate) fn language(path: &str) -> &str {
    extension(path).unwrap_or(name(path))
}

fn is_image(path: &str) -> bool {
    const IMAGES: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "bmp", "tif", "tiff"];
    extension(path).is_some_and(|got| IMAGES.iter().any(|image| got.eq_ignore_ascii_case(image)))
}

fn is_markdown(path: &str) -> bool {
    const MARKDOWN: &[&str] = &["md", "markdown", "mdown", "mkd"];
    extension(path).is_some_and(|got| MARKDOWN.iter().any(|md| got.eq_ignore_ascii_case(md)))
}

// Whether `changed` is the file or a folder it's in.
pub(crate) fn holds(changed: &str, path: &str) -> bool {
    (path.strip_prefix(changed))
        .is_some_and(|rest| changed.is_empty() || rest.is_empty() || rest.starts_with('/'))
}

pub(crate) fn not_text(size: u64) -> SharedString {
    if size > MAX_FILE_TEXT {
        let mb = size as f64 / (1024. * 1024.);
        format!("Too large to show ({mb:.1} MB)").into()
    } else {
        "Not a text file".into()
    }
}

fn failure(error: ClientError) -> SharedString {
    match error {
        ClientError::Command(error) => match error.code {
            ErrorCode::Unsupported => "Update Kune on this device to open files".into(),
            ErrorCode::NotFound => "This file doesn't exist".into(),
            _ => error.message.into(),
        },
        ClientError::Disconnected => "Not connected to this device".into(),
        error => error.to_string().into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages_come_from_extensions_or_names() {
        assert_eq!(language("src/lib.rs"), "rs");
        assert_eq!(language("a.b/Makefile"), "Makefile");
        assert_eq!(language(".gitignore"), ".gitignore");
        assert_eq!(language("a.test.ts"), "ts");
    }

    #[test]
    fn changes_to_its_folders_count() {
        for changed in ["", "src", "src/a", "src/a/b.rs"] {
            assert!(holds(changed, "src/a/b.rs"), "{changed}");
        }
        for changed in ["sr", "src/a/b", "src/a/b.rs/c", "b.rs"] {
            assert!(!holds(changed, "src/a/b.rs"), "{changed}");
        }
    }
}
