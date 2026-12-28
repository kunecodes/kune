use std::{path::PathBuf, rc::Rc};

use client::{Client, ClientError, Folders};
use gpui::{
    App, AppContext, Context, DismissEvent, ElementId, Entity, EventEmitter, ExternalPaths,
    InteractiveElement, IntoElement, ParentElement, PathPromptOptions, Render, ScrollHandle,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Task, Window, div,
    prelude::FluentBuilder, px,
};
use protocol::HostPath;
use theme::ActiveTheme;
use ui::{
    Button, ButtonVariant, Color, Icon, IconName, IconSize, InputSize, Modal, ModalWidth,
    Scrollbar, Spinner, Text, TextInput, TextInputEvent, TextSize, Tooltip, TooltipExt,
};

const LIST_HEIGHT: gpui::Pixels = px(280.);
const DROP_GROUP: &str = "folder-browser-drop";

const SYSTEM_PICKER: &str = if cfg!(target_os = "macos") {
    "Finder"
} else if cfg!(windows) {
    "Explorer"
} else {
    "Files"
};

type OnChosen = Rc<dyn Fn(HostPath, &mut App)>;

enum Purpose {
    AddProject,
    Choose {
        // Only the system's picker and a drop can choose several at once.
        several: bool,
        on_chosen: OnChosen,
    },
}

// Picks a folder on a host, through `BrowseFolders`. On this device the system's picker is a
// button away; it can't see the others.
pub struct FolderBrowser {
    client: Client,
    purpose: Purpose,
    folders: Option<Folders>,
    // Up from a drive on Windows: its drives, picked here like folders.
    at_drives: bool,
    loading: bool,
    adding: bool,
    // The system's picker is open.
    picking: bool,
    error: Option<SharedString>,
    path: Entity<TextInput>,
    scroll: ScrollHandle,
    _request: Option<Task<()>>,
    _path_submitted: Subscription,
}

impl EventEmitter<DismissEvent> for FolderBrowser {}

