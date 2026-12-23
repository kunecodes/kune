mod panel;

use client::Client;
use file_view::{FileView, FileViewEvent};
use gpui::{
    AnyElement, App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement, IntoElement, MouseButton, ParentElement, Render, ScrollHandle,
    SharedString, StatefulInteractiveElement, Styled, WeakEntity, Window, div, img,
    prelude::FluentBuilder, px,
};
use settings::Settings;
use terminal::{TerminalView, TerminalViewEvent};
use theme::{ActiveTheme, ThemeColors};
use ui::{
    Button, ButtonSize, ButtonVariant, Color, ContextMenu, DropdownMenu, Icon, IconName, IconSize,
    Menu, MenuItem, SansFont, Side, Text, TextSize, Tooltip, TooltipExt, keys_text,
};
use workspace::{Mention, OpenFile, Workspace};

pub use panel::PanelKind;

use crate::CloseTab;

const CONTEXT: &str = "RightSidebar";
const DEFAULT_TABS: &[PanelKind] = &[PanelKind::Terminal];
const TAB_STRIP_HEIGHT: gpui::Pixels = px(40.);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PanelTabId(u64);

pub struct PanelTab {
    id: PanelTabId,
    kind: PanelKind,
    number: usize,
    // From when the tab is first shown, so shells only start once they're wanted.
    terminal: Option<Entity<TerminalView>>,
    file: Option<Entity<FileView>>,
}

impl PanelTab {
    pub fn id(&self) -> PanelTabId {
        self.id
    }

    pub fn kind(&self) -> PanelKind {
        self.kind
    }

    pub fn title(&self, cx: &App) -> SharedString {
        let terminal = self.terminal.as_ref();
        if let Some(title) = terminal.and_then(|terminal| terminal.read(cx).title()) {
            return title.clone();
        }
        if let Some(file) = &self.file {
            return file.read(cx).name().to_owned().into();
        }
        match self.number {
            1 => self.kind.label().into(),
            n => format!("{} {n}", self.kind.label()).into(),
        }
    }
}

pub struct RightSidebar {
    tabs: Vec<PanelTab>,
    active: Option<usize>,
    next_id: u64,
    strip_scroll: ScrollHandle,
    focus_handle: FocusHandle,
}

// From one of its files, for the chat.
impl EventEmitter<Mention> for RightSidebar {}

impl Focusable for RightSidebar {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl RightSidebar {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let saved = &cx.device_settings().workbench;
        let saved_active = saved.right_active_tab;
        let kinds: Vec<(Option<usize>, PanelKind)> = match &saved.right_tabs {
            Some(ids) => ids
                .iter()
                .enumerate()
                .filter_map(|(ix, id)| Some((Some(ix), PanelKind::from_id(id)?)))
                .collect(),
            None => DEFAULT_TABS.iter().map(|kind| (None, *kind)).collect(),
        };

        let mut this = Self {
            tabs: Vec::new(),
            active: None,
            next_id: 0,
            strip_scroll: ScrollHandle::new(),
            focus_handle: cx.focus_handle(),
        };
        for (saved_ix, kind) in kinds {
            if saved_ix.is_some() && saved_ix == saved_active {
                this.active = Some(this.tabs.len());
            }
            this.push(kind);
        }
        if this.active.is_none() && !this.tabs.is_empty() {
            this.active = Some(0);
        }
        // The active tab's folder is where a shell starts.
        cx.observe(&Workspace::global(cx), |this, workspace, cx| {
            let waiting = (this.active_tab())
                .is_some_and(|tab| tab.kind == PanelKind::Terminal && tab.terminal.is_none());
            if waiting && workspace.read(cx).is_restored() {
                cx.notify();
            }
        })
        .detach();
        this
    }

    pub fn tabs(&self) -> &[PanelTab] {
        &self.tabs
    }

    pub fn active_index(&self) -> Option<usize> {
        self.active
    }

    pub fn active_tab(&self) -> Option<&PanelTab> {
        self.tabs.get(self.active?)
    }

