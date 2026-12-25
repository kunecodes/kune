use std::{
    cell::RefCell,
    io,
    sync::{Arc, Mutex},
};

use client::{ClientInfo, Connection, HostInfo, Transport, TransportError};
use futures::{FutureExt, future::BoxFuture};
use gpui::{AppContext, SystemNotificationResponse, TestAppContext, VisualTestContext};
use protocol::{
    Approval, ApprovalId, ClientMessage, HarnessId, HostEvent, HostMessage, HostState, Item,
    ItemKind, Project, ProjectId, ProtocolVersion, Question, SessionId, Stream, Thread,
    ThreadState, Timestamp, TurnId,
};
use settings::DeviceSettings;
use tokio::sync::mpsc;

use super::*;

struct FakeTransport(Arc<Mutex<Option<Connection>>>);

impl Transport for FakeTransport {
    fn connect(&self) -> BoxFuture<'static, Result<Connection, TransportError>> {
        let next = self.0.lock().unwrap().take();
        async move { next.ok_or_else(|| io::Error::other("offline").into()) }.boxed()
    }
}

struct Setup {
    notifier: Entity<Notifier>,
    workspace: Entity<Workspace>,
    sounds: Rc<RefCell<Vec<Sound>>>,
    activated: Rc<RefCell<Vec<NotifierEvent>>>,
    host: DeviceId,
    tx: mpsc::Sender<HostMessage>,
    rx: mpsc::Receiver<ClientMessage>,
    threads: Vec<Thread>,
    states: HashMap<ThreadId, ThreadState>,
}

// Two threads at work, the second started by the first's agent.
const FIRST: usize = 0;
const CHILD: usize = 1;

impl Setup {
    fn thread(&self, ix: usize) -> ThreadRef {
        ThreadRef {
            host: self.host,
            thread: self.threads[ix].id,
        }
    }

    fn set_status(&mut self, ix: usize, status: ThreadStatus, cx: &mut VisualTestContext) {
        self.threads[ix].status = status;
        let event = HostEvent::ThreadUpdated(self.threads[ix].clone());
        self.tx.try_send(HostMessage::HostEvent { event }).unwrap();
        self.serve(cx);
    }

    // Answers the thread subscriptions that came in.
    fn serve(&mut self, cx: &mut VisualTestContext) {
        cx.run_until_parked();
        while let Ok(message) = self.rx.try_recv() {
            if let ClientMessage::Subscribe {
                stream: Stream::Thread { thread_id },
                ..
            } = message
            {
                let state = self.states[&thread_id].clone();
                self.tx
                    .try_send(HostMessage::ThreadSnapshot { thread_id, state })
                    .unwrap();
            }
        }
        cx.run_until_parked();
    }

    fn settle(&mut self, cx: &mut VisualTestContext) {
        cx.executor().advance_clock(SETTLE);
        self.serve(cx);
    }

    fn ask(&mut self, ix: usize, questions: Vec<Question>) {
        let state = self.states.get_mut(&self.threads[ix].id).unwrap();
        state.pending_approvals = vec![Approval {
            id: ApprovalId::generate(),
            session_id: SessionId::generate(),
            item_id: None,
            title: "Bash: cargo test".into(),
            detail: None,
            requested_at: Timestamp(0),
            questions,
            secret: None,
            action: None,
            reason: None,
            once: false,
        }];
    }

    fn open(&mut self, ix: usize, cx: &mut VisualTestContext) {
        let thread = self.thread(ix);
        self.workspace.update_in(cx, |workspace, window, cx| {
            workspace.open_thread(thread, false, window, cx)
        });
        self.serve(cx);
    }

    fn take_sounds(&self) -> Vec<Sound> {
        self.sounds.take()
    }

    fn toasts(&self, cx: &mut VisualTestContext) -> usize {
        self.notifier.read_with(cx, |notifier, cx| {
            (notifier.shown.values().flatten())
                .filter(|toast| toast.is_open(cx))
                .count()
        })
    }
}

fn setup(cx: &mut TestAppContext) -> (Setup, &mut VisualTestContext) {
    setup_with(SyncedSettings::default(), cx)
}

