# remote

This device's connection to the relay (`server/src/relay`), and the end-to-end encrypted channels over it to the account's other devices. No GPUI, so a headless host can use it too.

As a controller it dials another device's host and hands back the same pair of channels an in-process connection has. As a host it accepts channels from the account's devices, asks a `Gatekeeper` whether to let each one in, and connects the admitted ones to the host. Who may connect is the gatekeeper's call. `TrustGate` is the one the app uses, backed by `Trust` (`remote.json`): who this device lets in, and the hosts it has paired with.

The adapter to `client::Transport` and the GPUI side (pairing requests, the account) live in [`devices`](devices.md), since `client` is a GPUI crate and this one isn't.

## Modules

| Module | Contents |
| --- | --- |
| `link` | `Link`, `LinkConfig`, `LinkState`, `LinkStatus`, `TokenSource`, `Connection`: the relay socket, its reconnects, control messages, dialing, and routing incoming handshakes |
| `channel` | One Noise channel: the IK handshake, the gate, then messages both ways, split into relay frames and reassembled |
| `mux` | Which channel a frame belongs to; the caps on incoming channels |
| `socket` | Opening the WebSocket: headers, rustls on `ring` with the webpki roots, and what an HTTP refusal means |
| `gate` | `Gatekeeper`, `Peer`, `Admission`; `TrustGate` and its `PairingRequest`s |
| `trust` | `Trust`, `TrustState`, `TrustedController`, `KnownHost`, `TrustError`: `remote.json` |
| `error` | `DialError` |

## Link

- `Link::start(LinkConfig) -> io::Result<Link>` runs the link on its own thread with a single-threaded tokio runtime. Dropping the `Link` closes the socket and every channel.
- **`LinkConfig`:**
  - `url`: the relay, e.g. `wss://kune.codes/relay/v1`.
  - `account`: the signed-in user's ID. Every channel's handshake is bound to it.
  - `device_id`, `private_key`: this device's identity.
  - `name`, `platform`, `app_version`: what `Gate::Open` says about it.
  - `tokens: Arc<dyn TokenSource>`: `token()` gives a current access token, or `None` when signed out.
  - `gatekeeper`: `None` means nobody can connect to this device, and handshakes to it get an `Abort`.
- **`link.state()`** is a `watch::Receiver<LinkState>`:
  - `status`: `Connecting { attempt }`, `Ready`, `SignedOut`, `Removed` or `Incompatible`.
  - `epoch`.
  - `devices`: the account's directory, this device included, with `online` and `accepts_remote` kept current from `presence`.
  - `revoked`: the account's revoked keys, with `revoked_at`.
  - `device(id)` looks one up.
- `link.reconnect_now()`: reconnects at once. Use it after signing in again or when the network is back; it also ends a `SignedOut`, `Removed` or `Incompatible` stop.
- `link.close_incoming(peer)`: closes the channels other devices opened to this one: `Some(device)`'s after revoking it, every one's (`None`) when incoming connections are turned off.
- `link.close_outgoing(peer)`: closes the channels this device opened to `peer`, after forgetting it.

### The socket

1. Gets a token, then connects with `Authorization: Bearer` and `Sec-WebSocket-Protocol: kune-relay.2`.
2. Routes nothing until `ready`. `ready` replaces the directory and the revoked keys and sets `Ready`.
3. Then binary messages are frames for the mux, and text messages are `RelayControl`:
   - `presence`: updates `online` and `accepts_remote`, and closes every channel with that device, since every presence means a socket opened or closed.
   - `device_updated`: replaces or adds the device.
   - `device_revoked`: adds the key to `revoked`, removes the device if that was its key, and closes its channels.
   - `undeliverable` and `channel_reset`: close that channel.
   - `going_away`: sets the delay before reconnecting.
