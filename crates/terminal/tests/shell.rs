use std::{sync::Arc, time::Duration};

use client::{
    Client, ClientInfo, Connection, ConnectionStatus, HostInfo, Transport, TransportError,
};
use futures::{FutureExt, future::BoxFuture};
use gpui::{AppContext, Entity, Focusable, Modifiers, TestAppContext, VisualTestContext, px, size};
use host::{Host, HostConfig};
use identity::Identity;
use settings::{DeviceSettings, SyncedSettings};
use tempfile::TempDir;
use terminal::{TerminalView, TerminalViewEvent};
use theme::Theme;

struct InProcess(Arc<Host>);

impl Transport for InProcess {
    fn connect(&self) -> BoxFuture<'static, Result<Connection, TransportError>> {
        let host::Connection { tx, rx } = self.0.connect();
        futures::future::ready(Ok(Connection { tx, rx })).boxed()
    }
}

struct Setup {
    _dir: TempDir,
    _host: Arc<Host>,
}

async fn setup(cx: &mut TestAppContext) -> Setup {
    // The shell answers from its own threads.
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let identity = Identity::load_or_create_in(dir.path()).unwrap();
    let info = ClientInfo {
        device_id: identity.id(),
        name: "test".into(),
        version: "0.0.0".into(),
    };
    let host_info = HostInfo {
        id: identity.id(),
        name: "test host".into(),
        local: true,
    };
    let config = HostConfig::new(identity, dir.path().join("host.db"));
    let host = Arc::new(Host::start(config).unwrap());
    cx.update(|cx| {
        cx.set_global(SyncedSettings::default());
        cx.set_global(DeviceSettings::default());
        cx.set_global(Theme::dark());
        ui::init(cx);
        keymap::init(cx);
        terminal::init(cx);
        client::init(host_info, InProcess(host.clone()), info, cx);
    });
    let status = cx.update(|cx| Client::local(cx).status());
    cx.condition(&status, |status, _| {
        matches!(status, ConnectionStatus::Connected { .. })
    })
    .await;
    Setup {
        _dir: dir,
        _host: host,
    }
}

fn open(cx: &mut TestAppContext) -> (Entity<TerminalView>, &mut VisualTestContext) {
    let (view, cx) = cx
        .add_window_view(|window, cx| TerminalView::new(Client::local(cx), None, None, window, cx));
    cx.simulate_resize(size(px(800.), px(400.)));
    cx.update(|window, cx| {
        window.activate_window();
        window.focus(&view.focus_handle(cx), cx);
    });
    cx.run_until_parked();
    (view, cx)
}

// Copies the whole terminal the way a user would, until it shows what's `wanted`.
async fn wait_for(wanted: &str, cx: &mut VisualTestContext) -> String {
    let mut text = String::new();
    for _ in 0..300 {
        cx.background_executor
            .timer(Duration::from_millis(50))
            .await;
        cx.run_until_parked();
        let at = gpui::point(px(12.), px(12.));
        cx.simulate_mouse_down(at, gpui::MouseButton::Left, Modifiers::none());
        let end = gpui::point(px(799.), px(399.));
        cx.simulate_mouse_move(end, gpui::MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(end, gpui::MouseButton::Left, Modifiers::none());
        cx.simulate_keystrokes("ctrl-shift-c");
        text = (cx.read_from_clipboard().and_then(|item| item.text())).unwrap_or_default();
        if text.contains(wanted) {
            return text;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("never showed {wanted:?}, only:\n{text}");
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
async fn types_into_a_shell_and_ends_with_it(cx: &mut TestAppContext) {
    let _setup = setup(cx).await;
    let (view, cx) = open(cx);
    let ended = cx.update(|_, cx| {
        cx.new(|cx| {
            cx.subscribe(&view, |ended: &mut bool, _, event, _| {
                *ended |= matches!(event, TerminalViewEvent::Exited);
            })
            .detach();
            false
        })
    });

    // Its answer only shows if it ran, and has none of the text that was typed.
    cx.simulate_input("echo $((40+2))x");
    cx.simulate_keystrokes("enter");
    let wanted = if cfg!(windows) { "42\nx" } else { "42x" };
    wait_for(wanted, cx).await;

    // A line that's only output, so the URL starts it.
    cx.simulate_input("clear; echo ('https:' + '//kune.codes')");
    cx.simulate_keystrokes("enter");
    if cfg!(windows) {
        wait_for("https://kune.codes", cx).await;
        for row in 0..4 {
            let at = gpui::point(px(40.), px(20. + 18. * row as f32));
            cx.simulate_click(at, Modifiers::control());
        }
        assert_eq!(cx.opened_url().as_deref(), Some("https://kune.codes"));
    }

    cx.simulate_input("exit");
    cx.simulate_keystrokes("enter");
    for _ in 0..300 {
        cx.background_executor
            .timer(Duration::from_millis(50))
            .await;
        cx.run_until_parked();
        if ended.read_with(cx, |ended, _| *ended) {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("the shell never ended");
}
