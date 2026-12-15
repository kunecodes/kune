use gpui::{
    AnyElement, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    Render, RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, px,
};
use protocol::{DEFAULT_THREAD_TITLE, HarnessId, ThreadStatus};
use theme::{ActiveTheme, ThemeColors};
use thread_view::ThreadStatusIcon;
use ui::{
    Color, ContextMenu, Icon, IconName, IconSize, Menu, MenuItem, Side, Text, TextSize, Tooltip,
    TooltipExt,
};

use crate::{Location, TabId, Workspace};

#[derive(IntoElement, Default)]
pub struct TabBar {
    close_keybinding: Option<SharedString>,
    end_slot: Option<AnyElement>,
}

impl TabBar {
    pub fn new() -> Self {
        Self::default()
    }

    /// Shown next to "Close tab" in a tab's context menu.
    pub fn close_keybinding(mut self, keys: Option<SharedString>) -> Self {
        self.close_keybinding = keys;
        self
    }

    /// Right after the tabs, e.g. a new thread button.
    pub fn end_slot(mut self, element: impl IntoElement) -> Self {
        self.end_slot = Some(element.into_any_element());
        self
    }
}

struct TabInfo {
    id: TabId,
    ix: usize,
    title: SharedString,
    tooltip: SharedString,
    status: Option<(ThreadStatus, HarnessId)>,
    active: bool,
    closable: bool,
    has_right: bool,
    single: bool,
}

#[derive(Clone)]
struct DraggedTab {
    id: TabId,
    ix: usize,
    title: SharedString,
    status: Option<(ThreadStatus, HarnessId)>,
}

impl Render for DraggedTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = &cx.theme().colors;
        div()
            .font_family(ui::SANS)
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
            .child(tab_icon(self.status.clone()))
            .child(
                Text::new(self.title.clone())
                    .size(TextSize::Small)
                    .truncate(true),
            )
    }
}

impl RenderOnce for TabBar {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = cx.theme().colors.clone();
        let entity = Workspace::global(cx);
        let workspace = entity.read(cx);
        let len = workspace.tabs().len();
        let infos: Vec<TabInfo> = workspace
            .tabs()
            .iter()
            .enumerate()
            .map(|(ix, tab)| {
                let location = tab.location(cx);
                let store = workspace
                    .host_store(location.host_id())
                    .map(|store| store.read(cx));
                let (title, tooltip, status) = match location {
                    Location::Thread(_, id) => match store.and_then(|store| store.thread(id)) {
                        Some(thread) => {
                            let title = SharedString::from(thread.title.clone());
                            (
                                title.clone(),
                                title,
                                Some((thread.status, thread.harness.clone())),
                            )
                        }
                        None => (
                            DEFAULT_THREAD_TITLE.into(),
                            DEFAULT_THREAD_TITLE.into(),
                            None,
                        ),
                    },
                    Location::Draft(_, project_id) => {
                        let tooltip = match store.and_then(|store| store.project(project_id)) {
                            Some(project) => format!("New thread in {}", project.name).into(),
                            None => DEFAULT_THREAD_TITLE.into(),
                        };
                        (DEFAULT_THREAD_TITLE.into(), tooltip, None)
                    }
                };
                TabInfo {
                    id: tab.id(),
                    ix,
                    title,
                    tooltip,
                    status,
                    active: workspace.active_index() == Some(ix),
                    closable: workspace.can_close(tab.id(), cx),
                    has_right: ix + 1 < len,
                    single: len == 1,
                }
            })
            .collect();
        let active_ix = workspace.active_index();
        let mut tabs: Vec<AnyElement> = Vec::with_capacity(infos.len() * 2);
        for info in infos {
            let ix = info.ix;
            if ix > 0 {
                let hidden = active_ix == Some(ix) || active_ix == Some(ix - 1);
                tabs.push(
                    div()
                        .flex_none()
                        .w(px(1.))
                        .h(px(14.))
                        .when(!hidden, |this| this.bg(colors.border))
                        .into_any_element(),
                );
            }
            tabs.push(tab_element(info, &self.close_keybinding, &entity, &colors));
        }

        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .gap(px(2.))
            .pl(px(4.))
            .child(
                div()
                    .id("tabs")
                    .min_w_0()
                    .h_full()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .overflow_x_scroll()
                    .children(tabs),
            )
            .children(self.end_slot)
    }
}

fn tab_icon(status: Option<(ThreadStatus, HarnessId)>) -> AnyElement {
    match status {
        Some((status, harness)) => ThreadStatusIcon::new(status)
            .harness(harness)
            .into_any_element(),
        None => Icon::new(IconName::PenNewSquare)
            .icon_size(IconSize::Small)
            .color(Color::Muted)
            .into_any_element(),
    }
}