4. It pings every 20 s. If nothing is heard for 45 s (or there's no `ready` within 10 s), the socket counts as lost.
   - Every 5 s it also compares the wall clock and the monotonic clock with the last check. Either one more than 10 s late means the machine slept (monotonic time stops during sleep on macOS and Linux, not on Windows), and the socket likely died with it, so it reconnects at once, as with `reconnect_now`.
5. Frames queued while disconnected are dropped on reconnect; their channels are gone.

### Reconnecting

When the socket ends, every channel closes and every device shows offline until the next `ready`. What happens next depends on why it ended:

| Why | Then |
| --- | --- |
| Lost, or another close code | Full-jitter backoff: random up to 0.5 s doubling to 30 s; a socket that lasted 60 s starts over |
| `4401`, or HTTP 401 at the upgrade | Gets a token and tries again at once; the second in a row is `SignedOut` |
| `4403` | `Removed` |
| `4409` (another socket took over this device) | 60 s |
| `1001` / `4500` (the relay restarting) | Random up to `going_away`'s `retry_after_ms` (5 s without one) |
| HTTP 426 | `Incompatible` |
| `TokenSource` gives `None` | `SignedOut` |

`SignedOut`, `Removed` and `Incompatible` wait for `reconnect_now`.

## Channels

Noise `IK_25519_ChaChaPoly_BLAKE2s` (`snow`).

- The prologue is `protocol::relay::prologue(account, initiator, responder, channel)`, so a frame routed to another account, device or channel fails the handshake.
- The initiator picks a fresh random channel ID for every attempt.
- Each `Chunk` / `Final` frame is one transport message, so a reordered, replayed or lost frame fails to decrypt and ends the channel.
- A message is reassembled up to `protocol::MAX_FRAME` (16 MiB).
- A channel that ends sends an `Abort`.

**Dialing.** `link.dial(peer, host_key, pairing) -> impl Future<Output = Result<Connection, DialError>>` works on any executor; the work runs on the link's thread.
1. It waits up to 10 s for `Ready` (`RelayUnavailable` otherwise).
2. The peer must be in the directory (`UnknownDevice`) with `host_key` as its key (`IdentityChanged`, without dialing), and online (`Offline`).
3. The handshake, then `Gate::Open`.
4. On the gate's answer:
   - `Admitted`: done.
   - `PairingRequired` without `pairing`: fails with `PairingRequired`.
   - `PairingRequired` with `pairing: Some(oneshot)`: it sends the code both screens show (from the handshake hash) and a `PairingRequest`, then waits up to 150 s for `Paired` or `Denied`.
   - `Denied { reason }`: `Denied(reason)`.
5. The `Connection { tx: Sender<ClientMessage>, rx: Receiver<HostMessage> }` closes if the host's `Welcome` names another device.

Other dial failures: a handshake reply that doesn't decrypt is `IdentityChanged`; no answer within 10 s is `Timeout`; a channel closed under it is `Closed`.

**Accepting.** A `Handshake` frame from an initiator on an unknown channel opens one, unless there's no gatekeeper or the caps are reached (16 incoming channels per device, 64 in all); then it gets an `Abort`.
1. The handshake.
2. Nothing is admitted until the initiator's `Gate::Open` decrypts, since IK's first message can be replayed.
3. The initiator must be in the directory (otherwise `Denied(revoked)`) with the key it just proved (otherwise `Denied(identity_changed)`), and on a compatible protocol (otherwise `Denied(incompatible)`).
4. Then the gatekeeper decides.

`Gatekeeper` (`Send + Sync`):
- `open(&Peer) -> Admission` answers `Admitted`, `PairingRequired` or `Denied(reason)`.
- `pair(&Peer) -> Result<(), DenyReason>` is called when the peer asks to pair.
- `connect(&Peer) -> Connection` is called once the peer is admitted: the host's end, for example `host.connect_as(Caller::Remote { device_id })`'s fields.

`Peer` carries:
- `device`: its directory entry;
- `revoked_at`: when the account last revoked this exact key, if ever;
- `code`: the pairing code;
- `app_version` and `protocol`: from its `Open`.

## Trust

`Trust::load(path)` reads `remote.json` (`paths::remote_file()`); a missing file is the default, an unreadable one is `TrustError::Corrupt`. Every change is written atomically (a `.tmp` file, then a rename) before it takes effect, and only if something changed. `state()` gives a copy, `subscribe()` a `watch::Receiver<TrustState>`.

`TrustState`:
- `accept_incoming`: off until the user turns it on.
- `controllers`: `TrustedController { device_id, public_key, name, platform, approved_at, last_connected_at }`, the devices that may control this one. `controller(id, key)` matches both.
- `hosts`: `KnownHost { device_id, public_key, name, platform, paired_at }`, the devices this one controls, with the key pinned when pairing. `host(id)`.

Changes: `set_accept_incoming(bool)`, `trust(controller)` (replaces that device's entry), `revoke(device)`, `connected(device)` (stamps `last_connected_at`), `pin(host)`, `forget(device)`. Trust is directional: `controllers` and `hosts` are separate, and neither implies the other.

## TrustGate

`TrustGate::new(trust, connect) -> (TrustGate, UnboundedReceiver<PairingRequest>)`; `connect(&Peer)` gives the host's end for an admitted peer. `with_approval_timeout` changes the 2 minutes a request waits.

`open` decides, in order:
1. `accept_incoming` off: `Denied(incoming_disabled)`.
2. A controller with this exact key, but the account revoked the key at or after `approved_at`: its entry is removed and it must pair again (`PairingRequired`).
3. A controller with this exact key: `Admitted`, and `last_connected_at` is stamped.
4. Declined in the last 5 minutes: `Denied(rate_limited)`.
5. Otherwise `PairingRequired`. A new key is a new device.

`pair` sends a `PairingRequest { device, code }` and waits for the user:
- `approve()`: the controller is trusted, with `approved_at` after any account revocation of its key, even with this clock behind the server's.
- `deny()`: `Denied(declined)`, and the device waits 5 minutes before asking again.
- Dropped, or no answer in time: `Denied(expired)`. `request.expired()` resolves when the device stopped waiting, so a stale request can leave the screen.

## Tests

- **Unit tests:** `mux.rs`: only an initiator's handshake opens a channel, and the opening frame is handed over separately; each direction of a channel ID is its own channel; `Abort` and closing a peer drop channels; the caps, with a closed channel making room; closing one direction of a peer's channels leaves the other. `trust.rs`: starting empty with incoming off, approvals and revocations surviving a restart, a new key not matching, a corrupt file being an error (not an empty store), and changes announced to subscribers. `link.rs`: which clock gaps count as a wake.
- **`tests/link.rs`** runs against `tests/common/fake_relay.rs`, an in-process relay with the server's routing and control messages. It runs the shared scenarios in `tests/common/scenarios.rs`:
  - the directory and presence;
  - messages both ways, larger than a frame, and closing one end closing the other;
  - pairing: one code on both screens, and `PairingRequired` without asking to pair;
  - refusals: `Denied(revoked)`, a declined pairing, and a device with no gatekeeper (`Closed`);
  - `Offline`, another account's device (`UnknownDevice`), and a key the directory doesn't have (`IdentityChanged`);
  - a controller whose key isn't its directory key (`Denied(identity_changed)`, the gatekeeper never asked);
  - a `Welcome` from another device ending the connection.

  It also runs tests that need to control the relay:
  - a lost socket ending both ends of a channel, and the link coming back;
  - `4403` stopping at `Removed` until `reconnect_now`;
  - a session ended (`4401`, then 401) stopping at `SignedOut`, and a fresh token with `reconnect_now` bringing it back;
  - no token;
  - a revoked key closing its channels and showing in the state.
- **`tests/trust.rs`** puts `TrustGate` on the fake relay: pairing once then reconnecting without a prompt; incoming off letting nobody in; a declined device blocked; an unanswered request expiring; revoking closing the channels, durably; the account's revocation ending trust while pairing again still works; and a paired device driving a real `host::Host` (FakeHarness) as a remote caller, with harness sign-in `Forbidden`.
- **`tests/e2e.rs`** is the whole path on the fake relay, with a `TrustGate` in front of a real `host::Host` (a holding `FakeHarness`): a laptop pairs with the PC, creates a project and a thread there and sends a message; the connection drops mid-turn; it dials again, resubscribes from its `seq`, interrupts, and its state then equals a fresh snapshot; once the PC revokes it, its connection closes and dialing needs pairing again.
- **`tests/real_relay.rs`** runs the same scenarios against the real relay (`server/test/relay-fixture.ts`, spawned with `bun`), so the fake can't drift from it. It needs `bun` and the server's `TEST_DATABASE_URL`, and runs only with `KUNE_RELAY_TEST=1`.
