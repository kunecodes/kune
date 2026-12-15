use client::Client;
use gpui::{
    AppContext, Context, ElementId, Entity, EventEmitter, InteractiveElement, IntoElement,
    ParentElement, Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Task, Window, div, prelude::FluentBuilder, px,
};
use protocol::{FolderListing, HostPath};
use theme::ActiveTheme;
use ui::{
    Color, Icon, IconName, IconSize, InputSize, Scrollbar, Spinner, Text, TextInput,
    TextInputEvent, TextSize,
};

const LIST_HEIGHT: gpui::Pixels = px(280.);

pub(crate) enum FolderPickerEvent {
    Added,
}

pub(crate) struct FolderPicker {
    client: Client,
    input: Entity<TextInput>,
    listing: Option<FolderListing>,
    error: Option<SharedString>,
    busy: bool,
    scroll: ScrollHandle,
    task: Option<Task<()>>,
    _events: Subscription,
}

impl EventEmitter<FolderPickerEvent> for FolderPicker {}

impl FolderPicker {
    pub(crate) fn new(client: Client, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            TextInput::new(window, cx)
                .placeholder("Path")
                .size(InputSize::Small)
                .start_icon(IconName::Folder)
        });
        let _events = cx.subscribe(&input, |this, input, event: &TextInputEvent, cx| {
            if let TextInputEvent::Submitted = event {
                let path = input.read(cx).value().trim().to_owned();
                this.go((!path.is_empty()).then(|| path.into()), cx);
            }
        });
        let mut this = Self {
            client,
            input,
            listing: None,
            error: None,
            busy: false,
            scroll: ScrollHandle::new(),
            task: None,
            _events,
        };
        this.go(None, cx);
        this
    }

    pub(crate) fn input(&self) -> &Entity<TextInput> {
        &self.input
    }

    pub(crate) fn client(&self) -> &Client {
        &self.client
    }

    pub(crate) fn is_busy(&self) -> bool {
        self.busy
    }

    fn go(&mut self, path: Option<HostPath>, cx: &mut Context<Self>) {
        let listed = self.client.list_folders(path, cx);
        self.busy = true;
        self.task = Some(cx.spawn(async move |this, cx| {
            let listed = listed.await;
            this.update(cx, |this, cx| {
                this.busy = false;
                match listed {
                    Ok(listing) => this.show(listing, cx),
                    Err(error) => this.error = Some(error.to_string().into()),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn show(&mut self, listing: FolderListing, cx: &mut Context<Self>) {
        let path = listing.path.to_string();
        self.input.update(cx, |input, cx| input.set_text(path, cx));
        self.listing = Some(listing);
        self.error = None;
        self.scroll.set_offset(Default::default());
    }

    // Listing it first has the host resolve `~` and `..`.
    pub(crate) fn add(&mut self, cx: &mut Context<Self>) {
        let path = self.input.read(cx).value().trim().to_owned();
        if path.is_empty() || self.busy {
            return;
        }
        let client = self.client.clone();
        let listed = client.list_folders(Some(path.into()), cx);
        self.busy = true;
        self.task = Some(cx.spawn(async move |this, cx| {
            let added = async {
                let listing = listed.await?;
                let created = cx.update(|cx| client.create_project(listing.path, None, cx));
                created.await
            }
            .await;
            this.update(cx, |this, cx| {
                this.busy = false;
                match added {
                    Ok(_) => cx.emit(FolderPickerEvent::Added),
                    Err(error) => this.error = Some(error.to_string().into()),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn row(
        &self,
        id: ElementId,
        icon: IconName,
        label: impl Into<SharedString>,
        to: HostPath,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let hover = cx.theme().colors.hover;
        div()
            .id(id)
            .h(px(28.))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(8.))
            .rounded(px(6.))
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .on_click(cx.listener(move |this, _, _, cx| this.go(Some(to.clone()), cx)))
            .child(
                Icon::new(icon)
                    .icon_size(IconSize::Small)
                    .color(Color::Muted),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Text::new(label.into()).size(TextSize::Small).truncate(true)),
            )
    }
}

impl Render for FolderPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors.clone();
        let mut rows = Vec::new();
        if let Some(listing) = &self.listing {
            if let Some(parent) = &listing.parent {
                let row = self.row(
                    "folder-up".into(),
                    IconName::ArrowUp,
                    "..",
                    parent.clone(),
                    cx,
                );
                rows.push(row.into_any_element());
            }
            for (ix, name) in listing.folders.iter().enumerate() {
                let to = HostPath::from(join(listing.path.as_str(), name));
                let id = ElementId::NamedInteger("folder".into(), ix as u64);
                let row = self.row(id, IconName::Folder, name.clone(), to, cx);
                rows.push(row.into_any_element());
            }
        }
        let empty = self
            .listing
            .as_ref()
            .is_some_and(|listing| listing.folders.is_empty());

        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().min_w_0().child(self.input.clone()))
                    .when(self.busy, |this| this.child(Spinner::new())),
            )
            .children(
                self.error
                    .clone()
                    .map(|error| Text::new(error).size(TextSize::Small).color(Color::Danger)),
            )
            .child(
                div()
                    .h(LIST_HEIGHT)
                    .relative()
                    .border_1()
                    .border_color(colors.border)
                    .rounded(px(8.))
                    .child(
                        div()
                            .id("folder-list")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .p(px(4.))
                            .flex()
                            .flex_col()
                            .gap(px(1.))
                            .children(rows)
                            .when(empty, |this| {
                                this.child(
                                    div().p(px(8.)).child(
                                        Text::new("No folders")
                                            .size(TextSize::Small)
                                            .color(Color::Muted),
                                    ),
                                )
                            }),
                    )
                    .child(Scrollbar::vertical(&self.scroll)),
            )
    }
}

// The host's separator, which needn't be this device's.
fn join(path: &str, name: &str) -> String {
    let separator = if path.contains('\\') && !path.contains('/') {
        '\\'
    } else {
        '/'
    };
    if path.ends_with(['/', '\\']) {
        format!("{path}{name}")
    } else {
        format!("{path}{separator}{name}")
    }
}

#[cfg(test)]
mod tests {
    use super::join;

    #[test]
    fn joins_with_the_hosts_separator() {
        assert_eq!(join("/home/me", "code"), "/home/me/code");
        assert_eq!(join("/", "home"), "/home");
        assert_eq!(join("C:\\Users\\me", "code"), "C:\\Users\\me\\code");
        assert_eq!(join("C:\\", "Users"), "C:\\Users");
    }
}

#[cfg(test)]
mod picker_tests {
    use std::sync::Arc;

    use client::{ClientInfo, Connection, ConnectionStatus, HostSpec, Transport, TransportError};
    use futures::{FutureExt, future::BoxFuture};
    use gpui::{Entity, TestAppContext, VisualTestContext};
    use host::{Host, HostConfig};
    use identity::Identity;
    use settings::{DeviceSettings, SyncedSettings};
    use theme::Theme;

    use std::rc::Rc;

    use super::*;

    struct InProcessTransport(Arc<Host>);

    impl Transport for InProcessTransport {
        fn connect(&self) -> BoxFuture<'static, Result<Connection, TransportError>> {
            let host::Connection { tx, rx } = self.0.connect();
            futures::future::ready(Ok(Connection { tx, rx })).boxed()
        }
    }

    async fn picker(
        cx: &mut TestAppContext,
    ) -> (
        tempfile::TempDir,
        Client,
        Entity<FolderPicker>,
        &mut VisualTestContext,
    ) {
        cx.executor().allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let identity = Identity::load_or_create_in(dir.path()).unwrap();
        let spec = HostSpec {
            id: identity.id(),
            name: "Studio".into(),
            local: false,
        };
        let info = ClientInfo {
            device_id: identity.id(),
            name: "test".into(),
            version: "0.0.0".into(),
        };
        let config = HostConfig::new(identity, dir.path().join("host.db"));
        let host = Arc::new(Host::start(config).unwrap());
        let client = cx.update(|cx| {
            settings::init_in_memory(SyncedSettings::default(), DeviceSettings::default(), cx);
            cx.set_global(Theme::dark());
            ui::init(cx);
            client::init(cx).update(cx, |hosts, cx| {
                hosts.add(spec, InProcessTransport(host), info, cx)
            })
        });
        cx.condition(&client.status(), |status, _| {
            matches!(status, ConnectionStatus::Connected { .. })
        })
        .await;
        let (picker, cx) = cx.add_window_view({
            let client = client.clone();
            move |window, cx| FolderPicker::new(client, window, cx)
        });
        (dir, client, picker, cx)
    }

    #[gpui::test]
    async fn browses_and_adds_a_typed_path(cx: &mut TestAppContext) {
        let (dir, client, picker, cx) = picker(cx).await;
        cx.condition(&picker, |picker, _| picker.listing.is_some())
            .await;
        let projects = dir.path().join("projects");
        std::fs::create_dir_all(projects.join("kune")).unwrap();

        picker.update(cx, |picker, cx| {
            picker.go(Some(projects.as_path().into()), cx)
        });
        cx.condition(&picker, |picker, _| {
            picker
                .listing
                .as_ref()
                .is_some_and(|listing| listing.folders == ["kune"])
        })
        .await;
        let typed = picker.read_with(cx, |picker, cx| picker.input.read(cx).value().to_string());
        assert_eq!(typed, projects.to_string_lossy());

        let target = projects.join("kune").join("..").join("kune");
        picker.update(cx, |picker, cx| {
            picker.input.update(cx, |input, cx| {
                input.set_text(target.to_string_lossy().into_owned(), cx)
            });
            picker.add(cx);
        });
        let added = Rc::new(std::cell::Cell::new(false));
        cx.update(|_, cx| {
            let added = added.clone();
            cx.subscribe(&picker, move |_, event, _| match event {
                FolderPickerEvent::Added => added.set(true),
            })
            .detach();
        });
        let store = client.host_store();
        cx.condition(&store, |store, _| !store.projects().is_empty())
            .await;
        cx.run_until_parked();
        assert!(added.get());
        let root = store.read_with(cx, |store, _| store.projects()[0].root.clone());
        assert_eq!(root, projects.join("kune").as_path().into());

        picker.update(cx, |picker, cx| {
            picker
                .input
                .update(cx, |input, cx| input.set_text("nowhere", cx));
            picker.add(cx);
        });
        cx.condition(&picker, |picker, _| picker.error.is_some())
            .await;
    }
}
