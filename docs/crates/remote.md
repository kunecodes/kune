# remote

This device's relay connection and the end-to-end encrypted channels to the account's other devices. No GPUI. Wire format: [`protocol`](protocol.md#relay); the relay itself: [server](../server.md#relay).

Split with [`devices`](devices.md): this crate owns the socket, the channels, the pairing exchange and the trust file. `devices` owns when the link runs, what the user sees and answers, and the `Client` per paired host.

## Map

| File | Holds |
| --- | --- |
| `src/link.rs` | `Link`, the handle; `LinkConfig`, `LinkState`, `LinkStatus`, `TokenSource` and its `TokenError`, `Connection`. `run` reconnects, `session` is one socket's loop, `handle_control` takes the relay's messages, `route` the devices' frames |
| `src/socket.rs` | `connect`: the WebSocket upgrade |
| `src/mux.rs` | `Mux`: the open channels, where a frame goes, the caps on incoming ones |
| `src/channel.rs` | One channel: `dial` (controller), `accept` (host), `Noise`, and `pump`, which carries messages once it's open |
| `src/gate.rs` | `Gatekeeper`, who gets in; `TrustGate`, the real one; `PairingRequest` |
| `src/trust.rs` | `Trust` over `remote.json`: `TrustState`, `TrustedController`, `KnownHost` |
| `src/error.rs` | `DialError`, `ChannelError` |

## How it works

**The link.** `Link::start` spawns the `kune-relay` thread. `run` gets a token from the `TokenSource`, connects and waits for the relay's `Ready`, which brings the account's directory. `LinkState` (status, devices, revoked keys) is a `watch` channel anyone can follow. Dropping the `Link` shuts it down.

**From dial to admission**

1. Controller: `Link::dial` waits until the link is ready, checks the host's directory key against the pinned one (`IdentityChanged`) and that it's online (`Offline`), and opens a random `ChannelId` in the `Mux`.
2. `channel::dial` sends the first Noise message through the relay.
3. Host: `link.rs: route` gets a frame for a channel it doesn't know (`Routed::Incoming`) and spawns `channel::accept`, which finishes the handshake.
4. The controller's first encrypted message is `GateRequest::Open`. Once it decrypts, the host looks up the device and the key it just proved in the directory, then asks `Gatekeeper::open`.
5. `TrustGate` answers with an `Admission`: admitted, pairing required (unknown, or its key was revoked since it was approved), or denied (incoming connections are off, or it was declined just now).
6. Admitted: `Gatekeeper::connect` gives a connection to the host, and `pump` runs on both ends until either closes. From here the channel carries ordinary `ClientMessage`s and `HostMessage`s. A `Welcome` that names another host ends it.

**Pairing** goes on in the same channel after `PairingRequired`:

1. `PairingRequired` carries the host's commitment to a random nonce. Without a `pairing` sender given to `dial`, dialing ends here with `DialError::PairingRequired`; with one, the controller answers `GateRequest::PairingRequest` with its own commitment.
2. `Gatekeeper::start_pairing` counts the attempt. Then the host reveals its nonce, the controller checks it and reveals its own, and the host checks that.
3. Both derive the `PairingCode` from the handshake and the two nonces. The controller's goes out through the `pairing` sender. `TrustGate::pair` puts a `PairingRequest` on the receiver that `TrustGate::new` returned, for the host's UI, which shows its code.
4. The user compares the codes and approves. `PairingRequest::approve` stores the controller with `Trust::trust`, the host answers `Paired`, and the channel opens. The controller's side pins the host itself (`devices` calls `Trust::pin`).

Dropping the future `Link::dial` returned aborts the channel. While `accept` waits for the user it watches the channel too, so a controller that cancels or goes offline withdraws its request, and an answer that comes later does nothing.

**When connections end**

- `SignedOut`, `Removed` and `Incompatible` wait for `reconnect_now`; the rest reconnects with jittered backoff. A first rejected token is retried at once with a fresh one (`TokenSource::token` is told which was rejected); only a second in a row means `SignedOut`.
- `TokenError::Unavailable` (no new token for now, such as offline) is retried like a lost socket. Only `TokenError::SignedOut` stops the link: right after waking the network often isn't back yet.
- `close::SUPERSEDED` (another socket took over) waits a minute, so two instances of one device don't fight.
- Every `Presence` closes the channels with that device: its socket changed.
- `Link::close_incoming` and `close_outgoing` cut off a device that was just revoked or forgotten.

## Changing things

- What may connect: `TrustGate::open`. What's remembered about a device: `trust.rs`, with serde defaults, since `remote.json` is already out there.
- A new step before admission: `GateRequest` / `GateReply` in `protocol`, then both `dial` and `accept`.
- A new reason a dial fails: `DialError`, then `transport_error` in `crates/devices/src/transport.rs`.
- A new control message: `RelayControl` in `protocol`, `handle_control`, `tests/common/fake_relay.rs` and the server.

## Gotchas

- Each frame is one Noise message, so a reordered, replayed or lost frame ends the channel. A channel whose queue is full is closed for the same reason.
- Nothing is routed before the relay's `ready`. Frames queued while disconnected are dropped.
- The link compares the wall and monotonic clocks to notice sleep (`slept`) and reconnects at once. Monotonic time stops during sleep on macOS and Linux, not on Windows, so both are needed.
- Incoming channels are capped per device and in all.
- `remote.json` is written before a change takes effect; a corrupt file is an error, never an empty store.
- Incoming connections are off by default. `controllers` and `hosts` are separate; neither implies the other.
- Trust is by exact key: a new key is a new device. An account revocation at or after `approved_at` means pairing again, so `TrustGate::pair` sets `approved_at` after any known revocation, even with this clock behind the server's.
- Pairing must hold against a hacked relay, which can swap the directory's keys and sit in the middle. A nonce is only revealed once the other side's commitment is in, so each attempt is one guess in a million; the cap in `TrustGate::start_pairing` keeps the guesses few. It counts before the reveal, since the relay knows the code after it, and for all devices together, since the relay can make them up.
- Handshake messages carry no payload, and one that does ends the channel.
- A declined device is blocked for a while, and a request expires, so nobody can keep asking.
- TLS uses `ring`: rustls's default needs CMake and NASM on Windows.

## Tests

`cargo test -p remote`

- `tests/common/scenarios.rs` is run by `tests/link.rs` on a fake relay (`tests/common/fake_relay.rs`) and by `tests/real_relay.rs` on the server's, so the fake can't drift. The second only runs with `KUNE_RELAY_TEST=1`, and needs `bun` and the server's `TEST_DATABASE_URL`.
- `src/channel.rs`: peers that break the pairing exchange or predate it.
- `tests/trust.rs`: pairing and its cap, revoking, and a real `Host` controlled remotely.
- `tests/e2e.rs`: a thread driven from another device, through a dropped connection.