fn setup_with(
    settings: SyncedSettings,
    cx: &mut TestAppContext,
) -> (Setup, &mut VisualTestContext) {
    let project = Project {
        id: ProjectId::generate(),
        name: "kune".into(),
        root: "/repos/kune".into(),
        created_at: Timestamp(0),
        custom_icon: false,
        secrets: Vec::new(),
    };
    let first = Thread {
        id: ThreadId::generate(),
        project_id: project.id,
        title: "Fix the login".into(),
        harness: HarnessId::CLAUDE_CODE,
        worktree: None,
        status: ThreadStatus::Running,
        archived: false,
        pinned_at: None,
        parent: None,
        unread: false,
        muted: false,
        forked_from: None,
        hidden: None,
        config: Default::default(),
        created_at: Timestamp(0),
        updated_at: Timestamp(0),
    };
    let child = Thread {
        id: ThreadId::generate(),
        title: "Review it".into(),
        parent: Some(first.id),
        ..first.clone()
    };
    let threads = vec![first, child];
    let states = (threads.iter())
        .map(|thread| {
            let answer = ItemKind::AssistantMessage {
                text: "The **login** works.\n\nMore.".into(),
            };
            let mut state = ThreadState::new(thread.id);
            state.items = vec![Item::new(
                SessionId::generate(),
                Some(TurnId::generate()),
                protocol::ItemStatus::Completed,
                answer,
            )];
            (thread.id, state)
        })
        .collect();

    let host = DeviceId::generate();
    let (client_tx, rx) = mpsc::channel(64);
    let (tx, client_rx) = mpsc::channel(64);
    tx.try_send(HostMessage::Welcome {
        version: ProtocolVersion::CURRENT,
        host_id: host,
        host_name: "PC A".into(),
        host_version: "0.0.0".into(),
    })
    .unwrap();
    tx.try_send(HostMessage::HostSnapshot {
        state: HostState {
            projects: vec![project],
            threads: threads.clone(),
            harnesses: vec![],
        },
    })
    .unwrap();
    let connection = Connection {
        tx: client_tx,
        rx: client_rx,
    };
    cx.update(|cx| {
        cx.set_app_identity("codes.kune.test", "Kune");
        settings::init_in_memory(settings, DeviceSettings::default(), cx);
        cx.set_global(theme::Theme::dark());
        ui::init(cx);
        let info = HostInfo {
            id: host,
            name: "PC A".into(),
            local: true,
        };
        let client = ClientInfo {
            device_id: DeviceId::generate(),
            name: "test".into(),
            version: "0.0.0".into(),
        };
        let transport = FakeTransport(Arc::new(Mutex::new(Some(connection))));
        client::init(info, transport, client, cx);
    });
    let cx = cx.add_empty_window();
    cx.update(|window, _| window.activate_window());
    let workspace = cx.update(Workspace::init);
    let sounds = Rc::new(RefCell::new(Vec::new()));
    let activated = Rc::new(RefCell::new(Vec::new()));
    let notifier = cx.update(|window, cx| {
        let played = sounds.clone();
        let play = Rc::new(move |sound, _: &mut App| played.borrow_mut().push(sound));
        let notifier = cx.new(|cx| Notifier::with_player(&workspace, play, window, cx));
        let activated = activated.clone();
        cx.subscribe(&notifier, move |_, event, _| {
            activated.borrow_mut().push(*event)
        })
        .detach();
        notifier
    });
    let mut setup = Setup {
        notifier,
        workspace,
        sounds,
        activated,
        host,
        tx,
        rx,
        threads,
        states,
    };
    setup.serve(cx);
    (setup, cx)
}

#[gpui::test]
fn a_finished_thread_notifies_the_system_in_the_background(cx: &mut TestAppContext) {
    let (mut setup, cx) = setup(cx);
    cx.deactivate_window();
    assert!(setup.take_sounds().is_empty(), "what's there at launch");

    setup.set_status(FIRST, ThreadStatus::Idle, cx);
    assert!(setup.take_sounds().is_empty(), "not settled yet");
    setup.settle(cx);
    assert_eq!(setup.take_sounds(), [Sound::Done]);
    assert_eq!(setup.toasts(cx), 0);
    let shown = cx.delivered_system_notifications();
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].title, "Fix the login");
    assert_eq!(shown[0].body, "Finished: The login works.");

    cx.simulate_system_notification_response(SystemNotificationResponse {
        tag: shown[0].tag.clone(),
        action_id: None,
    });
    cx.run_until_parked();
    let thread = setup.thread(FIRST);
    assert_eq!(
        setup.activated.take(),
        [NotifierEvent::Activated(Some(thread))]
    );

    setup.set_status(FIRST, ThreadStatus::Running, cx);
    assert!(cx.delivered_system_notifications().is_empty());
}

#[gpui::test]
fn the_active_window_gets_a_toast_unless_the_thread_is_on_screen(cx: &mut TestAppContext) {
    let (mut setup, cx) = setup(cx);
    setup.set_status(FIRST, ThreadStatus::Idle, cx);
    setup.settle(cx);
    assert_eq!(setup.take_sounds(), [Sound::Done]);
    assert_eq!(setup.toasts(cx), 1);
    assert!(cx.shown_system_notifications().is_empty());

    setup.open(FIRST, cx);
    assert_eq!(setup.toasts(cx), 0, "seen");
    setup.set_status(FIRST, ThreadStatus::Running, cx);
    setup.set_status(FIRST, ThreadStatus::Errored, cx);
    setup.settle(cx);
    assert!(setup.take_sounds().is_empty());

    cx.deactivate_window();
    setup.set_status(FIRST, ThreadStatus::Running, cx);
    setup.set_status(FIRST, ThreadStatus::Errored, cx);
    setup.settle(cx);
    assert_eq!(setup.take_sounds(), [Sound::Failed]);
    assert_eq!(cx.delivered_system_notifications().len(), 1);
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    assert!(cx.delivered_system_notifications().is_empty(), "seen");
}