    pub fn open(&mut self, kind: PanelKind, window: &mut Window, cx: &mut Context<Self>) {
        self.push(kind);
        self.active = Some(self.tabs.len() - 1);
        self.save(cx);
        self.focus_active(window, cx);
    }

    // Goes to the file's tab if it has one.
    pub fn open_file(&mut self, file: OpenFile, window: &mut Window, cx: &mut Context<Self>) {
        let OpenFile {
            client,
            root,
            path,
            line,
        } = file;
        let open = self.tabs.iter().find_map(|tab| {
            let view = tab.file.as_ref()?;
            (view.read(cx).shows(&client, root, &path)).then(|| (tab.id, view.clone()))
        });
        if let Some((id, view)) = open {
            if let Some(line) = line {
                view.update(cx, |view, cx| view.go_to_line(line, cx));
            }
            return self.activate(id, window, cx);
        }
        let mention = Mention {
            client: client.clone(),
            root,
            path: path.clone(),
            directory: false,
            lines: None,
        };
        let view = cx.new(|cx| FileView::new(client, root, path, line, window, cx));
        cx.subscribe(&view, move |_, _, event, cx| match event {
            FileViewEvent::AddToChat(lines) => cx.emit(Mention {
                lines: *lines,
                ..mention.clone()
            }),
        })
        .detach();
        self.push(PanelKind::File);
        let ix = self.tabs.len() - 1;
        self.tabs[ix].file = Some(view);
        self.active = Some(ix);
        self.save(cx);
        self.focus_active(window, cx);
    }

    pub fn activate(&mut self, id: PanelTabId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.index_of(id)
            && self.active != Some(ix)
        {
            self.active = Some(ix);
            self.save(cx);
        }
        self.focus_active(window, cx);
    }

    pub(crate) fn terminal_focused(&self, window: &Window, cx: &App) -> bool {
        let terminal = self.active_tab().and_then(|tab| tab.terminal.as_ref());
        terminal.is_some_and(|terminal| terminal.focus_handle(cx).is_focused(window))
    }

