# devices

The GPUI side of [`remote`](remote.md): runs the link while signed in, keeps who may control this device, pairs both ways, and puts a `Client` in `Hosts` for every paired host. The connection itself, from dial to admission, is described there.

## Map

- `src/lib.rs`
  - `init`, after `client::init` and `account::init`. `ThisDevice` is this device's identity; `ConnectHost` is how an admitted device reaches the local host (`remote_callers` in `crates/kune/src/local_host.rs`).
  - `Devices`, the global entity. To read: `status`, `others`, `trust`, `requests`, `pairing`. To act: `set_accept_incoming`, `open_request`, `approve`, `deny`, `revoke`, `pair`, `cancel_pairing`, `forget`, `rename`, `remove`.
  - `Pairing`: an outgoing pairing, waiting with its code or failed.
- `src/requests.rs`: `Requests`, the devices waiting for the user, and which of them show their code; `IncomingRequest` is what the UI gets.
- `src/transport.rs`: `RelayTransport`, the `client::Transport` that dials through the link; `transport_error`, which dial errors are a `Refusal`.

Its UI is in `crates/settings_ui/src/devices.rs` and `crates/app_shell/src/approval.rs` (the incoming request).

## How it works

- **Link**: `sync_account` follows the `Account`. Signed in, `start_link` starts a `Link` with a `TrustGate`; signed out, `stop_link`. `close` ends it for good, for the next version to take this device's place at the relay. `AccountTokens` lets the link's thread ask the GPUI thread for access tokens, and says whether a missing one is worth another try (`TokenError`).
- **Hosts**: `sync_hosts` compares the pinned hosts with `Hosts` and adds or removes clients. Each one dials for itself.
- **Incoming request**: `TrustGate` → `add_request` → `requests` → `approve` or `deny`. A device has one request; a newer one replaces it. It leaves when the other device cancels or goes offline. Answers go by `RequestId`, so a click on one never lands on the next.
- **Pairing with a host**: `pair` dials it and shows the code; `paired` pins it, drops that channel, and `sync_hosts` adds a client that dials its own.
- **Cancelling**: `cancel_pairing` drops the dial, which withdraws the request on the host.
- **Waking up**: clients that were refused or are backing off get `reconnect_now` when the link is ready again or their host comes online (`reachable_again`).

## Gotchas

- `Devices::try_global` is `None` when the trust store couldn't be read; the UI must cope. A corrupt `remote.json` is moved aside and nobody is trusted.
- A hacked relay picks when requests come and go, so it could swap a request the user checked for its own just before they click Approve. So a request that replaces another, waits behind one or comes soon after one left has no `code` and can't be approved until `open_request`.
- `accepts_remote` on the account is only a hint for other devices' lists. This device decides whom it admits.
- `forget` (a host this device controls) and `revoke` (a device that controls this one) are independent. `remove` takes a device off the account.
- Dial errors that retrying can't fix must become `Refusal`s, or the client keeps dialing.
- Only hosts this crate added are touched in `Hosts`: the local one and the debug second host aren't its own.

Tests are in `src/lib.rs`, `src/requests.rs` and `src/transport.rs`: `cargo test -p devices`. Pairing and revoking end to end are tested in `remote`.
