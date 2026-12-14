use gpui::{
    AnyElement, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    Render, RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, px,
};
use protocol::{DEFAULT_THREAD_TITLE, ThreadStatus};
use theme::{ActiveTheme, ThemeColors};
use thread_view::ThreadStatusIcon;
use ui::{
    Button, ButtonSize, ButtonVariant, Color, ContextMenu, Icon, IconName, IconSize, Menu,
    MenuItem, Side, Text, TextSize, Tooltip, TooltipExt,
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
    status: Option<ThreadStatus>,
    active: bool,
    closable: bool,
    has_right: bool,
    single: bool,
}

#[derive(Clone)]
struct DraggedTab {
    id: TabId,
    title: SharedString,
    status: Option<ThreadStatus>,
}

impl Render for DraggedTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = &cx.theme().colors;
        div()
            .h(px(28.))
            .max_w(px(200.))
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(8.))
            .rounded(px(6.))
            .bg(colors.raised)
            .border_1()
            .border_color(colors.border)
            .shadow_md()
            .opacity(0.9)
            .child(tab_icon(self.status))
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
        let store = workspace.host_store().read(cx);
        let len = workspace.tabs().len();
        let infos: Vec<TabInfo> = workspace
            .tabs()
            .iter()
            .enumerate()
            .map(|(ix, tab)| {
                let (title, tooltip, status) = match tab.location(cx) {
                    Location::Thread(id) => match store.thread(id) {
                        Some(thread) => {
                            let title = SharedString::from(thread.title.clone());
                            (title.clone(), title, Some(thread.status))
                        }
                        None => (
                            DEFAULT_THREAD_TITLE.into(),
                            DEFAULT_THREAD_TITLE.into(),
                            None,
                        ),
                    },
                    Location::Draft(project_id) => {
                        let tooltip = match store.project(project_id) {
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
        let tabs: Vec<AnyElement> = infos
            .into_iter()
            .map(|info| tab_element(info, &self.close_keybinding, &entity, &colors))
            .collect();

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

fn tab_icon(status: Option<ThreadStatus>) -> AnyElement {
    match status {
        Some(status) => ThreadStatusIcon::new(status).into_any_element(),
        None => Icon::new(IconName::PenNewSquare)
            .icon_size(IconSize::Small)
            .color(Color::Muted)
            .into_any_element(),
    }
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
        title: title.clone(),
        status,
    };
    let accent = colors.accent;
    let hover = colors.hover;

    let tab = div()
        .id(("tab", key))
        .group(group.clone())
        // Keeps the title bar from treating the tab as part of the window drag area.
        .occlude()
        .size_full()
        .flex()
        .items_center()
        .gap(px(6.))
        .pl(px(8.))
        .pr(px(4.))
        .rounded(px(6.))
        .border_1()
        .cursor_pointer()
        .map(|this| {
            if active {
                this.bg(colors.raised).border_color(colors.border)
            } else {
                this.border_color(gpui::transparent_black())
                    .hover(move |style| style.bg(hover))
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
        .drag_over::<DraggedTab>(move |style, dragged, _, _| {
            if dragged.id == id {
                style
            } else {
                style.bg(hover).border_color(accent)
            }
        })
        .on_drop({
            let workspace = workspace.downgrade();
            move |dragged: &DraggedTab, _, cx| {
                workspace
                    .update(cx, |workspace, cx| workspace.move_tab(dragged.id, ix, cx))
                    .ok();
            }
        })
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
            this.child(
                Button::new(("close-tab", key))
                    .icon(IconName::WindowClose)
                    .size(ButtonSize::XSmall)
                    .variant(ButtonVariant::Ghost)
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