    // Goes to a terminal, a new one if there's none.
    pub(crate) fn show_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let is_terminal = |tab: &&PanelTab| tab.kind == PanelKind::Terminal;
        let active = self.active_tab().filter(is_terminal);
        match active.or_else(|| self.tabs.iter().find(is_terminal)) {
            Some(tab) => self.activate(tab.id, window, cx),
            None => self.open(PanelKind::Terminal, window, cx),
        }
    }

    fn focus_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.active {
            // There's a line between any two.
            self.strip_scroll.scroll_to_item(ix * 2);
        }
        let file = self.active_tab().and_then(|tab| tab.file.clone());
        let focus = match (file, self.active_terminal(window, cx)) {
            (Some(file), _) => file.focus_handle(cx),
            (_, Some(terminal)) => terminal.focus_handle(cx),
            _ => self.focus_handle.clone(),
        };
        window.focus(&focus, cx);
    }

    // The active tab's terminal, started in the folder of the workspace's active tab. `None`
    // while that's still being restored.
    fn active_terminal(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<TerminalView>> {
        let tab = self.tabs.get(self.active?)?;
        if tab.kind != PanelKind::Terminal || tab.terminal.is_some() {
            return tab.terminal.clone();
        }
        let id = tab.id;
        let workspace = Workspace::global(cx).read(cx);
        let (client, root) = match workspace.active_files(cx) {
            Some((client, root, _)) => (client, Some(root)),
            None if workspace.is_restored() => (Client::local(cx), None),
            None => return None,
        };
        let terminal = cx.new(|cx| TerminalView::new(client, root, window, cx));
        cx.subscribe_in(
            &terminal,
            window,
            move |this, _, event, window, cx| match event {
                TerminalViewEvent::TitleChanged => cx.notify(),
                TerminalViewEvent::Exited | TerminalViewEvent::CloseRequested => {
                    this.close(id, window, cx)
                }
            },
        )
        .detach();
        self.tabs[self.active?].terminal = Some(terminal.clone());
        Some(terminal)
    }

    // Runs a change to the tabs, and moves focus along if it was in one of them.
    fn change_tabs(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Self),
    ) {
        let focused = self.focus_handle.contains_focused(window, cx);
        change(self);
        self.save(cx);
        if focused {
            self.focus_active(window, cx);
        }
    }

    pub fn close(&mut self, id: PanelTabId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.index_of(id) else {
            return;
        };
        self.change_tabs(window, cx, |this| this.remove(ix));
    }

    fn remove(&mut self, ix: usize) {
        self.tabs.remove(ix);
        self.active = match self.active {
            _ if self.tabs.is_empty() => None,
            Some(active) if active > ix => Some(active - 1),
            Some(active) if active == ix => Some(ix.min(self.tabs.len() - 1)),
            active => active,
        };
    }

    pub fn close_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.active_tab().map(|tab| tab.id) {
            self.close(id, window, cx);
        }
    }

    pub fn close_others(&mut self, id: PanelTabId, window: &mut Window, cx: &mut Context<Self>) {
        self.change_tabs(window, cx, |this| {
            this.tabs.retain(|tab| tab.id == id);
            this.active = (!this.tabs.is_empty()).then_some(0);
        });
    }

    pub fn close_to_right(&mut self, id: PanelTabId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.index_of(id) else {
            return;
        };
        self.change_tabs(window, cx, |this| {
            this.tabs.truncate(ix + 1);
            if this.active.is_some_and(|active| active > ix) {
                this.active = Some(ix);
            }
        });
    }

    pub fn move_tab(&mut self, id: PanelTabId, to: usize, cx: &mut Context<Self>) {
        let Some(from) = self.index_of(id) else {
            return;
        };
        let to = to.min(self.tabs.len() - 1);
        if from == to {
            return;
        }
        let active_id = self.active_tab().map(|tab| tab.id);
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active = active_id.and_then(|id| self.index_of(id));
        self.save(cx);
    }

    fn index_of(&self, id: PanelTabId) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.id == id)
    }

    fn push(&mut self, kind: PanelKind) {
        let number = (1..)
            .find(|n| {
                !self
                    .tabs
                    .iter()
                    .any(|tab| tab.kind == kind && tab.number == *n)
            })
            .unwrap_or(1);
        self.tabs.push(PanelTab {
            id: PanelTabId(self.next_id),
            kind,
            number,
            terminal: None,
            file: None,
        });
        self.next_id += 1;
    }

    fn save(&self, cx: &mut Context<Self>) {
        let saved = |tab: &&PanelTab| PanelKind::ALL.contains(&tab.kind);
        let ids = (self.tabs.iter().filter(saved))
            .map(|tab| tab.kind.id().to_owned())
            .collect();
        let active = (self.active).filter(|ix| saved(&&self.tabs[*ix]));
        let active = active.map(|ix| self.tabs[..ix].iter().filter(saved).count());
        cx.update_device_settings(|settings| {
            settings.workbench.right_tabs = Some(ids);
            settings.workbench.right_active_tab = active;
        });
        cx.notify();
    }
}

impl Render for RightSidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let terminal = self.active_terminal(window, cx);
        let colors = cx.theme().colors.clone();
        let this = cx.entity().downgrade();
        let content = match self.active_tab() {
            Some(tab) => match tab.kind {
                PanelKind::Terminal => (div().size_full().children(terminal)).into_any_element(),
                PanelKind::File => {
                    (div().size_full().children(tab.file.clone())).into_any_element()
                }
            },
            None => empty_state(&this).into_any_element(),
        };

        div()
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| this.close_active(window, cx)))
            // A terminal that took focus on this click keeps it.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    if !this.focus_handle.contains_focused(window, cx) {
                        this.focus_active(window, cx);
                    }
                }),
            )
            .size_full()
            .flex()
            .flex_col()
            .child(self.tab_strip(&this, &colors, cx))
            .child(div().flex_1().min_h_0().child(content))
    }
}

