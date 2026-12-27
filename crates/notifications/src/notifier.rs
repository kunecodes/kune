use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
    time::Duration,
};

use client::{Client, HostStore, HostStoreEvent, Hosts, ThreadRef};
use devices::Devices;
use gpui::{
    App, Context, Entity, EventEmitter, SharedString, Subscription, SystemNotification, Task,
    Window,
};
use platform::TaskbarBadge;
use protocol::{DeviceId, ThreadId, ThreadStatus};
use settings::{Settings, SyncedSettings};
use theme::Theme;
use ui::{Color, Toast, ToastId};
use workspace::Workspace;

use crate::{
    Sound,
    message::{Message, message},
    sound,
};

// A queued message starts the next turn right after one ends; the agent isn't done then.
const SETTLE: Duration = Duration::from_millis(600);
const TOAST_DURATION: Duration = Duration::from_secs(8);

type PlaySound = Rc<dyn Fn(Sound, &mut App)>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NotifierEvent {
    // The user clicked a notification: bring the window up, with the thread if it was about one.
    Activated(Option<ThreadRef>),
}

// Tells the user when a thread finishes, fails or needs them, on any host, and when a device
// asks to control this one: a sound, with a system notification while the window isn't active
// or a toast while it is. A thread the user is looking at says nothing. Also sets the dot on the
// taskbar icon.
pub struct Notifier {
    workspace: Entity<Workspace>,
    play: PlaySound,
    window_active: bool,
    // By host once its threads are known, so what's there at launch isn't news.
    statuses: HashMap<DeviceId, HashMap<ThreadId, ThreadStatus>>,
    settling: HashMap<ThreadRef, Task<()>>,
    shown: HashMap<ThreadRef, Option<ToastId>>,
    pairing: HashSet<DeviceId>,
    badge: TaskbarBadge,
    hosts: Vec<Subscription>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<NotifierEvent> for Notifier {}

impl Notifier {
    pub fn new(workspace: &Entity<Workspace>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::with_player(workspace, Rc::new(sound::play), window, cx)
    }

    fn with_player(
        workspace: &Entity<Workspace>,
        play: PlaySound,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut subscriptions = vec![
            cx.observe(&Hosts::global(cx), |this, _, cx| this.sync_hosts(cx)),
            cx.observe(workspace, |this, _, cx| this.clear_viewed(cx)),
            cx.observe_window_activation(window, |this, window, cx| {
                this.window_active = window.is_window_active();
                this.clear_viewed(cx);
            }),
            cx.observe_global::<Theme>(|this, cx| this.sync_badge(cx)),
        ];
        if let Some(devices) = Devices::try_global(cx) {
            subscriptions.push(cx.observe(&devices, |this, devices, cx| {
                let requests = (devices.read(cx).requests())
                    .map(|request| (request.device.id, request.device.name.clone()))
                    .collect();
                this.sync_pairing(requests, cx);
            }));
        }
        let this = cx.weak_entity();
        cx.on_system_notification_response(move |response, cx| {
            this.update(cx, |_, cx| {
                cx.emit(NotifierEvent::Activated(thread_of(&response.tag)))
            })
            .ok();
        });
        let mut this = Self {
            workspace: workspace.clone(),
            play,
            window_active: window.is_window_active(),
            statuses: HashMap::new(),
            settling: HashMap::new(),
            shown: HashMap::new(),
            pairing: HashSet::new(),
            badge: TaskbarBadge::new(window),
            hosts: Vec::new(),
            _subscriptions: subscriptions,
        };
        this.sync_hosts(cx);
        this
    }

    fn sync_hosts(&mut self, cx: &mut Context<Self>) {
        let clients: Vec<Client> = Hosts::global(cx).read(cx).clients().cloned().collect();
        let known: HashSet<DeviceId> = clients.iter().map(Client::host_id).collect();
        self.statuses.retain(|host, _| known.contains(host));
        self.settling
            .retain(|thread, _| known.contains(&thread.host));
        let gone: Vec<ThreadRef> = (self.shown.keys().copied())
            .filter(|thread| !known.contains(&thread.host))
            .collect();
        for thread in gone {
            self.clear(thread, cx);
        }
        self.hosts = (clients.iter())
            .map(|client| {
                let host = client.host_id();
                cx.subscribe(&client.host_store(), move |this, store, event, cx| {
                    this.on_host_event(host, &store, *event, cx);
                    this.sync_badge(cx);
                })
            })
            .collect();
        for client in &clients {
            let store = client.host_store();
            if store.read(cx).is_loaded() && !self.statuses.contains_key(&client.host_id()) {
                self.on_host_event(client.host_id(), &store, HostStoreEvent::Snapshot, cx);
            }
        }
        self.sync_badge(cx);
    }

