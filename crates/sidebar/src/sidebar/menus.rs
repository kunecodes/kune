use client::{Client, ProjectRef, ThreadRef};
use gpui::{App, ClipboardItem, Context, Window};
use protocol::{DeviceId, Hidden, Timestamp};
use settings::{Settings, SidebarGroupBy, SyncedSettings};
use thread_view::DraftId;
use ui::{IconName, Menu, MenuItem};
use workspace::Workspace;

use super::{Sidebar, online};
use crate::model::{Group, Row, SectionId, Target};

const HOUR: i64 = 60 * 60 * 1000;

type Toggle = (&'static str, fn(&mut SyncedSettings) -> &mut bool);

const SHOW: [Toggle; 3] = [
    ("Time", |s| &mut s.sidebar_show_time),
    ("Project", |s| &mut s.sidebar_show_project),
    ("Count when collapsed", |s| &mut s.sidebar_show_count),
];

const ACTIONS: [Toggle; 3] = [
    ("Pin", |s| &mut s.sidebar_pin_action),
    ("Mark as read", |s| &mut s.sidebar_read_action),
    ("Mark as done", |s| &mut s.sidebar_done_action),
];

const GROUPINGS: [(&str, SidebarGroupBy); 3] = [
    ("Status", SidebarGroupBy::Status),
    ("Project", SidebarGroupBy::Project),
    ("Don't group", SidebarGroupBy::None),
];

impl Sidebar {
    // `f` as a menu item's handler.
    fn act<F: Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static>(
        cx: &Context<Self>,
        f: F,
    ) -> impl Fn(&mut Window, &mut App) + use<F> + 'static {
        let this = cx.entity().downgrade();
        move |window, cx| {
            this.update(cx, |this, cx| f(this, window, cx)).ok();
        }
    }

    pub(super) fn row_menu(&self, row: Row, cx: &Context<Self>) -> Menu {
        let menu = match row {
            Row::Thread(id) => self.thread_menu(id, cx),
            Row::Draft(id) => Some(Self::draft_menu(id, cx)),
            Row::Project(id) => Some(self.project_menu(id, cx)),
            Row::Host(id) => self.host_menu(id, cx),
            Row::Group(Group::Section(id)) => Some(self.section_menu(id, cx)),
            _ => None,
        };
        menu.unwrap_or_else(|| self.view_menu(cx))
    }

    pub(super) fn view_menu(&self, cx: &Context<Self>) -> Menu {
        let group_by = cx.settings().sidebar_group_by;
        let toggles = |items: [Toggle; 3], cx: &App| {
            items.into_iter().fold(Menu::new(), |menu, (label, field)| {
                let on = *field(&mut cx.settings().clone());
                menu.item(
                    MenuItem::new(label)
                        .checked(on)
                        .keep_open(true)
                        .on_click(move |_, cx| cx.update_settings(|s| *field(s) = !on)),
                )
            })
        };
        let grouping = GROUPINGS
            .into_iter()
            .fold(Menu::new(), |menu, (label, to)| {
                menu.item(
                    MenuItem::new(label)
                        .checked(to == group_by)
                        .on_click(move |_, cx| cx.update_settings(|s| s.sidebar_group_by = to)),
                )
            });
        let current = (GROUPINGS.iter())
            .find(|(_, to)| *to == group_by)
            .map_or("", |(label, _)| *label);
        let project = self.selected_project(cx).filter(|project| {
            Client::for_host(project.host, cx).is_some_and(|client| online(&client, cx))
        });
        let local = Client::local(cx).host_id();
        Menu::new()
            .item(
                MenuItem::new("New thread")
                    .disabled(project.is_none())
                    .on_click(Self::act(cx, move |this, window, cx| {
                        if let Some(project) = project {
                            this.new_thread(project, window, cx)
                        }
                    })),
            )
            .item(
                MenuItem::new("Add project…").on_click(Self::act(cx, move |this, window, cx| {
                    this.add_project_on(local, window, cx)
                })),
            )
            .separator()
            .item(
                MenuItem::new("Group by")
                    .keybinding(current)
                    .submenu(grouping),
            )
            .item(MenuItem::new("Show").submenu(toggles(SHOW, cx)))
            .item(MenuItem::new("Quick actions").submenu(toggles(ACTIONS, cx)))
            .separator()
            .item(
                MenuItem::new("New section").on_click(Self::act(cx, |this, window, cx| {
                    this.start_section(None, window, cx)
                })),
            )
    }

    fn thread_menu(&self, id: ThreadRef, cx: &Context<Self>) -> Option<Menu> {
        let thread = self.thread(id, cx)?;
        let client = Client::for_host(id.host, cx)?;
        let offline = !online(&client, cx);
        let project = client.project_ref(thread.project_id);
        let project_name = self.project(project, cx)?.name;
        let pinned = self.shows_pinned(&thread, id);
        let hidden = thread.is_hidden(Timestamp::now());
        let active = self.is_active(id, cx);
        let (muted, unread) = (thread.muted, thread.unread);

        let item =
            |label: String, icon: IconName| MenuItem::new(label).icon(icon).disabled(offline);
        let menu = Menu::new()
            .item(
                MenuItem::new("Open in new tab")
                    .icon(IconName::OpenNewTab)
                    .on_click(Self::act(cx, move |this, window, cx| {
                        this.open_thread(id, true, true, window, cx)
                    })),
            )
            .item(
                item(format!("New thread in {project_name}"), IconName::Plus)
                    .on_click(Self::act(cx, move |this, window, cx| {
                        this.new_thread(project, window, cx)
                    })),
            )
            .item(
                item("Continue in a new thread".into(), IconName::Continue).on_click(Self::act(
                    cx,
                    move |_, window, cx| {
                        Workspace::global(cx).update(cx, |workspace, cx| {
                            workspace.continue_thread(id, None, window, cx)
                        });
                    },
                )),
            )
            .separator()
            .item(
                item("Rename".into(), IconName::Pen)
                    .on_click(Self::act(cx, move |this, window, cx| {
                        this.start_rename(id, window, cx)
                    })),
            )
            .item(
                item("Generate new title".into(), IconName::MagicStick)
                    .on_click(move |_, cx| thread_view::generate_title(id, cx)),
            )
            .item(
                MenuItem::new("Copy session ID")
                    .icon(IconName::Copy)
                    .on_click(move |_, cx| copy_session_id(id, cx)),
            )
            .separator();
        if thread.archived {
            return Some(
                menu.item(
                    item("Reopen".into(), IconName::Reset)
                        .on_click(Self::act(cx, move |this, _, cx| this.reopen(id, cx))),
                ),
            );
        }
        let menu = menu
            .item({
                let target = match pinned {
                    true => Target::Home,
                    false => Target::Pinned(usize::MAX),
                };
                item(if pinned { "Unpin" } else { "Pin" }.into(), IconName::Pin).on_click(
                    Self::act(cx, move |this, _, cx| this.move_thread(id, target, cx)),
                )
            })
            .item(
                item("Move to section".into(), IconName::Layers)
                    .submenu(self.sections_menu(id, cx)),
            )
            .item(
                // The thread on screen is read by being there.
                item(
                    if unread {
                        "Mark as read"
                    } else {
                        "Mark as unread"
                    }
                    .into(),
                    if unread {
                        IconName::LetterOpened
                    } else {
                        IconName::Letter
                    },
                )
                .disabled(offline || active)
                .on_click(Self::act(cx, move |this, _, cx| this.mark(id, !unread, cx))),
            )
            .item(
                item(
                    if muted { "Unmute" } else { "Mute" }.into(),
                    if muted {
                        IconName::Bell
                    } else {
                        IconName::BellOff
                    },
                )
                .on_click(Self::act(cx, move |this, _, cx| this.mute(id, !muted, cx))),
            );
        let menu = match hidden {
            true => menu.item(
                item("Show again".into(), IconName::Eye)
                    .on_click(Self::act(cx, move |this, _, cx| this.hide(id, None, cx))),
            ),
            false => {
                menu.item(item("Hide".into(), IconName::EyeClosed).submenu(Self::hide_menu(id, cx)))
            }
        };
        Some(
            menu.separator().item(
                item("Mark as done".into(), IconName::Check)
                    .on_click(Self::act(cx, move |this, _, cx| this.mark_done(id, cx))),
            ),
        )
    }

    fn draft_menu(id: DraftId, cx: &Context<Self>) -> Menu {
        Menu::new()
            .item(
                MenuItem::new("Open in new tab")
                    .icon(IconName::OpenNewTab)
                    .on_click(Self::act(cx, move |this, window, cx| {
                        this.open_draft(id, true, window, cx)
                    })),
            )
            .separator()
            .item(
                MenuItem::new("Discard draft")
                    .icon(IconName::Trash)
                    .destructive(true)
                    .on_click(Self::act(cx, move |this, _, cx| this.discard_draft(id, cx))),
            )
    }

    fn hide_menu(id: ThreadRef, cx: &Context<Self>) -> Menu {
        let times = [
            ("For 1 hour", HOUR),
            ("For 4 hours", 4 * HOUR),
            ("For 1 day", 24 * HOUR),
            ("For 1 week", 7 * 24 * HOUR),
        ];
        (times.into_iter())
            .fold(Menu::new(), |menu, (label, time)| {
                menu.item(
                    MenuItem::new(label).on_click(Self::act(cx, move |this, _, cx| {
                        let at = Timestamp(Timestamp::now().0 + time);
                        this.hide(id, Some(Hidden::Until { at }), cx)
                    })),
                )
            })
            .separator()
            .item(
                MenuItem::new("Until reply").on_click(Self::act(cx, move |this, _, cx| {
                    this.hide(id, Some(Hidden::UntilReply), cx)
                })),
            )
    }

    fn sections_menu(&self, id: ThreadRef, cx: &Context<Self>) -> Menu {
        let model = self.model(cx);
        let current = model.section_of(id);
        let mut menu = Menu::new().max_height(gpui::px(320.));
        for section in &model.sections {
            let to = section.id;
            menu = menu.item(
                MenuItem::new(section.name.clone())
                    .checked(current == Some(to))
                    .on_click(Self::act(cx, move |this, _, cx| {
                        this.move_thread(id, Target::Section(to, usize::MAX), cx)
                    })),
            );
        }
        if !model.sections.is_empty() {
            menu = menu.separator();
        }
        if current.is_some() {
            menu = menu.item(
                MenuItem::new("Remove from section").on_click(Self::act(cx, move |this, _, cx| {
                    this.move_thread(id, Target::Home, cx)
                })),
            );
        }
        menu.item(
            MenuItem::new("New section").on_click(Self::act(cx, move |this, window, cx| {
                this.start_section(Some(id), window, cx)
            })),
        )
    }

    fn section_menu(&self, id: SectionId, cx: &Context<Self>) -> Menu {
        let sections = &cx.settings().sidebar_sections;
        let ix = sections.iter().position(|section| section.id == id);
        let last = sections.len().saturating_sub(1);
        let move_by = |delta: isize| {
            Self::act(cx, move |_, _, cx| {
                cx.update_settings(|settings| {
                    let sections = &mut settings.sidebar_sections;
                    let Some(ix) = sections.iter().position(|section| section.id == id) else {
                        return;
                    };
                    if let Some(to) = ix
                        .checked_add_signed(delta)
                        .filter(|to| *to < sections.len())
                    {
                        sections.swap(ix, to);
                    }
                })
            })
        };
        Menu::new()
            .item(
                MenuItem::new("Rename")
                    .icon(IconName::Pen)
                    .on_click(Self::act(cx, move |this, window, cx| {
                        this.rename_section(id, window, cx)
                    })),
            )
            .separator()
            .item(
                MenuItem::new("Move up")
                    .icon(IconName::ArrowUp)
                    .disabled(ix.is_none_or(|ix| ix == 0))
                    .on_click(move_by(-1)),
            )
            .item(
                MenuItem::new("Move down")
                    .icon(IconName::ArrowDown)
                    .disabled(ix.is_none_or(|ix| ix == last))
                    .on_click(move_by(1)),
            )
            .separator()
            .item(
                MenuItem::new("Remove section")
                    .icon(IconName::Trash)
                    .on_click(move |_, cx| {
                        cx.update_settings(|settings| {
                            settings.sidebar_sections.retain(|section| section.id != id)
                        })
                    }),
            )
    }

    fn project_menu(&self, id: ProjectRef, cx: &Context<Self>) -> Menu {
        let offline = Client::for_host(id.host, cx).is_none_or(|client| !online(&client, cx));
        Menu::new()
            .item(
                MenuItem::new("New thread")
                    .icon(IconName::Plus)
                    .disabled(offline)
                    .on_click(Self::act(cx, move |this, window, cx| {
                        this.new_thread(id, window, cx)
                    })),
            )
            .separator()
            .item(
                MenuItem::new("Remove project…")
                    .icon(IconName::Trash)
                    .destructive(true)
                    .disabled(offline)
                    .on_click(Self::act(cx, move |this, _, cx| {
                        this.open_remove_dialog(id, cx)
                    })),
            )
    }

    pub(super) fn host_menu(&self, host: DeviceId, cx: &Context<Self>) -> Option<Menu> {
        let client = Client::for_host(host, cx)?;
        let offline = !online(&client, cx);
        let empty = client.host_store().read(cx).projects().is_empty();
        let menu = Menu::new()
            .item(
                MenuItem::new("New thread")
                    .icon(IconName::Plus)
                    .disabled(offline || empty)
                    .on_click(Self::act(cx, move |this, window, cx| {
                        this.new_thread_on(host, window, cx)
                    })),
            )
            .item(
                MenuItem::new("Add project…")
                    .icon(IconName::AddFolder)
                    .disabled(offline)
                    .on_click(Self::act(cx, move |this, window, cx| {
                        this.add_project_on(host, window, cx)
                    })),
            )
            .separator()
            .item(
                MenuItem::new("Device settings")
                    .icon(IconName::Devices)
                    .on_click(|window, cx| {
                        window.dispatch_action(Box::new(settings_ui::ShowDeviceSettings), cx)
                    }),
            );
        if client.is_local() {
            return Some(menu);
        }
        Some(
            menu.item(
                MenuItem::new("Disconnect")
                    .icon(IconName::Logout)
                    .destructive(true)
                    .on_click(move |_, cx| {
                        if let Some(devices) = devices::Devices::try_global(cx) {
                            devices.update(cx, |devices, cx| devices.forget(host, cx));
                        }
                    }),
            ),
        )
    }
}

// The harness's own ID for the latest session, what its CLI takes to resume it.
fn copy_session_id(thread_id: ThreadRef, cx: &mut App) {
    let Some(client) = Client::for_host(thread_id.host, cx) else {
        return;
    };
    let loaded = client.load_thread(thread_id.thread, cx);
    cx.spawn(async move |cx| {
        let store = match loaded.await {
            Ok(store) => store,
            Err(err) => {
                tracing::warn!(%thread_id, "couldn't load the thread's sessions: {err}");
                return;
            }
        };
        cx.update(|cx| {
            let session_id = (store.read(cx).sessions().iter().rev())
                .find_map(|session| session.harness_session_id.clone());
            match session_id {
                Some(id) => cx.write_to_clipboard(ClipboardItem::new_string(id)),
                None => tracing::info!(%thread_id, "the thread has no session yet"),
            }
        });
    })
    .detach();
}