fn drop_zone(
    id: TabId,
    ix: usize,
    after: bool,
    workspace: &Entity<Workspace>,
    colors: &ThemeColors,
) -> impl IntoElement {
    let accent = colors.accent;
    let target = move |dragged: &DraggedTab| {
        let to = if after { ix + 1 } else { ix };
        let to = if dragged.ix < to { to - 1 } else { to };
        (dragged.id != id && to != dragged.ix).then_some(to)
    };
    let workspace = workspace.downgrade();
    div()
        .id(("tab-drop", id.0 * 2 + after as u64))
        .absolute()
        .top_0()
        .bottom_0()
        .w_1_2()
        .map(|this| if after { this.right_0() } else { this.left_0() })
        .drag_over::<DraggedTab>(move |style, dragged, _, _| {
            if target(dragged).is_none() {
                style
            } else if after {
                style.border_r_2().border_color(accent)
            } else {
                style.border_l_2().border_color(accent)
            }
        })
        .on_drop(move |dragged: &DraggedTab, _, cx| {
            if let Some(to) = target(dragged) {
                workspace
                    .update(cx, |workspace, cx| workspace.move_tab(dragged.id, to, cx))
                    .ok();
            }
        })
}

fn tab_element(
    info: TabInfo,
    close_keybinding: &Option<SharedString>,
    workspace: &Entity<Workspace>,
    colors: &ThemeColors,
) -> AnyElement {
    let TabInfo {
        id,
        ix,
        title,
        tooltip,
        status,
        active,
        closable,
        has_right,
        single,
    } = info;
    let key = id.0;
    let group = SharedString::from(format!("tab-{key}"));
    let dragged = DraggedTab {
        id,
        ix,
        title: title.clone(),
        status: status.clone(),
    };
    let hover = colors.hover;

    let tab = div()
        .id(("tab", key))
        .group(group.clone())
        // Keeps the title bar from treating the tab as part of the window drag area.
        .occlude()
        .relative()
        .size_full()
        .flex()
        .items_center()
        .gap(px(6.))
        .pl(px(8.))
        .pr(px(4.))
        .rounded(px(6.))
        .cursor_pointer()
        .map(|this| {
            if active {
                this.bg(hover)
            } else {
                this.hover(move |style| style.bg(hover.opacity(0.6)))
            }
        })
        .with_tooltip(Tooltip::new(tooltip).side(Side::Bottom))
        .on_click({
            let workspace = workspace.downgrade();
            move |_, window, cx| {
                workspace
                    .update(cx, |workspace, cx| {
                        if let Some(ix) = workspace.tabs().iter().position(|t| t.id() == id) {
                            workspace.activate(ix, window, cx);
                            workspace.focus_active(window, cx);
                        }
                    })
                    .ok();
            }
        })
        .on_aux_click({
            let workspace = workspace.downgrade();
            move |event, window, cx| {
                if event.is_middle_click() {
                    workspace
                        .update(cx, |workspace, cx| workspace.close_tab(id, window, cx))
                        .ok();
                }
            }
        })
        .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
        .child(drop_zone(id, ix, false, workspace, colors))
        .child(drop_zone(id, ix, true, workspace, colors))
        .child(tab_icon(status))
        .child(
            div().flex_1().min_w_0().child(
                Text::new(title)
                    .size(TextSize::Small)
                    .color(if active { Color::Default } else { Color::Muted })
                    .truncate(true),
            ),
        )
        .when(closable, |this| {
            let workspace = workspace.downgrade();
            let close_hover = colors.border;
            this.child(
                div()
                    .id(("close-tab", key))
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
                    .when(!active, |this| {
                        this.invisible().group_hover(group, |style| style.visible())
                    })
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        workspace
                            .update(cx, |workspace, cx| workspace.close_tab(id, window, cx))
                            .ok();
                    }),
            )
        });

    let workspace = workspace.downgrade();
    let close_keybinding = close_keybinding.clone();
    ContextMenu::new(("tab-menu", key))
        .h(px(28.))
        .w(px(176.))
        .min_w(px(96.))
        .flex_shrink(1.)
        .child(tab)
        .menu(move |_, _| {
            let close = workspace.clone();
            let others = workspace.clone();
            let right = workspace.clone();
            let mut close_item = MenuItem::new("Close tab").icon(IconName::WindowClose);
            if let Some(keys) = close_keybinding.clone() {
                close_item = close_item.keybinding(keys);
            }
            Menu::new()
                .item(close_item.disabled(!closable).on_click(move |window, cx| {
                    close
                        .update(cx, |workspace, cx| workspace.close_tab(id, window, cx))
                        .ok();
                }))
                .item(MenuItem::new("Close other tabs").disabled(single).on_click(
                    move |window, cx| {
                        others
                            .update(cx, |workspace, cx| {
                                workspace.close_other_tabs(id, window, cx)
                            })
                            .ok();
                    },
                ))
                .item(
                    MenuItem::new("Close tabs to the right")
                        .disabled(!has_right)
                        .on_click(move |window, cx| {
                            right
                                .update(cx, |workspace, cx| {
                                    workspace.close_tabs_to_right(id, window, cx)
                                })
                                .ok();
                        }),
                )
        })
        .into_any_element()
}