impl RightSidebar {
    fn tab_strip(
        &self,
        this: &WeakEntity<Self>,
        colors: &ThemeColors,
        cx: &App,
    ) -> impl IntoElement + use<> {
        let len = self.tabs.len();
        let mut tabs: Vec<AnyElement> = Vec::with_capacity(len * 2);
        for (ix, tab) in self.tabs.iter().enumerate() {
            if ix > 0 {
                let hidden = self.active == Some(ix) || self.active == Some(ix - 1);
                tabs.push(
                    div()
                        .flex_none()
                        .w(px(1.))
                        .h(px(14.))
                        .when(!hidden, |el| el.bg(colors.border))
                        .into_any_element(),
                );
            }
            tabs.push(tab_element(
                TabInfo {
                    id: tab.id,
                    ix,
                    kind: tab.kind,
                    title: tab.title(cx),
                    active: self.active == Some(ix),
                    has_right: ix + 1 < len,
                    single: len == 1,
                    close_keys: match tab.kind {
                        PanelKind::Terminal => keymap::keys_for(&terminal::Close, cx),
                        PanelKind::File => keymap::keys_for(&CloseTab, cx),
                    },
                },
                this,
                colors,
            ));
        }

        div()
            .flex_none()
            .h(TAB_STRIP_HEIGHT)
            .flex()
            .items_center()
            .gap(px(2.))
            .px(px(6.))
            .border_b_1()
            .border_color(colors.border)
            .child(
                div()
                    .id("right-sidebar-tabs")
                    .min_w_0()
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .overflow_x_scroll()
                    .track_scroll(&self.strip_scroll)
                    .children(tabs),
            )
            .child(new_tab_menu(this))
    }
}

fn new_tab_menu(this: &WeakEntity<RightSidebar>) -> impl IntoElement {
    let this = this.clone();
    DropdownMenu::new("right-sidebar-new-tab")
        .trigger(
            Button::new("right-sidebar-new-tab-trigger")
                .icon(IconName::Plus)
                .variant(ButtonVariant::Ghost)
                .with_tooltip(Tooltip::new("New tab").side(Side::Bottom)),
        )
        .menu(move |_, _| {
            PanelKind::ALL.iter().fold(Menu::new(), |menu, kind| {
                let this = this.clone();
                let kind = *kind;
                menu.item(MenuItem::new(kind.label()).icon(kind.icon()).on_click(
                    move |window, cx| {
                        this.update(cx, |this, cx| this.open(kind, window, cx)).ok();
                    },
                ))
            })
        })
}

fn empty_state(this: &WeakEntity<RightSidebar>) -> impl IntoElement {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(12.))
        .child(
            Text::new("No open tabs")
                .size(TextSize::Small)
                .color(Color::Muted),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .justify_center()
                .gap(px(4.))
                .children(PanelKind::ALL.iter().map(|kind| {
                    let this = this.clone();
                    let kind = *kind;
                    Button::new(SharedString::from(format!(
                        "right-sidebar-open-{}",
                        kind.id()
                    )))
                    .icon(kind.icon())
                    .label(kind.label())
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Small)
                    .on_click(move |_, window, cx| {
                        this.update(cx, |this, cx| this.open(kind, window, cx)).ok();
                    })
                })),
        )
}

struct TabInfo {
    id: PanelTabId,
    ix: usize,
    kind: PanelKind,
    title: SharedString,
    active: bool,
    has_right: bool,
    single: bool,
    close_keys: Option<SharedString>,
}

#[derive(Clone)]
struct DraggedPanelTab {
    id: PanelTabId,
    ix: usize,
    kind: PanelKind,
    title: SharedString,
}

impl Render for DraggedPanelTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = &cx.theme().colors;
        div()
            .sans()
            .h(px(28.))
            .max_w(px(200.))
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(8.))
            .rounded(px(6.))
            .bg(colors.hover)
            .shadow_md()
            .opacity(0.9)
            .child(tab_icon(self.kind, &self.title, Color::Muted))
            .child(
                Text::new(self.title.clone())
                    .size(TextSize::Small)
                    .truncate(true),
            )
    }
}

fn tab_icon(kind: PanelKind, title: &str, color: Color) -> AnyElement {
    match kind {
        PanelKind::File => (img(assets::file_icon(title, false)).size(px(16.)))
            .flex_none()
            .into_any_element(),
        _ => Icon::new(kind.icon())
            .icon_size(IconSize::Small)
            .color(color)
            .into_any_element(),
    }
}

