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
    let mut local = Client::connect(&host).await;
    let (_root, thread) = fake_thread(&mut remote).await;
    remote.send_message(thread.id, "hi").await.unwrap();

    let harness = HarnessId::CLAUDE_CODE;
    for command in [
        Command::SignIn {
            harness: harness.clone(),
        },
        Command::SubmitSignInCode {
            harness: harness.clone(),
            code: "abc#def".into(),
        },
        Command::CancelSignIn { harness },
    ] {
        let refused = remote.ok(command.clone()).await.unwrap_err();
        assert_eq!(refused.code, ErrorCode::Forbidden, "{command:?}");
        // From this device it gets past the policy, to the harness.
        if let Err(error) = local.ok(command.clone()).await {
            assert_ne!(error.code, ErrorCode::Forbidden, "{command:?}");
        }
    }
    host.shutdown().await;
}
