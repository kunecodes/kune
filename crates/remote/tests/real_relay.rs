// The scenarios the fake relay passes, against the real one (`server/test/relay-fixture.ts`),
// so the fake can't drift from it. Needs `bun` and the server's TEST_DATABASE_URL; runs only
// with KUNE_RELAY_TEST=1.

mod common;

use std::{path::Path, process::Stdio};

use common::{Device, Relay, scenarios};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::Mutex,
};
use uuid::Uuid;

struct RealRelay {
    url: String,
    run: Uuid,
    io: Mutex<(ChildStdin, Lines<BufReader<ChildStdout>>)>,
    _child: Child,
}

impl RealRelay {
    async fn start() -> Self {
        let server = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../server");
        let mut child = Command::new("bun")
            .arg("test/relay-fixture.ts")
            .current_dir(server)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("bun runs the relay fixture");
        let stdin = child.stdin.take().unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let first: Value =
            serde_json::from_str(&lines.next_line().await.unwrap().expect("the fixture's url"))
                .unwrap();
        Self {
            url: first["url"].as_str().unwrap().into(),
            run: Uuid::now_v7(),
            io: Mutex::new((stdin, lines)),
            _child: child,
        }
    }
}

impl Relay for RealRelay {
    fn url(&self) -> String {
        self.url.clone()
    }

    async fn add_device(&self, account: &str, device: &Device) -> (Uuid, String) {
        let request = json!({
            "email": format!("{account}-{}@example.com", self.run),
            "id": device.id.to_string(),
            "key": device.key.to_string(),
        });
        let mut io = self.io.lock().await;
        io.0.write_all(format!("{request}\n").as_bytes())
            .await
            .unwrap();
        let reply: Value =
            serde_json::from_str(&io.1.next_line().await.unwrap().expect("a reply")).unwrap();
        (
            reply["account"].as_str().unwrap().parse().unwrap(),
            reply["token"].as_str().unwrap().into(),
        )
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_real_relay_behaves_like_the_fake() {
    if std::env::var_os("KUNE_RELAY_TEST").is_none() {
        eprintln!("skipped: set KUNE_RELAY_TEST=1 to run against the real relay");
        return;
    }
    let relay = RealRelay::start().await;
    scenarios::directory_and_presence(&relay).await;
    scenarios::messages_cross_both_ways(&relay).await;
    scenarios::pairing_shows_one_code_on_both_screens(&relay).await;
    scenarios::refusals_say_why(&relay).await;
    scenarios::unreachable_devices(&relay).await;
    scenarios::a_controller_must_hold_its_directory_key(&relay).await;
    scenarios::a_welcome_from_another_device_ends_the_connection(&relay).await;
}