fn drop_zone(
    id: PanelTabId,
    ix: usize,
    after: bool,
    this: &WeakEntity<RightSidebar>,
    colors: &ThemeColors,
) -> impl IntoElement {
    let accent = colors.accent;
    let target = move |dragged: &DraggedPanelTab| {
        let to = if after { ix + 1 } else { ix };
        let to = if dragged.ix < to { to - 1 } else { to };
        (dragged.id != id && to != dragged.ix).then_some(to)
    };
    let this = this.clone();
    div()
        .id(("right-tab-drop", id.0 * 2 + after as u64))
        .absolute()
        .top_0()
        .bottom_0()
        .w_1_2()
        .map(|el| if after { el.right_0() } else { el.left_0() })
        .drag_over::<DraggedPanelTab>(move |style, dragged, _, _| {
            if target(dragged).is_none() {
                style
            } else if after {
                style.border_r_2().border_color(accent)
            } else {
                style.border_l_2().border_color(accent)
            }
        })
        .on_drop(move |dragged: &DraggedPanelTab, _, cx| {
            if let Some(to) = target(dragged) {
                this.update(cx, |this, cx| this.move_tab(dragged.id, to, cx))
                    .ok();
            }
        })
}

fn tab_element(info: TabInfo, this: &WeakEntity<RightSidebar>, colors: &ThemeColors) -> AnyElement {
    let TabInfo {
        id,
        ix,
        kind,
        title,
        active,
        has_right,
        single,
        close_keys,
    } = info;
    let key = id.0;
    let group = SharedString::from(format!("right-tab-{key}"));
    let dragged = DraggedPanelTab {
        id,
        ix,
        kind,
        title: title.clone(),
    };
    let hover = colors.hover;
    let close_hover = colors.border;

    let tab = div()
        .id(("right-tab", key))
        .group(group.clone())
        .relative()
        .h_full()
        .flex()
        .items_center()
        .gap(px(6.))
        .pl(px(8.))
        .pr(px(4.))
        .rounded(px(6.))
        .cursor_pointer()
        .map(|el| {
            if active {
                el.bg(hover)
            } else {
                el.hover(move |style| style.bg(hover.opacity(0.6)))
            }
        })
        .on_click({
            let this = this.clone();
            move |_, window, cx| {
                this.update(cx, |this, cx| this.activate(id, window, cx))
                    .ok();
            }
        })
        .on_aux_click({
            let this = this.clone();
            move |event, window, cx| {
                if event.is_middle_click() {
                    this.update(cx, |this, cx| this.close(id, window, cx)).ok();
                }
            }
        })
        .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
        .child(drop_zone(id, ix, false, this, colors))
        .child(drop_zone(id, ix, true, this, colors))
        .child(tab_icon(
            kind,
            &title,
            if active { Color::Default } else { Color::Muted },
        ))
        .child(
            div().min_w_0().child(
                Text::new(title)
                    .size(TextSize::Small)
                    .color(if active { Color::Default } else { Color::Muted })
                    .truncate(true),
            ),
        )
        .child(
            div()
                .id(("close-right-tab", key))
                .flex_none()
                .size(px(18.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .hover(move |style| style.bg(close_hover))
                .child(
                    Icon::new(IconName::WindowClose)
                        .icon_size(IconSize::XSmall)
                        .color(Color::Muted),
                )
                .when(!active, |el| {
                    el.invisible().group_hover(group, |style| style.visible())
                })
                .on_click({
                    let this = this.clone();
                    move |_, window, cx| {
                        cx.stop_propagation();
                        this.update(cx, |this, cx| this.close(id, window, cx)).ok();
                    }
                }),
        );

    let this = this.clone();
    ContextMenu::new(("right-tab-menu", key))
        .h_full()
        .flex_none()
        .max_w(px(160.))
        .child(tab)
        .menu(move |_, _| {
            let close = this.clone();
            let others = this.clone();
            let right = this.clone();
            let mut close_item = MenuItem::new("Close tab").icon(IconName::WindowClose);
            if let Some(keys) = close_keys.clone() {
                close_item = close_item.keybinding(keys_text(&keys));
            }
            Menu::new()
                .item(close_item.on_click(move |window, cx| {
                    close.update(cx, |this, cx| this.close(id, window, cx)).ok();
                }))
                .item(MenuItem::new("Close other tabs").disabled(single).on_click(
                    move |window, cx| {
                        (others.update(cx, |this, cx| this.close_others(id, window, cx))).ok();
                    },
                ))
                .item(
                    MenuItem::new("Close tabs to the right")
                        .disabled(!has_right)
                        .on_click(move |window, cx| {
                            (right.update(cx, |this, cx| this.close_to_right(id, window, cx))).ok();
                        }),
                )
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use client::{ClientInfo, Connection, HostInfo, Transport, TransportError};
    use futures::{FutureExt, future::BoxFuture};
    use gpui::{TestAppContext, VisualTestContext, size};
    use protocol::{ClientMessage, DeviceId, HostMessage, HostState, ProtocolVersion};
    use settings::{DeviceSettings, SyncedSettings};
    use tokio::sync::mpsc;

    use super::*;

    struct FakeHost(mpsc::UnboundedSender<mpsc::Receiver<ClientMessage>>);

    impl Transport for FakeHost {
        fn connect(&self) -> BoxFuture<'static, Result<Connection, TransportError>> {
            let (tx, received) = mpsc::channel(64);
            let (host, rx) = mpsc::channel(64);
            let welcome = HostMessage::Welcome {
                version: ProtocolVersion::CURRENT,
                host_id: DeviceId::generate(),
                host_name: "test".into(),
                host_version: "0.0.0".into(),
            };
            let state = HostState::default();
            host.try_send(welcome).unwrap();
            host.try_send(HostMessage::HostSnapshot { state }).unwrap();
            self.0.send(received).unwrap();
            // Keeps the connection open.
            std::mem::forget(host);
            futures::future::ready(Ok(Connection { tx, rx })).boxed()
        }
    }

    struct Shell(Entity<RightSidebar>);

    impl Render for Shell {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            (div().key_context(crate::CONTEXT).size_full()).child(self.0.clone())
        }
    }

    type Connections = mpsc::UnboundedReceiver<mpsc::Receiver<ClientMessage>>;

    fn setup(
        cx: &mut TestAppContext,
    ) -> (Entity<RightSidebar>, Connections, &mut VisualTestContext) {
        let (connected, connections) = mpsc::unbounded_channel();
        cx.update(|cx| {
            settings::init_in_memory(SyncedSettings::default(), DeviceSettings::default(), cx);
            cx.set_global(theme::Theme::dark());
            ui::init(cx);
            keymap::init(cx);
            crate::init(cx);
            let id = DeviceId::generate();
            let host = HostInfo {
                id,
                name: "test".into(),
                local: true,
            };
            let info = ClientInfo {
                device_id: id,
                name: "test".into(),
                version: "0.0.0".into(),
            };
            client::init(host, FakeHost(connected), info, cx);
        });
        let (shell, cx) = cx.add_window_view(|window, cx| {
            Workspace::init(window, cx);
            Shell(cx.new(RightSidebar::new))
        });
        cx.simulate_resize(size(px(500.), px(400.)));
        cx.run_until_parked();
        let sidebar = shell.read_with(cx, |shell, _| shell.0.clone());
        (sidebar, connections, cx)
    }

    #[gpui::test]
    fn a_shell_starts_once_its_tab_shows(cx: &mut TestAppContext) {
        let (sidebar, mut connections, cx) = setup(cx);
        let mut received = connections.try_recv().unwrap();
        let mut opened = || {
            let mut opened = 0;
            while let Ok(message) = received.try_recv() {
                let opens = matches!(
                    message,
                    ClientMessage::Request {
                        command: protocol::Command::OpenTerminal { .. },
                        ..
                    }
                );
                opened += usize::from(opens);
            }
            opened
        };
        assert_eq!(opened(), 1);
        sidebar.update_in(cx, |sidebar, window, cx| {
            sidebar.open(PanelKind::Terminal, window, cx);
            let first = sidebar.tabs[0].id;
            sidebar.activate(first, window, cx);
        });
        cx.run_until_parked();
        assert_eq!(opened(), 0, "the new tab was never on screen");
        for expected in [1, 0] {
            sidebar.update_in(cx, |sidebar, window, cx| {
                let second = sidebar.tabs[1].id;
                sidebar.activate(second, window, cx);
            });
            cx.run_until_parked();
            assert_eq!(opened(), expected);
            sidebar.update_in(cx, |sidebar, window, cx| {
                let first = sidebar.tabs[0].id;
                sidebar.activate(first, window, cx);
            });
            cx.run_until_parked();
            assert_eq!(opened(), 0);
        }
    }

    #[gpui::test]
    fn a_file_has_one_tab_and_isnt_saved(cx: &mut TestAppContext) {
        let (sidebar, _connections, cx) = setup(cx);
        let root = protocol::FileRoot {
            project_id: protocol::ProjectId::generate(),
            thread_id: None,
        };
        let open = |path: &str, cx: &mut VisualTestContext| {
            sidebar.update_in(cx, |sidebar, window, cx| {
                let file = OpenFile {
                    client: Client::local(cx),
                    root,
                    path: path.into(),
                    line: Some(3),
                };
                sidebar.open_file(file, window, cx);
            });
            cx.run_until_parked();
        };
        let tabs = |cx: &mut VisualTestContext| {
            sidebar.read_with(cx, |this, cx| {
                let titles = this.tabs.iter().map(|tab| tab.title(cx).to_string());
                (titles.collect::<Vec<_>>(), this.active)
            })
        };
        let saved = |cx: &mut VisualTestContext| {
            cx.update(|_, cx| {
                let saved = &cx.device_settings().workbench;
                (saved.right_tabs.clone().unwrap(), saved.right_active_tab)
            })
        };
        open("src/a.rs", cx);
        open("b.rs", cx);
        open("src/a.rs", cx);
        let (titles, active) = tabs(cx);
        assert_eq!(titles[1..], ["a.rs", "b.rs"]);
        assert_eq!(active, Some(1));
        assert_eq!(saved(cx), (vec!["terminal".to_owned()], None));

        sidebar.update_in(cx, |sidebar, window, cx| {
            sidebar.open(PanelKind::Terminal, window, cx);
        });
        assert_eq!(saved(cx).1, Some(1));
        open("b.rs", cx);
        let secondary = if cfg!(target_os = "macos") {
            "cmd"
        } else {
            "ctrl"
        };
        cx.simulate_keystrokes(&format!("{secondary}-w"));
        assert_eq!(tabs(cx).0.len(), 3);
        assert!(!tabs(cx).0.contains(&"b.rs".to_owned()));
    }

    #[gpui::test]
    fn shortcuts_in_a_terminal_are_the_shells(cx: &mut TestAppContext) {
        let (sidebar, _connections, cx) = setup(cx);
        sidebar.update_in(cx, |sidebar, window, cx| {
            sidebar.open(PanelKind::Terminal, window, cx);
            assert!(sidebar.terminal_focused(window, cx));
        });
        cx.run_until_parked();
        let tabs = |cx: &mut VisualTestContext| sidebar.read_with(cx, |this, _| this.tabs.len());
        if !cfg!(target_os = "macos") {
            cx.simulate_keystrokes("ctrl-w");
            assert_eq!(tabs(cx), 2);
        }
        let close = if cfg!(target_os = "macos") {
            "cmd-w"
        } else {
            "ctrl-shift-w"
        };
        cx.simulate_keystrokes(close);
        assert_eq!(tabs(cx), 1);
        // The terminal that's left takes over, so the same key goes on.
        sidebar.update_in(cx, |sidebar, window, cx| {
            assert!(sidebar.terminal_focused(window, cx));
        });
        cx.simulate_keystrokes(close);
        assert_eq!(tabs(cx), 0);
    }
}