    fn on_host_event(
        &mut self,
        host: DeviceId,
        store: &Entity<HostStore>,
        event: HostStoreEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            // Also after a reconnect, when threads may have got somewhere in between.
            HostStoreEvent::Snapshot => {
                let now: HashMap<ThreadId, ThreadStatus> = (store.read(cx).all_threads().iter())
                    .map(|thread| (thread.id, thread.status))
                    .collect();
                let Some(before) = self.statuses.insert(host, now.clone()) else {
                    return;
                };
                for (thread, old) in before {
                    let thread_ref = ThreadRef { host, thread };
                    match now.get(&thread) {
                        Some(new) => self.status_changed(thread_ref, old, *new, cx),
                        None => self.clear(thread_ref, cx),
                    }
                }
            }
            HostStoreEvent::ThreadCreated(thread) | HostStoreEvent::ThreadUpdated(thread) => {
                let Some((status, archived)) =
                    (store.read(cx).thread(thread)).map(|thread| (thread.status, thread.archived))
                else {
                    return;
                };
                let Some(statuses) = self.statuses.get_mut(&host) else {
                    return;
                };
                let thread_ref = ThreadRef { host, thread };
                if let Some(old) = statuses.insert(thread, status) {
                    self.status_changed(thread_ref, old, status, cx);
                }
                if archived {
                    self.clear(thread_ref, cx);
                }
            }
            HostStoreEvent::ThreadRemoved(thread) => {
                if let Some(statuses) = self.statuses.get_mut(&host) {
                    statuses.remove(&thread);
                }
                self.clear(ThreadRef { host, thread }, cx);
            }
            HostStoreEvent::ProjectAdded(_)
            | HostStoreEvent::ProjectUpdated(_)
            | HostStoreEvent::ProjectRemoved(_)
            | HostStoreEvent::HarnessUpdated => {}
        }
    }

    fn status_changed(
        &mut self,
        thread: ThreadRef,
        old: ThreadStatus,
        new: ThreadStatus,
        cx: &mut Context<Self>,
    ) {
        if old == new {
            return;
        }
        self.clear(thread, cx);
        let worked = matches!(old, ThreadStatus::Running | ThreadStatus::AwaitingApproval);
        let settle = match new {
            ThreadStatus::AwaitingApproval => Duration::ZERO,
            ThreadStatus::Idle | ThreadStatus::Errored if worked => SETTLE,
            _ => return,
        };
        let Some(client) = Client::for_host(thread.host, cx) else {
            return;
        };
        let task = cx.spawn(async move |this, cx| {
            if !settle.is_zero() {
                cx.background_executor().timer(settle).await;
            }
            // Before loading the thread, which can be a lot over the relay.
            let wanted = this.read_with(cx, |this, cx| this.wants(thread, new, cx));
            if !wanted.unwrap_or(false) {
                return;
            }
            let loading = cx.update(|cx| client.load_thread(thread.thread, cx));
            let store = loading.await.ok();
            this.update(cx, |this, cx| {
                if !this.wants(thread, new, cx) {
                    return;
                }
                let message = message(new, store.as_ref().map(|store| store.read(cx)));
                if let Some(message) = message {
                    this.notify_thread(thread, message, cx);
                }
            })
            .ok();
        });
        self.settling.insert(thread, task);
    }

    // A change of status drops the task that asks this, so the status still holds.
    fn wants(&self, thread: ThreadRef, status: ThreadStatus, cx: &App) -> bool {
        if !enabled(cx.settings(), status) || self.is_viewed(thread, cx) {
            return false;
        }
        Client::for_host(thread.host, cx).is_some_and(|client| {
            let store = client.host_store().read(cx);
            store.thread(thread.thread).is_some_and(|thread| {
                // An agent's own threads report to it; only what they ask the user comes here.
                let reports = thread.parent.is_some() && status != ThreadStatus::AwaitingApproval;
                !thread.archived && !thread.muted && !reports
            })
        })
    }

    // On screen: its tab, or its parent's while it asks something, since that shows there.
    fn is_viewed(&self, thread: ThreadRef, cx: &App) -> bool {
        if !self.window_active {
            return false;
        }
        let Some(active) = self.workspace.read(cx).active_thread(cx) else {
            return false;
        };
        let parent = || {
            let client = Client::for_host(thread.host, cx)?;
            let store = client.host_store().read(cx);
            let thread = store.thread(thread.thread)?;
            (thread.status == ThreadStatus::AwaitingApproval).then_some(thread.parent)?
        };
        active == thread
            || (active.host == thread.host
                && parent().is_some_and(|parent| parent == active.thread))
    }

    fn notify_thread(&mut self, thread: ThreadRef, message: Message, cx: &mut Context<Self>) {
        let Some(client) = Client::for_host(thread.host, cx) else {
            return;
        };
        let Some(title) =
            (client.host_store().read(cx).thread(thread.thread)).map(|thread| thread.title.clone())
        else {
            return;
        };
        let title = match client.is_local() {
            true => title,
            false => format!("{title} · {}", client.host().name),
        };
        self.play(message.sound, cx);
        if self.window_active {
            let this = cx.weak_entity();
            let toast = Toast::new(message.toast_kind(), title)
                .description(message.body)
                .duration(TOAST_DURATION)
                .action("Open", move |_, cx| {
                    this.update(cx, |_, cx| cx.emit(NotifierEvent::Activated(Some(thread))))
                        .ok();
                })
                .show(cx);
            self.shown.insert(thread, Some(toast));
        } else if self.show_system(thread_tag(thread), title, message.body, cx) {
            self.shown.insert(thread, None);
        }
    }

