use gpui::{
    Action, App, InteractiveElement, ParentElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use platform::TitleBar;
use ui::{Button, ButtonVariant, IconName, Side, TooltipExt};
use workspace::{TabBar, Workspace};

use crate::{
    CloseTab, GoBack, GoForward, NewThread, ReopenTab, ToggleFileTree, ToggleLeftSidebar,
    ToggleRightSidebar, ToggleRightSidebarMaximized, tooltip,
};

pub(crate) fn top_bar(
    left_open: bool,
    right_open: bool,
    right_maximized: bool,
    tree_open: bool,
    opacity: f32,
    window: &Window,
    cx: &App,
) -> TitleBar {
    let traffic_lights = cfg!(target_os = "macos") && !window.is_fullscreen();
    let workspace = Workspace::global(cx).read(cx);
    let can_go_back = workspace.can_go_back(cx);
    let can_go_forward = workspace.can_go_forward(cx);

    TitleBar::new()
        .content_opacity(opacity)
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(2.))
                // Lines the sidebar toggle up with the rail's buttons below it.
                .when(!traffic_lights, |this| this.pl(px(6.)))
                .child(
                    button(
                        "toggle-left-sidebar",
                        if left_open {
                            IconName::SidebarLeftFilled
                        } else {
                            IconName::SidebarLeft
                        },
                    )
                    .with_tooltip(
                        tooltip(
                            if left_open {
                                "Hide sidebar"
                            } else {
                                "Show sidebar"
                            },
                            &ToggleLeftSidebar,
                            cx,
                        )
                        .side(Side::Bottom),
                    )
                    .on_click(|_, window, cx| {
                        window.dispatch_action(ToggleLeftSidebar.boxed_clone(), cx)
                    }),
                )
                .child(
                    button("go-back", IconName::ArrowLeft)
                        .disabled(!can_go_back)
                        .with_tooltip(tooltip("Back", &GoBack, cx).side(Side::Bottom))
                        .on_click(|_, window, cx| window.dispatch_action(GoBack.boxed_clone(), cx)),
                )
                .child(
                    button("go-forward", IconName::ArrowRight)
                        .disabled(!can_go_forward)
                        .with_tooltip(tooltip("Forward", &GoForward, cx).side(Side::Bottom))
                        .on_click(|_, window, cx| {
                            window.dispatch_action(GoForward.boxed_clone(), cx)
                        }),
                ),
        )
        // The space around the tabs is still part of the drag area.
        .child(
            TabBar::new()
                .close_keybinding(keymap::keys_for(&CloseTab, cx))
                .reopen_keybinding(keymap::keys_for(&ReopenTab, cx))
                .end_slot(
                    button("new-thread", IconName::Plus)
                        .ml(px(2.))
                        .with_tooltip(tooltip("New thread", &NewThread, cx).side(Side::Bottom))
                        .on_click(|_, window, cx| {
                            window.dispatch_action(NewThread.boxed_clone(), cx)
                        }),
                ),
        )
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(2.))
                .pr(px(6.))
                .when(right_open, |this| {
                    this.child(
                        button(
                            "toggle-right-sidebar-maximized",
                            if right_maximized {
                                IconName::Minimize
                            } else {
                                IconName::Maximize
                            },
                        )
                        .with_tooltip(
                            tooltip(
                                if right_maximized {
                                    "Restore right sidebar"
                                } else {
                                    "Maximize right sidebar"
                                },
                                &ToggleRightSidebarMaximized,
                                cx,
                            )
                            .side(Side::Bottom),
                        )
                        .on_click(|_, window, cx| {
                            window.dispatch_action(ToggleRightSidebarMaximized.boxed_clone(), cx)
                        }),
                    )
                })
                .child(
                    button(
                        "toggle-right-sidebar",
                        if right_open {
                            IconName::SidebarRightFilled
                        } else {
                            IconName::SidebarRight
                        },
                    )
                    .with_tooltip(
                        tooltip(
                            if right_open {
                                "Hide right sidebar"
                            } else {
                                "Show right sidebar"
                            },
                            &ToggleRightSidebar,
                            cx,
                        )
                        .side(Side::Bottom),
                    )
                    .on_click(|_, window, cx| {
                        window.dispatch_action(ToggleRightSidebar.boxed_clone(), cx)
                    }),
                )
                .child(
                    button(
                        "toggle-file-tree",
                        if tree_open {
                            IconName::FolderTreeFilled
                        } else {
                            IconName::FolderTree
                        },
                    )
                    .with_tooltip(
                        tooltip(
                            if tree_open {
                                "Hide file tree"
                            } else {
                                "Show file tree"
                            },
                            &ToggleFileTree,
                            cx,
                        )
                        .side(Side::Bottom),
                    )
                    .on_click(|_, window, cx| {
                        window.dispatch_action(ToggleFileTree.boxed_clone(), cx)
                    }),
                ),
        )
}

fn button(id: &'static str, icon: IconName) -> Button {
    // `occlude` keeps Windows from treating the button as part of the native drag area.
    Button::new(id)
        .icon(icon)
        .variant(ButtonVariant::Ghost)
        .occlude()
}