#[gpui::test]
fn stopped_and_continued_turns_say_nothing(cx: &mut TestAppContext) {
    let (mut setup, cx) = setup(cx);
    setup.set_status(FIRST, ThreadStatus::Idle, cx);
    cx.executor().advance_clock(SETTLE / 2);
    setup.set_status(FIRST, ThreadStatus::Running, cx);
    setup.settle(cx);
    assert!(setup.take_sounds().is_empty(), "a queued message went");

    let state = setup.states.get_mut(&setup.threads[FIRST].id).unwrap();
    let turn = state.items[0].turn_id.unwrap();
    state.interrupted_turns.insert(turn);
    setup.set_status(FIRST, ThreadStatus::Idle, cx);
    setup.settle(cx);
    assert!(setup.take_sounds().is_empty(), "stopped");

    let state = setup.states.get_mut(&setup.threads[FIRST].id).unwrap();
    state.interrupted_turns = [TurnId::generate()].into();
    setup.set_status(FIRST, ThreadStatus::Running, cx);
    setup.set_status(FIRST, ThreadStatus::Idle, cx);
    setup.settle(cx);
    assert!(setup.take_sounds().is_empty(), "taken back");
}

#[gpui::test]
fn asks_notify_at_once_and_go_once_answered(cx: &mut TestAppContext) {
    let (mut setup, cx) = setup(cx);
    cx.deactivate_window();
    setup.ask(FIRST, Vec::new());
    setup.set_status(FIRST, ThreadStatus::AwaitingApproval, cx);
    assert_eq!(setup.take_sounds(), [Sound::Approval]);
    let shown = cx.delivered_system_notifications();
    assert_eq!(shown[0].body, "Needs your approval: Bash: cargo test");
    setup.set_status(FIRST, ThreadStatus::Running, cx);
    assert!(cx.delivered_system_notifications().is_empty());

    let question = Question {
        question: "Which database?".into(),
        header: None,
        options: Vec::new(),
        multi_select: false,
    };
    setup.ask(FIRST, vec![question]);
    setup.set_status(FIRST, ThreadStatus::AwaitingApproval, cx);
    assert_eq!(setup.take_sounds(), [Sound::Question]);
    let shown = cx.delivered_system_notifications();
    assert_eq!(shown[0].body, "Has a question: Which database?");
}

#[gpui::test]
fn an_agents_own_threads_only_notify_to_ask(cx: &mut TestAppContext) {
    let (mut setup, cx) = setup(cx);
    setup.set_status(CHILD, ThreadStatus::Idle, cx);
    setup.settle(cx);
    assert!(setup.take_sounds().is_empty());

    setup.ask(CHILD, Vec::new());
    setup.set_status(CHILD, ThreadStatus::AwaitingApproval, cx);
    assert_eq!(setup.take_sounds(), [Sound::Approval]);
    assert_eq!(setup.toasts(cx), 1);
    setup.open(FIRST, cx);
    assert_eq!(setup.toasts(cx), 0, "its parent shows the approval");
}

#[gpui::test]
fn settings_turn_each_part_off(cx: &mut TestAppContext) {
    let settings = SyncedSettings {
        notification_sounds: false,
        notify_failed: false,
        ..SyncedSettings::default()
    };
    let (mut setup, cx) = setup_with(settings, cx);
    cx.deactivate_window();
    setup.set_status(FIRST, ThreadStatus::Errored, cx);
    setup.settle(cx);
    assert!(cx.delivered_system_notifications().is_empty());

    setup.set_status(FIRST, ThreadStatus::Running, cx);
    setup.set_status(FIRST, ThreadStatus::Idle, cx);
    setup.settle(cx);
    assert_eq!(cx.delivered_system_notifications().len(), 1);
    assert!(setup.take_sounds().is_empty());

    cx.update(|_, cx| cx.update_settings(|settings| settings.desktop_notifications = false));
    setup.set_status(FIRST, ThreadStatus::Running, cx);
    setup.set_status(FIRST, ThreadStatus::Idle, cx);
    setup.settle(cx);
    assert!(cx.delivered_system_notifications().is_empty());
}

#[gpui::test]
fn a_device_asking_to_pair_notifies_once(cx: &mut TestAppContext) {
    let (setup, cx) = setup(cx);
    let device = DeviceId::generate();
    let sync = |requests: &[(DeviceId, String)], cx: &mut VisualTestContext| {
        let requests = requests.to_vec();
        (setup.notifier).update(cx, |notifier, cx| notifier.sync_pairing(requests, cx));
        cx.run_until_parked();
    };
    let request = [(device, "Laptop".to_owned())];
    sync(&request, cx);
    assert_eq!(setup.take_sounds(), [Sound::Pairing]);
    let shown = cx.shown_system_notifications();
    assert!(shown.is_empty(), "the dialog is up");
    sync(&[], cx);

    cx.deactivate_window();
    sync(&request, cx);
    sync(&request, cx);
    assert_eq!(setup.take_sounds(), [Sound::Pairing]);
    let shown = cx.delivered_system_notifications();
    assert_eq!(shown[0].title, "Laptop wants to control this device");
    assert_eq!(thread_of(&shown[0].tag), None);
    sync(&[], cx);
    assert!(cx.delivered_system_notifications().is_empty());
}
