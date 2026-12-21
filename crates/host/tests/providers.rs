mod common;

use std::time::Duration;

use common::*;
use host::{FakeHarness, Host};
use protocol::{
    Command, ErrorCode, HarnessActivity, HarnessId, HarnessInfo, HostEvent, HostState, Timestamp,
    UsageForecast, UsageLimit,
};
use tempfile::TempDir;

fn start_fake() -> (TempDir, Host) {
    start_with(|config| config.harness(FakeHarness::new()))
}

fn fake(state: &HostState) -> &HarnessInfo {
    let id = FakeHarness::id();
    state.harnesses.iter().find(|h| h.id == id).unwrap()
}

// Needs a host subscription.
async fn harness_until(client: &mut Client, done: impl Fn(&HarnessInfo) -> bool) -> HarnessInfo {
    loop {
        if let HostEvent::HarnessUpdated(info) = client.event().await
            && info.id == FakeHarness::id()
            && done(&info)
        {
            return info;
        }
    }
}

fn idle(info: &HarnessInfo) -> bool {
    info.status.activity.is_none()
}

fn signing_in_page(info: &HarnessInfo) -> bool {
    matches!(
        &info.status.activity,
        Some(HarnessActivity::SigningIn { url: Some(_), .. })
    )
}

fn sign_in() -> Command {
    Command::SignIn {
        harness: FakeHarness::id(),
    }
}

fn submit(code: &str) -> Command {
    Command::SubmitSignInCode {
        harness: FakeHarness::id(),
        code: code.into(),
    }
}