    fn sync_pairing(&mut self, requests: Vec<(DeviceId, String)>, cx: &mut Context<Self>) {
        let asking: HashSet<DeviceId> = requests.iter().map(|(device, _)| *device).collect();
        for device in self.pairing.difference(&asking) {
            cx.dismiss_system_notification(&pairing_tag(*device))
                .detach();
        }
        for (device, name) in requests {
            if self.pairing.contains(&device) {
                continue;
            }
            self.play(Sound::Pairing, cx);
            // The dialog that approves it is up in the window already.
            if !self.window_active {
                let title = format!("{name} wants to control this device");
                let body = "Open Kune to approve or deny it".to_owned();
                self.show_system(pairing_tag(device), title, body, cx);
            }
        }
        self.pairing = asking;
    }

    fn play(&self, sound: Sound, cx: &mut App) {
        if cx.settings().notification_sounds {
            (self.play)(sound, cx);
        }
    }

    fn show_system(&self, tag: String, title: String, body: String, cx: &App) -> bool {
        let on = cx.settings().desktop_notifications;
        if on {
            cx.show_system_notification(SystemNotification {
                tag: tag.into(),
                title: title.into(),
                body: body.into(),
                actions: Vec::new(),
            });
        }
        on
    }

    fn clear(&mut self, thread: ThreadRef, cx: &mut Context<Self>) {
        self.settling.remove(&thread);
        match self.shown.remove(&thread) {
            Some(Some(toast)) => toast.dismiss(cx),
            Some(None) => cx.dismiss_system_notification(&thread_tag(thread)).detach(),
            None => {}
        }
    }

    // The thread on screen counts as read, also when its agent gets done just then.
    fn mark_viewed(&self, cx: &mut Context<Self>) {
        if !self.window_active {
            return;
        }
        let Some(viewed) = self.workspace.read(cx).active_thread(cx) else {
            return;
        };
        let Some(client) = Client::for_host(viewed.host, cx) else {
            return;
        };
        let unread = (client.host_store().read(cx))
            .thread(viewed.thread)
            .is_some_and(|thread| thread.unread);
        if !unread {
            return;
        }
        let marked = client.mark_thread(viewed.thread, false, cx);
        cx.spawn(async move |_, _| {
            if let Err(err) = marked.await {
                tracing::warn!(thread = %viewed, "couldn't mark the thread as read: {err}");
            }
        })
        .detach();
    }

    fn sync_badge(&mut self, cx: &mut Context<Self>) {
        let color = self.has_unseen(cx).then(|| Color::Info.hsla(cx));
        self.badge.set(color);
    }

    // Whether a thread that isn't on screen is unread or waits for the user.
    fn has_unseen(&self, cx: &App) -> bool {
        Hosts::global(cx).read(cx).clients().any(|client| {
            let host = client.host_id();
            (client.host_store().read(cx).all_threads().iter()).any(|thread| {
                let unseen = match thread.status {
                    ThreadStatus::AwaitingApproval => true,
                    // An agent's own threads report to it.
                    _ => thread.unread && thread.parent.is_none(),
                };
                let id = ThreadRef {
                    host,
                    thread: thread.id,
                };
                unseen && !thread.archived && !thread.muted && !self.is_viewed(id, cx)
            })
        })
    }

    fn clear_viewed(&mut self, cx: &mut Context<Self>) {
        self.mark_viewed(cx);
        self.sync_badge(cx);
        let viewed: Vec<ThreadRef> = (self.shown.keys().copied())
            .filter(|thread| self.is_viewed(*thread, cx))
            .collect();
        for thread in viewed {
            self.clear(thread, cx);
        }
        if self.window_active {
            for device in &self.pairing {
                cx.dismiss_system_notification(&pairing_tag(*device))
                    .detach();
            }
        }
    }
}

fn enabled(settings: &SyncedSettings, status: ThreadStatus) -> bool {
    match status {
        ThreadStatus::Idle => settings.notify_finished,
        ThreadStatus::AwaitingApproval => settings.notify_needs_you,
        ThreadStatus::Errored => settings.notify_failed,
        ThreadStatus::Running | ThreadStatus::Unknown => false,
    }
}

fn thread_tag(thread: ThreadRef) -> String {
    format!("thread/{thread}")
}

fn pairing_tag(device: DeviceId) -> String {
    format!("pairing/{device}")
}

fn thread_of(tag: &SharedString) -> Option<ThreadRef> {
    tag.strip_prefix("thread/")?.parse().ok()
}

#[cfg(test)]
mod tests;
