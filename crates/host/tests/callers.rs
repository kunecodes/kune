mod common;

use common::*;
use host::{Caller, FakeHarness};
use protocol::{Command, DeviceId, ErrorCode, HarnessId};

#[tokio::test]
async fn a_remote_device_can_work_but_not_sign_harnesses_in() {
    let (_dir, host) = start_with(|config| config.harness(FakeHarness::new()));
    let caller = Caller::Remote {
        device_id: DeviceId::generate(),
    };
    let mut remote = Client::connect_as(&host, caller).await;
    let (_root, thread) = fake_thread(&mut remote).await;
    remote.send_message(thread.id, "hi").await.unwrap();

    let error = remote
        .ok(Command::SignIn {
            harness: HarnessId::CLAUDE_CODE,
        })
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::Forbidden);

    // The same command from this device gets past the policy, to the harness.
    let mut local = Client::connect(&host).await;
    let error = local
        .ok(Command::SignIn {
            harness: HarnessId::CLAUDE_CODE,
        })
        .await
        .unwrap_err();
    assert_ne!(error.code, ErrorCode::Forbidden);
    host.shutdown().await;
}