#[tokio::test]
async fn refreshing_reports_the_account_and_the_latest_version() {
    let (_dir, host) = start_fake();
    let mut client = Client::connect(&host).await;
    let state = client.subscribe().await;
    assert!(!fake(&state).status.checked);

    client
        .ok(Command::RefreshHarnesses { harness: None })
        .await
        .unwrap();
    let checking = harness_until(&mut client, |_| true).await;
    assert_eq!(checking.status.activity, Some(HarnessActivity::Checking));
    let checked = harness_until(&mut client, idle).await;
    assert!(checked.status.checked);
    assert_eq!(checked.status.error, None);
    let account = checked.status.account.clone().unwrap();
    assert!(account.signed_in);
    assert_eq!(account.email.as_deref(), Some(FakeHarness::EMAIL));
    assert_eq!(account.plan.as_deref(), Some(FakeHarness::PLAN));
    assert_eq!(
        checked.status.latest_version.as_deref(),
        Some(FakeHarness::LATEST_VERSION)
    );
    assert_eq!(
        checked.update_available(),
        Some(FakeHarness::LATEST_VERSION)
    );

    let mut later = Client::connect(&host).await;
    assert_eq!(fake(&later.subscribe().await), &checked);

    client
        .ok(Command::RefreshHarnesses {
            harness: Some(FakeHarness::id()),
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn refreshing_reports_the_usage_until_signed_out() {
    const HOUR: i64 = 60 * 60 * 1000;
    let resets_at = Timestamp(Timestamp::now().0 + HOUR);
    let limit = UsageLimit {
        id: "session".into(),
        used: 900,
        window_minutes: Some(300),
        scope: None,
        resets_at: Some(resets_at),
        forecast: None,
    };
    let (_dir, host) =
        start_with(|config| config.harness(FakeHarness::new().with_usage(vec![limit.clone()])));
    let mut client = Client::connect(&host).await;
    client.subscribe().await;
    client
        .ok(Command::RefreshHarnesses { harness: None })
        .await
        .unwrap();
    let info = harness_until(&mut client, |info| info.status.usage.is_some()).await;
    let [reported] = &info.status.usage.unwrap().limits[..] else {
        panic!("one limit");
    };
    // 90% in four hours: the rest goes in under half an hour.
    let Some(UsageForecast::RunsOut { at }) = reported.forecast else {
        panic!("{reported:?}");
    };
    assert!(at < resets_at);
    assert_eq!(
        UsageLimit {
            forecast: None,
            ..reported.clone()
        },
        limit
    );

    client
        .ok(Command::SignOut {
            harness: FakeHarness::id(),
        })
        .await
        .unwrap();
    harness_until(&mut client, |info| info.status.usage.is_none()).await;
}

#[tokio::test]
async fn signing_out_then_in_with_a_code() {
    let (_dir, host) = start_fake();
    let mut client = Client::connect(&host).await;
    client.subscribe().await;

    client
        .ok(Command::SignOut {
            harness: FakeHarness::id(),
        })
        .await
        .unwrap();
    let signing_out = harness_until(&mut client, |_| true).await;
    assert_eq!(
        signing_out.status.activity,
        Some(HarnessActivity::SigningOut)
    );
    let signed_out = harness_until(&mut client, |info| idle(info) && info.status.checked).await;
    assert!(!signed_out.status.account.unwrap().signed_in);

    client.ok(sign_in()).await.unwrap();
    let page = harness_until(&mut client, signing_in_page).await;
    assert_eq!(
        page.status.activity,
        Some(HarnessActivity::SigningIn {
            url: Some(FakeHarness::SIGN_IN_URL.into()),
            takes_code: true,
        })
    );

    let blank = client.ok(submit(" ")).await.unwrap_err();
    assert_eq!(blank.code, ErrorCode::InvalidRequest);
    client.ok(submit("abc#def")).await.unwrap();
    let signed_in = harness_until(&mut client, |info| {
        idle(info) && info.status.account.as_ref().is_some_and(|a| a.signed_in)
    })
    .await;
    assert_eq!(signed_in.status.error, None);
}

#[tokio::test]
async fn a_cancelled_sign_in_ends_and_another_can_start() {
    let (_dir, host) = start_fake();
    let mut client = Client::connect(&host).await;
    client.subscribe().await;

    client.ok(sign_in()).await.unwrap();
    harness_until(&mut client, signing_in_page).await;
    client
        .ok(Command::CancelSignIn {
            harness: FakeHarness::id(),
        })
        .await
        .unwrap();
    let cancelled = harness_until(&mut client, idle).await;
    assert_eq!(cancelled.status.error, None);
    let late = client.ok(submit("abc#def")).await.unwrap_err();
    assert_eq!(late.code, ErrorCode::InvalidState);

    client.ok(sign_in()).await.unwrap();
    harness_until(&mut client, signing_in_page).await;
    client.ok(submit("abc#def")).await.unwrap();
    harness_until(&mut client, idle).await;
}

#[tokio::test]
async fn one_thing_at_a_time() {
    let (_dir, host) = start_fake();
    let mut client = Client::connect(&host).await;
    client.subscribe().await;

    client.ok(sign_in()).await.unwrap();
    let busy = client
        .ok(Command::SignOut {
            harness: FakeHarness::id(),
        })
        .await
        .unwrap_err();
    assert_eq!(busy.code, ErrorCode::InvalidState);
    assert_eq!(busy.message, "Fake is signing in");
    let busy = client
        .ok(Command::UpdateHarness {
            harness: FakeHarness::id(),
        })
        .await
        .unwrap_err();
    assert_eq!(busy.code, ErrorCode::InvalidState);
    // Skipped while signing in, not refused.
    client
        .ok(Command::RefreshHarnesses { harness: None })
        .await
        .unwrap();
}

#[tokio::test]
async fn updating_reaches_the_latest_version() {
    let (_dir, host) = start_fake();
    let mut client = Client::connect(&host).await;
    client.subscribe().await;

    client
        .ok(Command::UpdateHarness {
            harness: FakeHarness::id(),
        })
        .await
        .unwrap();
    let updating = harness_until(&mut client, |_| true).await;
    assert_eq!(updating.status.activity, Some(HarnessActivity::Updating));
    let updated = harness_until(&mut client, |info| idle(info) && info.status.checked).await;
    assert_eq!(
        updated.version.as_deref(),
        Some(FakeHarness::LATEST_VERSION)
    );
    assert_eq!(updated.update_available(), None);
}

#[tokio::test]
async fn a_failed_update_keeps_its_error() {
    let (_dir, host) = start_with(|config| config.harness(FakeHarness::new().failing_updates()));
    let mut client = Client::connect(&host).await;
    client.subscribe().await;
    client
        .ok(Command::RefreshHarnesses { harness: None })
        .await
        .unwrap();
    harness_until(&mut client, |info| idle(info) && info.status.checked).await;

    client
        .ok(Command::UpdateHarness {
            harness: FakeHarness::id(),
        })
        .await
        .unwrap();
    let failed = harness_until(&mut client, idle).await;
    assert_eq!(
        failed.status.error.as_deref(),
        Some(FakeHarness::UPDATE_ERROR)
    );
    assert!(failed.update_available().is_some());
    let next = tokio::time::timeout(Duration::from_millis(200), client.event()).await;
    assert!(next.is_err(), "nothing replaces it: {next:?}");
}

#[tokio::test]
async fn unknown_harnesses_are_refused() {
    let (_dir, host) = start_fake();
    let mut client = Client::connect(&host).await;
    let nope = HarnessId::new("nope");
    for command in [
        Command::RefreshHarnesses {
            harness: Some(nope.clone()),
        },
        Command::SignIn {
            harness: nope.clone(),
        },
        Command::SignOut {
            harness: nope.clone(),
        },
        Command::UpdateHarness {
            harness: nope.clone(),
        },
        Command::CancelSignIn {
            harness: nope.clone(),
        },
    ] {
        let error = client.ok(command).await.unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidState, "{error:?}");
    }
    let error = client
        .ok(Command::SubmitSignInCode {
            harness: nope,
            code: "a#b".into(),
        })
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidState);
}
