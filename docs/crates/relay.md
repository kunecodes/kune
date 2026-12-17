# relay

This device on the relay: one WebSocket to the [server](../server.md)'s `/relay`, carrying end-to-end encrypted channels to the account's other devices. A device is a host for some channels (other devices using this one's host) and a client on others (this one using another device's host). No GPUI; it runs on tokio. The GPUI side is [`remote`](remote.md).

## API

- `Node::new(NodeConfig) -> Result<(Node, UnboundedReceiver<NodeEvent>), RelayError>`. `NodeConfig { identity: Arc<Identity>, name, version, trust_path, serve }`. `serve: Serve` (`Arc<dyn Fn() -> Connection>`) hands out a fresh connection to this device's own host for each client let in. Loads the trust file; a corrupt one is an error, so nothing gets trusted or forgotten by accident. `Node` is `Clone`. Its async methods need a tokio runtime.
- `node.run(url, token)`: connects with the access token and serves until the link drops: `Err(RelayError)` with the reason, `Ok` if the node let go. Only one at a time (`AlreadyRunning`). Aborting the task cleans up like a dropped link.
- `node.set_accepting(bool)`: whether other devices may connect. Reported to the relay, so it's in presence. Turning it off turns down waiting pairings and cuts connected clients.
- `node.set_name(name)`: what hosts show for this device in their pairing prompt.
- `node.dial(DialTarget { device_id, name, public_key }, on_pending) -> Result<Connection, DialError>`: opens a channel to another device's host. `on_pending(PairingCode)` runs once if the host asks its user first. The `Connection` (`tx: Sender<ClientMessage>`, `rx: Receiver<HostMessage>`) is the same pair the in-process host hands out. Start with `Hello`. Dropping `tx` closes the channel.
- `node.reconnect(device_id) -> Result<Connection, DialError>`: dials a host pinned in `trust.hosts` (`NotPaired` otherwise) with its pinned key and name, without letting it ask its user. A host that no longer trusts this device answers `Denied`, and it's forgotten (removed from `trust.hosts`).
- `node.wait_until_reachable(device_id)`: resolves once this device is on the relay and that device is online and accepting.
- `node.respond(PairingId, allow)`, `node.remove_client(device_id)` (also cuts it off if connected), `node.remove_host(device_id)` (forget a paired host), `node.trust() -> Trust`, `node.peers() -> Vec<Presence>`, `node.is_connected()`, `node.device_id()`.
- `NodeEvent`:
  - `Connected { peers }`, `Presence(Presence { device_id, online, accepting })`, `Disconnected`.
  - `PairingRequested(PairingRequest { id, device_id, name, code })`: answer with `respond`.
  - `PairingEnded { id }`: answered, timed out (2 minutes), or the client gave up.
  - `ClientConnected { device_id, name }`, `ClientDisconnected { device_id }`, `TrustChanged`.
- `relay_url(server)`: `http(s)://host` → `ws(s)://host/relay`.
- `RelayError` (`Connect`, `Unauthorized`, `Closed { code, reason }`, `AlreadyRunning`, `Noise`, `Protocol`, `Trust`, `TimedOut`, `LinkLost`, `ChannelClosed`, `Unreachable`). `is_replaced()` is close code 4000 (the same device connected again). `is_signed_out()` is a 401 or close code 4001.
- `DialError`: `NotConnected`, `Offline`, `KeyChanged`, `NotPaired`, `Denied`, `Refused`, `TimedOut`, `Failed(RelayError)`.

## Link

