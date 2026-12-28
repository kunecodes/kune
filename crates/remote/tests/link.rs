mod common;

use std::collections::HashMap;
use std::sync::Mutex;

use common::{
    Device, Gate, Relay, fake_relay::FakeRelay, online, ready, recv, scenarios, start, wait_for,
};
use protocol::relay::close;
use remote::{Admission, LinkStatus, TokenError};
use uuid::Uuid;

struct Fake {
    relay: FakeRelay,
    accounts: Mutex<HashMap<String, Uuid>>,
}

impl Fake {
    async fn start() -> Self {
        Self {
            relay: FakeRelay::start().await,
            accounts: Mutex::default(),
        }
    }

    fn account(&self, label: &str) -> Uuid {
        *self
            .accounts
            .lock()
            .unwrap()
            .entry(label.into())
            .or_insert_with(Uuid::now_v7)
    }
}

impl Relay for Fake {
    fn url(&self) -> String {
        self.relay.url.clone()
    }

    async fn add_device(&self, account: &str, device: &Device) -> (Uuid, String) {
        let account = self.account(account);
        (
            account,
            self.relay.add_device(account, device.id, device.key),
        )
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn directory_and_presence() {
    scenarios::directory_and_presence(&Fake::start().await).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn messages_cross_both_ways() {
    scenarios::messages_cross_both_ways(&Fake::start().await).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn pairing_shows_one_code_on_both_screens() {
    scenarios::pairing_shows_one_code_on_both_screens(&Fake::start().await).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn refusals_say_why() {
    scenarios::refusals_say_why(&Fake::start().await).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn unreachable_devices() {
    scenarios::unreachable_devices(&Fake::start().await).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_controller_must_hold_its_directory_key() {
    scenarios::a_controller_must_hold_its_directory_key(&Fake::start().await).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_welcome_from_another_device_ends_the_connection() {
    scenarios::a_welcome_from_another_device_ends_the_connection(&Fake::start().await).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lost_socket_ends_its_channels_and_the_link_comes_back() {
    let fake = Fake::start().await;
    let laptop = Device::new();
    let pc = Device::new();
    let (account, laptop_token) = fake.add_device("a", &laptop).await;
    let (_, pc_token) = fake.add_device("a", &pc).await;
    let (gate, mut connections) = Gate::new(Admission::Admitted);
    let host = start(&fake.url(), account, &pc, pc_token, Some(gate));
    ready(&host.link).await;
    let controller = start(&fake.url(), account, &laptop, laptop_token, None);
    online(&controller.link, pc.id).await;
    let mut connection = controller.link.dial(pc.id, pc.key, None).await.unwrap();
    let mut host_end = scenarios::recv_end(&mut connections).await;

    fake.relay.close(account, pc.id, 1011);
    assert_eq!(recv(&mut connection.rx).await, None);
    assert_eq!(recv(&mut host_end.rx).await, None);

    let deadline = tokio::time::Instant::now() + common::WAIT;
    let mut again = loop {
        match controller.link.dial(pc.id, pc.key, None).await {
            Ok(connection) => break connection,
            Err(error) => {
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "still failing: {error}"
                );
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        }
    };
    let host_end = scenarios::recv_end(&mut connections).await;
    host_end.tx.send(common::welcome(pc.id)).await.unwrap();
    assert_eq!(recv(&mut again.rx).await, Some(common::welcome(pc.id)));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_removed_device_stops_until_told_to_reconnect() {
    let fake = Fake::start().await;
    let pc = Device::new();
    let (account, token) = fake.add_device("a", &pc).await;
    let host = start(&fake.url(), account, &pc, token, None);
    ready(&host.link).await;

    fake.relay.close(account, pc.id, close::DEVICE_REMOVED);
    wait_for(&host.link, |state| state.status == LinkStatus::Removed).await;
    host.link.reconnect_now();
    ready(&host.link).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_that_ended_signs_the_link_out() {
    let fake = Fake::start().await;
    let pc = Device::new();
    let (account, token) = fake.add_device("a", &pc).await;
    let host = start(&fake.url(), account, &pc, token.clone(), None);
    ready(&host.link).await;

    fake.relay.forget_token(&token);
    fake.relay.close(account, pc.id, close::SIGNED_OUT);
    wait_for(&host.link, |state| state.status == LinkStatus::SignedOut).await;

    let (_, fresh) = fake.add_device("a", &pc).await;
    *host.tokens.current.lock().unwrap() = Ok(fresh);
    host.link.reconnect_now();
    ready(&host.link).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_token_is_replaced() {
    let fake = Fake::start().await;
    let pc = Device::new();
    let (account, token) = fake.add_device("a", &pc).await;
    let host = start(&fake.url(), account, &pc, token.clone(), None);
    let first = ready(&host.link).await;

    let (_, fresh) = fake.add_device("a", &pc).await;
    *host.tokens.next.lock().unwrap() = Some(fresh);
    fake.relay.forget_token(&token);
    host.link.reconnect_now();
    wait_for(&host.link, |state| {
        assert_ne!(state.status, LinkStatus::SignedOut);
        state.status == LinkStatus::Ready && state.epoch > first.epoch
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unreachable_account_is_tried_again() {
    let fake = Fake::start().await;
    let pc = Device::new();
    let (account, token) = fake.add_device("a", &pc).await;
    let host = start(&fake.url(), account, &pc, token.clone(), None);
    ready(&host.link).await;

    *host.tokens.current.lock().unwrap() = Err(TokenError::Unavailable);
    host.link.reconnect_now();
    wait_for(
        &host.link,
        |state| matches!(state.status, LinkStatus::Connecting { attempt } if attempt >= 2),
    )
    .await;
    *host.tokens.current.lock().unwrap() = Ok(token);
    ready(&host.link).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn signed_out_without_a_token() {
    let fake = Fake::start().await;
    let pc = Device::new();
    let (account, token) = fake.add_device("a", &pc).await;
    let host = start(&fake.url(), account, &pc, token, None);
    *host.tokens.current.lock().unwrap() = Err(TokenError::SignedOut);
    host.link.reconnect_now();
    wait_for(&host.link, |state| state.status == LinkStatus::SignedOut).await;
}

// The account's server doesn't answer, or says it's busy.
#[tokio::test(flavor = "multi_thread")]
async fn without_a_token_for_now_the_link_keeps_trying() {
    let fake = Fake::start().await;
    let pc = Device::new();
    let (account, token) = fake.add_device("a", &pc).await;
    let host = start(&fake.url(), account, &pc, token.clone(), None);
    ready(&host.link).await;
    *host.tokens.current.lock().unwrap() = Err(TokenError::Unavailable);
    fake.relay.close(account, pc.id, 1011);
    wait_for(
        &host.link,
        |state| matches!(state.status, LinkStatus::Connecting { attempt } if attempt >= 2),
    )
    .await;
    *host.tokens.current.lock().unwrap() = Ok(token);
    ready(&host.link).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_revoked_key_closes_its_channels() {
    let fake = Fake::start().await;
    let laptop = Device::new();
    let pc = Device::new();
    let (account, laptop_token) = fake.add_device("a", &laptop).await;
    let (_, pc_token) = fake.add_device("a", &pc).await;
    let (gate, mut connections) = Gate::new(Admission::Admitted);
    let host = start(&fake.url(), account, &pc, pc_token, Some(gate));
    ready(&host.link).await;
    let controller = start(&fake.url(), account, &laptop, laptop_token, None);
    online(&controller.link, pc.id).await;
    let _connection = controller.link.dial(pc.id, pc.key, None).await.unwrap();
    let mut host_end = scenarios::recv_end(&mut connections).await;

    fake.relay.revoke(account, laptop.id, laptop.key);
    assert_eq!(recv(&mut host_end.rx).await, None);
    let state = wait_for(&host.link, |state| !state.revoked.is_empty()).await;
    assert_eq!(state.revoked[0].device_id, laptop.id);
    assert!(state.device(laptop.id).is_none());
}