pub fn folder_browser_modal(
    id: impl Into<ElementId>,
    browser: Entity<FolderBrowser>,
    on_dismiss: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> Modal {
    let FolderBrowser {
        client, purpose, ..
    } = browser.read(cx);
    let title = match purpose {
        Purpose::AddProject if client.is_local() => "Add a project".to_owned(),
        Purpose::AddProject => format!("Add a project on {}", client.host().name),
        Purpose::Choose { .. } => "Choose a folder".to_owned(),
    };
    Modal::new(id)
        .width(ModalWidth::Medium)
        .title(title)
        .content(browser)
        .on_dismiss(on_dismiss)
}

// The browser a row without a view of its own has open, in its keyed state.
pub(crate) type OpenBrowser = Option<(Entity<FolderBrowser>, Subscription)>;

pub(crate) fn open_browser(
    slot: &Entity<OpenBrowser>,
    browser: Entity<FolderBrowser>,
    cx: &mut App,
) {
    slot.update(cx, |slot, cx| {
        let closed = cx.subscribe(&browser, |slot, _, _: &DismissEvent, cx| {
            *slot = None;
            cx.notify();
        });
        *slot = Some((browser, closed));
        cx.notify();
    });
}

pub(crate) fn open_browser_modal(
    id: impl Into<ElementId>,
    slot: &Entity<OpenBrowser>,
    cx: &App,
) -> Option<Modal> {
    let (browser, _) = slot.read(cx).as_ref()?;
    let slot = slot.clone();
    Some(folder_browser_modal(
        id,
        browser.clone(),
        move |_, cx| {
            slot.update(cx, |slot, cx| {
                *slot = None;
                cx.notify();
            })
        },
        cx,
    ))
}

impl FolderBrowser {
    // Adds the folder as a project on the client's host.
    pub fn new(client: Client, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::build(client, Purpose::AddProject, window, cx)
    }

    // Only hands over the folder, one on this device. With `several`, `on_chosen` runs for each.
    pub fn choose(
        several: bool,
        on_chosen: impl Fn(HostPath, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let purpose = Purpose::Choose {
            several,
            on_chosen: Rc::new(on_chosen),
        };
        Self::build(Client::local(cx), purpose, window, cx)
    }

    fn build(
        client: Client,
        purpose: Purpose,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let path = cx.new(|cx| {
            TextInput::new(window, cx)
                .placeholder("Folder on the host")
                .size(InputSize::Medium)
        });
        let _path_submitted = cx.subscribe(&path, |this, input, event: &TextInputEvent, cx| {
            if matches!(event, TextInputEvent::Submitted) {
                let path = input.read(cx).value().trim().to_owned();
                if !path.is_empty() {
                    this.open(Some(HostPath::from(path)), cx);
                }
            }
        });
        let mut this = Self {
            client,
            purpose,
            folders: None,
            at_drives: false,
            loading: false,
            adding: false,
            picking: false,
            error: None,
            path,
            scroll: ScrollHandle::new(),
            _request: None,
            _path_submitted,
        };
        this.open(None, cx);
        this
    }

    fn open(&mut self, path: Option<HostPath>, cx: &mut Context<Self>) {
        self.loading = true;
        self.error = None;
        let request = self.client.browse_folders(path, cx);
        self._request = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(folders) => {
                        let shown = folders.path.to_string();
                        this.path.update(cx, |input, cx| input.set_text(shown, cx));
                        this.folders = Some(folders);
                        this.at_drives = false;
                        this.scroll.set_offset(Default::default());
                    }
                    Err(error) => this.error = Some(message(error)),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn show_drives(&mut self, cx: &mut Context<Self>) {
        self.at_drives = true;
        self.error = None;
        self.path.update(cx, |input, cx| input.set_text("", cx));
        self.scroll.set_offset(Default::default());
        cx.notify();
    }

    fn up(&self) -> Option<Up> {
        let folders = self.folders.as_ref().filter(|_| !self.at_drives)?;
        match &folders.parent {
            Some(parent) => Some(Up::Folder(parent.clone())),
            None if folders.roots.len() > 1 => Some(Up::Drives),
            None => None,
        }
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        if let Some(folders) = self.folders.as_ref().filter(|_| !self.at_drives) {
            self.finish(vec![folders.path.clone()], cx);
        }
    }

    fn pick_with_system(&mut self, cx: &mut Context<Self>) {
        let (several, prompt) = match &self.purpose {
            Purpose::AddProject => (false, "Add project"),
            Purpose::Choose { several, .. } => (*several, "Choose"),
        };
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: several,
            prompt: Some(prompt.into()),
        });
        self.picking = true;
        self.error = None;
        cx.spawn(async move |this, cx| {
            let paths = paths.await;
            this.update(cx, |this, cx| {
                this.picking = false;
                match paths {
                    Ok(Ok(Some(paths))) => {
                        let paths = paths.iter().map(|path| HostPath::from(path.as_path()));
                        this.finish(paths.collect(), cx);
                    }
                    Ok(Err(error)) => {
                        tracing::error!("folder picker failed: {error:#}");
                        this.error = Some(format!("Couldn't open {SYSTEM_PICKER}").into());
                    }
                    _ => {}
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn drop_folders(&mut self, paths: &ExternalPaths, cx: &mut Context<Self>) {
        if self.adding || self.picking {
            return;
        }
        let several = match &self.purpose {
            Purpose::AddProject => true,
            Purpose::Choose { several, .. } => *several,
        };
        let paths = paths.paths().to_vec();
        let folders = cx.background_spawn(async move {
            let folders = paths.into_iter().filter(|path| path.is_dir());
            folders
                .take(if several { usize::MAX } else { 1 })
                .collect::<Vec<PathBuf>>()
        });
        cx.spawn(async move |this, cx| {
            let folders = folders.await;
            this.update(cx, |this, cx| {
                if this.adding || this.picking {
                    return;
                }
                if folders.is_empty() {
                    this.error = Some("Only folders can be dropped here".into());
                    cx.notify();
                    return;
                }
                let folders = folders.iter().map(|path| HostPath::from(path.as_path()));
                this.finish(folders.collect(), cx);
            })
            .ok();
        })
        .detach();
    }

    fn finish(&mut self, paths: Vec<HostPath>, cx: &mut Context<Self>) {
        if let Purpose::Choose { on_chosen, .. } = &self.purpose {
            let on_chosen = on_chosen.clone();
            for path in paths {
                on_chosen(path, cx);
            }
            cx.emit(DismissEvent);
            return;
        }
        if paths.is_empty() {
            return;
        }
        self.loading = false;
        self.adding = true;
        self.error = None;
        let client = self.client.clone();
        self._request = Some(cx.spawn(async move |this, cx| {
            let mut failed = None;
            // One by one, so they're listed in the order they came.
            for path in paths {
                let created = cx.update(|cx| client.create_project(path, None, cx));
                if let Err(error) = created.await {
                    failed.get_or_insert(message(error));
                }
            }
            this.update(cx, |this, cx| {
                this.adding = false;
                match failed {
                    None => cx.emit(DismissEvent),
                    Some(error) => this.error = Some(error),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn verb(&self) -> &'static str {
        match self.purpose {
            Purpose::AddProject => "Add",
            Purpose::Choose { .. } => "Choose",
        }
    }

    // Over the list while something is dragged over the browser.
    fn drop_hint(&self, cx: &App) -> impl IntoElement {
        let colors = &cx.theme().colors;
        div()
            .absolute()
            .top(px(-1.))
            .left(px(-1.))
            .right(px(-1.))
            .bottom(px(-1.))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .rounded(px(8.))
            .border_1()
            .border_color(colors.accent.opacity(0.6))
            .bg(colors.surface)
            .opacity(0.)
            // GPUI only looks at `group_drag_over` on what has a hitbox, which this alone doesn't
            // give.
            .group("folder-browser-drop-hint")
            .group_drag_over::<ExternalPaths>(DROP_GROUP, |style| style.opacity(1.))
            .child(
                Icon::new(IconName::AddFolder)
                    .icon_size(IconSize::Small)
                    .color(Color::Muted),
            )
            .child(Text::new(format!("Drop to {}", self.verb().to_lowercase())))
    }

    fn list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors.clone();
        let body = match &self.folders {
            _ if self.loading => centered(Spinner::new().size(IconSize::Small).color(Color::Muted))
                .into_any_element(),
            Some(folders) if entries(folders, self.at_drives).is_empty() => centered(
                Text::new("No folders here")
                    .size(TextSize::Small)
                    .color(Color::Muted),
            )
            .into_any_element(),
            Some(folders) => {
                div()
                    .id("folder-browser-list")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .p(px(4.))
                    .flex()
                    .flex_col()
                    .children(
                        entries(folders, self.at_drives)
                            .into_iter()
                            .enumerate()
                            .map(|(ix, (name, path))| {
                                let hover = colors.hover;
                                div()
                                    .id(ElementId::NamedInteger(
                                        "folder-browser-row".into(),
                                        ix as u64,
                                    ))
                                    .h(px(28.))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .px(px(8.))
                                    .rounded(px(6.))
                                    .cursor_pointer()
                                    .hover(move |style| style.bg(hover))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open(Some(path.clone()), cx)
                                    }))
                                    .child(
                                        Icon::new(IconName::Folder)
                                            .icon_size(IconSize::Small)
                                            .color(Color::Muted),
                                    )
                                    .child(div().flex_1().min_w_0().child(
                                        Text::new(name).size(TextSize::Small).truncate(true),
                                    ))
                            }),
                    )
                    .into_any_element()
            }
            None => div().into_any_element(),
        };
        div()
            .relative()
            .h(LIST_HEIGHT)
            .rounded(px(8.))
            .border_1()
            .border_color(colors.border)
            .bg(colors.surface)
            .child(body)
            .child(Scrollbar::vertical(&self.scroll))
            .child(self.drop_hint(cx))
    }
}

impl Render for FolderBrowser {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let up = self.up();
        let can_confirm =
            self.folders.is_some() && !self.at_drives && !self.loading && !self.picking;
        let verb = self.verb();
        let name = self
            .folders
            .as_ref()
            .filter(|_| !self.at_drives)
            .and_then(|folders| last_segment(&folders.path))
            .map(|name| format!("{verb} “{name}”"))
            .unwrap_or_else(|| verb.to_owned());
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            // Dropped folders are this device's, which another host can't see.
            .when(self.client.is_local(), |this| {
                this.group(DROP_GROUP).on_drop(
                    cx.listener(|this, paths: &ExternalPaths, _, cx| this.drop_folders(paths, cx)),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        Button::new("folder-browser-up")
                            .icon(IconName::ArrowUp)
                            .variant(ButtonVariant::Ghost)
                            .disabled(up.is_none() || self.loading)
                            .with_tooltip(Tooltip::new("Up a folder"))
                            .on_click(cx.listener(move |this, _, _, cx| match up.clone() {
                                Some(Up::Folder(parent)) => this.open(Some(parent), cx),
                                Some(Up::Drives) => this.show_drives(cx),
                                None => {}
                            })),
                    )
                    .child(div().flex_1().min_w_0().child(self.path.clone()))
                    .when(self.client.is_local(), |this| {
                        this.child(
                            Button::new("folder-browser-system")
                                .label(SYSTEM_PICKER)
                                .variant(ButtonVariant::Outline)
                                .disabled(self.picking || self.adding)
                                .on_click(cx.listener(|this, _, _, cx| this.pick_with_system(cx))),
                        )
                    }),
            )
            .child(self.list(cx))
            .when_some(self.error.clone(), |this, error| {
                this.child(Text::new(error).size(TextSize::Small).color(Color::Danger))
            })
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        Button::new("folder-browser-cancel")
                            .label("Cancel")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(DismissEvent))),
                    )
                    .child(
                        Button::new("folder-browser-confirm")
                            .label(name)
                            .variant(ButtonVariant::Accent)
                            .loading(self.adding)
                            .disabled(!can_confirm)
                            .on_click(cx.listener(|this, _, _, cx| this.confirm(cx))),
                    ),
            )
    }
}

#[derive(Clone)]
enum Up {
    Folder(HostPath),
    Drives,
}

// What the list shows: the folder's folders, or the drives (`C:` for `C:\`).
fn entries(folders: &Folders, at_drives: bool) -> Vec<(SharedString, HostPath)> {
    match at_drives {
        true => folders
            .roots
            .iter()
            .map(|root| {
                (
                    root.as_str().trim_end_matches('\\').to_owned().into(),
                    root.clone(),
                )
            })
            .collect(),
        false => folders
            .folders
            .iter()
            .map(|name| (name.clone().into(), child(&folders.path, name)))
            .collect(),
    }
}

fn centered(child: impl IntoElement) -> gpui::Div {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .child(child)
}

fn message(error: ClientError) -> SharedString {
    match error {
        ClientError::Command(error) => error.message.into(),
        error => error.to_string().into(),
    }
}

// The host's paths are in its own style: a backslash in one means Windows.
fn child(path: &HostPath, name: &str) -> HostPath {
    let path = path.as_str();
    let separator = if path.contains('\\') { '\\' } else { '/' };
    match path.ends_with(['/', '\\']) {
        true => HostPath::from(format!("{path}{name}")),
        false => HostPath::from(format!("{path}{separator}{name}")),
    }
}

pub(crate) fn last_segment(path: &HostPath) -> Option<&str> {
    path.as_str()
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .filter(|name| !name.is_empty() && !name.ends_with(':'))
}