`link.rs`. `tokio-tungstenite` with rustls on the ring provider and the webpki roots, as in [`account`](account.md). `Authorization: Bearer` on the upgrade. Binary messages are `RelayFrame`s ([protocol](protocol.md#relay-format)); text messages are the relay's JSON:

- Receives `ready` (the account's other online devices), `presence` and `undeliverable { device_id, channel }`. `undeliverable` is a frame of ours that didn't arrive: its channel ends and a dial fails with `Offline`.
- `ready` and `presence` carry each peer's `connection`, new each time it connects to the relay. A peer that goes offline, or comes back with a different `connection`, lost its end of every channel (and any frames on the way to it), so the node ends its channels with that peer too; clients then reconnect and catch up (see [client](client.md#connection-lifecycle)). The relay never drops a frame on a live connection: it closes one that falls behind instead ([server](../server.md#relay)).
- Sends `status { accepting }`.
- Pings every 30 seconds, and gives up after 75 seconds without hearing anything.

## Channels

A channel is `(peer, channel ID, side)`. The client picks a random 31-bit ID, and the frame header's direction bit tells the two sides apart, so two devices can each be the other's host at once. Frames route to a task per channel. A `Handshake` frame from an unknown client opens a host channel, at most 16 at once.

Each channel is a Noise IK session (`Noise_IK_25519_ChaChaPoly_BLAKE2s`) between the devices' static keys from [`identity`](identity.md). The client knows the host's key in advance, from the server's device list. The prologue binds both device IDs and the channel ID. Messages larger than a Noise message are split into `Chunk`s and a `Final`, up to `protocol::MAX_FRAME`.

1. Client → host, handshake message 1: `{ name, version, paired, may_pair, commit }`. `paired` means the client has this host's key pinned. `may_pair` (default `true`) is `false` for `reconnect`, when no one is there to compare codes. `commit` is `SHA-256("kune-commit-1" ‖ client nonce)`.
2. Host → client, handshake message 2: `{ nonce }` (the host's).
3. Client → host, first transport message: `{ nonce }`. The host checks it against the commitment.
4. Both compute the pairing code: `SHA-256("kune-pairing-1" ‖ handshake hash ‖ client nonce ‖ host nonce)`, the first 4 bytes mod 1,000,000, shown as `123 456`. The client commits before it sees the host's nonce, so a server that swaps keys can't search for two sessions with the same code.
5. Host → client: `{ status }` messages:
   - `refused` while not accepting.
   - `accepted` right away for a trusted client key with `paired`.
   - `denied` right away without `may_pair`.
   - Otherwise `pending`, then `accepted` or `denied` once the host's user answers (`PairingRequested`).

   A client without the host pinned always goes through approval, since it can't tell it's really talking to that host.
6. After `accepted`: the host adds the client to `trust.clients`, and the client pins the host in `trust.hosts`. From then on, the channel carries encoded `ClientMessage`s and `HostMessage`s between the client and the host's `serve()` connection. A later dial whose server-listed key differs from the pinned one fails with `KeyChanged` before connecting.

A live client is cut off when access is turned off or its trust is removed. Either end closes with a `Close` frame.

## Trust

`trust.rs`, `paths::trust_file()` (`trust.json`): `{ clients: [TrustedDevice], hosts: [TrustedDevice] }`, with `TrustedDevice { device_id, name, public_key, added_at }`. Clients are matched by key, hosts by device ID. Saved with a temp file and a rename.

## Dependencies

[`identity`](identity.md), [`protocol`](protocol.md), `tokio`, `tokio-tungstenite` + `rustls` + `webpki-roots`, `snow`, `sha2`, `getrandom`, `hex`, `serde`, `serde_json`, `futures`, `thiserror`, `tracing`.

## Tests

- Unit tests: the trust file (round trip, replacing entries, a corrupt file), pairing codes, relay control messages and `relay_url`.
- `tests.rs` connects nodes through an in-memory stand-in for the server and checks:
  - pairing once, then reconnecting without asking (both sides show the same code);
  - refusal while not accepting;
  - denial, which trusts nothing;
  - removing access cutting a connected client;
  - a changed host key;
  - an offline host failing fast;
  - dialing without the relay;
  - `reconnect`: `NotPaired` before pairing, connecting after, and once access is removed, `Denied` without prompting the host, forgetting it;
  - `wait_until_reachable` waiting through a host that's online but not accepting;
  - a host back on the relay with a new `connection`, or gone offline, ending the client's channel to it, and a new one working after.
