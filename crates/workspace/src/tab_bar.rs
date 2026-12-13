use gpui::{
    AnyElement, App, Entity, InteractiveElement, IntoElement, ParentElement, RenderOnce,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use protocol::{DEFAULT_THREAD_TITLE, ThreadStatus};
use theme::{ActiveTheme, ThemeColors};
use thread_view::ThreadStatusIcon;
use ui::{
    Button, ButtonSize, ButtonVariant, Color, IconName, Side, Text, TextSize, Tooltip, TooltipExt,
};

use crate::{TabId, Workspace};

/// The global workspace's tabs, for the title bar: status, title and a close button each.
/// Click to activate; middle-click or the × closes.
#[derive(IntoElement, Default)]
pub struct TabBar;

impl TabBar {
    pub fn new() -> Self {
        Self
    }
}

impl RenderOnce for TabBar {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = cx.theme().colors.clone();
        let entity = Workspace::global(cx);
        let workspace = entity.read(cx);
        let store = workspace.host_store().read(cx);
        let tabs: Vec<AnyElement> = workspace
            .tabs()
            .iter()
            .enumerate()
            .map(|(ix, tab)| {
                let (title, status) = match tab.id(cx) {
                    TabId::Thread(id) => match store.thread(id) {
                        Some(thread) => (thread.title.clone(), thread.status),
                        None => (DEFAULT_THREAD_TITLE.to_owned(), ThreadStatus::Idle),
                    },
                };
                let active = workspace.active_index() == Some(ix);
                tab_element(ix, title.into(), status, active, &entity, &colors)
            })
            .collect();

        div()
            .id("tabs")
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .gap(px(2.))
            .px(px(4.))
            .overflow_x_scroll()
            .children(tabs)
    }
}

fn tab_element(
    ix: usize,
    title: SharedString,
    status: ThreadStatus,
    active: bool,
    workspace: &Entity<Workspace>,
    colors: &ThemeColors,
) -> AnyElement {
    let group = SharedString::from(format!("tab-{ix}"));
    let activate = workspace.downgrade();
    let middle_close = workspace.downgrade();
    let close = workspace.downgrade();

    div()
        .id(("tab", ix))
        .group(group.clone())
        // Keeps the title bar from treating the tab as part of the window drag area.
        .occlude()
        .h(px(28.))
        .min_w(px(96.))
        .max_w(px(200.))
        .flex_shrink(1.)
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
                    .hover(|style| style.bg(colors.hover))
            }
        })
        .on_click(move |_, window, cx| {
            activate
                .update(cx, |workspace, cx| {
                    workspace.activate(ix, window, cx);
                    workspace.focus_active(window, cx);
                })
                .ok();
        })
        .on_aux_click(move |event, window, cx| {
            if event.is_middle_click() {
                middle_close
                    .update(cx, |workspace, cx| workspace.close_tab(ix, window, cx))
                    .ok();
            }
        })
        .child(ThreadStatusIcon::new(status))
        .child(
            div().flex_1().min_w_0().child(
                Text::new(title)
                    .size(TextSize::Small)
                    .color(if active { Color::Default } else { Color::Muted })
                    .truncate(true),
            ),
        )
        .child(
            Button::new(("close-tab", ix))
                .icon(IconName::WindowClose)
                .size(ButtonSize::XSmall)
                .variant(ButtonVariant::Ghost)
                .when(!active, |this| {
                    this.invisible().group_hover(group, |style| style.visible())
                })
                .with_tooltip(Tooltip::new("Close").side(Side::Bottom))
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    close
                        .update(cx, |workspace, cx| workspace.close_tab(ix, window, cx))
                        .ok();
                }),
        )
        .into_any_element()
}
