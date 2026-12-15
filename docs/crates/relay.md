# relay

A device's end of the relay (`server/`): the WebSocket to it, the Noise sessions carried over it, and splitting messages into `RelayFrame`s. No GPUI; async code runs on tokio. The wire format itself (`RelayFrame`, `FrameKind`, `split_message`, the Noise constants) lives in [`protocol::relay`](protocol.md#relay-format).

The client's side is `connect_to_host`; the host's side (`host::RelayListener`, see [host](host.md#relay)) is built from `Socket`, `Handshake` and `Session`.

## Modules

| Module | Contents |
| --- | --- |
| `socket` | `Socket`: the WebSocket to the relay |
| `noise` | `Handshake`, `Session`: Noise IK, and sealing / opening messages as frame payloads |
| `xeddsa` | `sign`, `verify`, `public_key`, `edwards_key`: signing with an X25519 key, for the relay login |
| `host_link` | `connect_to_host`, `HostLink`, `HostTarget`, `LocalDevice` |
| `error` | `LinkError` |
| `test_relay` | `TestRelay` (feature `test-support`) |

## Socket

- `Socket::connect(relay_url, device_id, private_key)`: connects and logs in (see [server](../server.md#login)): reads the relay's `Challenge`, signs `login_payload(nonce, device_id)` with `xeddsa::sign`, sends `Login` with the public key derived from `private_key`, and waits for `Welcome`. The relay closing instead is `LoginRefused(reason)`; anything else unexpected is `Login`. Connecting and logging in together get `LOGIN_TIMEOUT` (10 s), else `Timeout`. `relay_url` is `ws://` or `wss://` (anything else is `InvalidUrl`). TLS is `rustls` (its default `aws-lc-rs` provider) with the `webpki-roots` CA set. The WebSocket message limit is one frame (`HEADER_LEN + NOISE_MAX_MESSAGE`).

- `send(&RelayFrame)`: one binary WebSocket message per frame.
- `recv() -> Result<Option<RelayFrame>, _>`: the next binary message, decoded; text, ping and pong are skipped (tungstenite answers pings). `None` once the relay closes. Cancel-safe, so it can sit in a `select!`.
- Keepalive: `recv` also watches the connection. After `Keepalive::interval` with nothing from the relay it sends a WebSocket ping; if nothing at all (pong or anything else) arrives within `timeout`, it fails with `Timeout`, so a connection that died without closing is noticed instead of waiting forever. `Keepalive::DEFAULT` is 20 s / 10 s; `set_keepalive` changes it. The timer only runs while someone is in `recv`, which the host link and the host's listener always are. The Bun relay answers pings (and pings devices itself).
- `close(self)`.

## Noise

`NOISE_PATTERN` is IK (`Noise_IK_25519_ChaChaPoly_BLAKE2s`): the initiator (a client) knows the host's static key from pairing, so the handshake is one round trip, and the responder (the host) learns the client's static key from the first message. Keys are the raw 32-byte X25519 keys from [`identity`](identity.md). Handshake messages carry no payload.

- `Handshake::initiator(private_key, &host_key)`, `Handshake::responder(private_key)`.
- `write() -> Vec<u8>`, `read(&message)`: the next handshake message each way. A responder's `read` fails when the initiator used the wrong key for it.
- `remote_key() -> Option<PublicKey>`: for the responder, who's connecting; it checks this against its paired devices.
- `is_finished()`, `finish() -> Session`.
- `Session::seal(&message) -> Vec<(FrameKind, Vec<u8>)>`: encrypts each `split_message` piece into a frame payload (`Chunk`s, then a `Final`). Over `MAX_FRAME` is `TooLarge`.
- `Session::open(kind, &payload) -> Option<Vec<u8>>`: decrypts a `Chunk` or `Final` and returns the whole message once its `Final` arrives. A `Handshake` or `Close` is `UnexpectedFrame`; a message growing past `MAX_FRAME` is `TooLarge`.
- Each frame advances the Noise nonce, so frames must be opened in the order they were sealed; a dropped, reordered or tampered frame fails `open` with `Noise`, and the session is over.

## XEdDSA

The relay login needs a signature, and a device's only key is its X25519 one (for Noise), which can't sign. `xeddsa` implements Signal's XEdDSA over `curve25519-dalek` and `sha2`, so the relay's allowlist holds the same keys devices pair with:

- `sign(private_key, message) -> [u8; 64]`: the clamped X25519 scalar, negated if its Edwards point has sign bit 1, signs like Ed25519 with a nonce from `SHA-512(0xFE ‖ 0xFF×31 ‖ a ‖ M ‖ 64 random bytes)`.
- `verify(&public_key, message, &signature)`: Ed25519 verification against `edwards_key(&public_key)`, the Edwards point with the key's `u` and sign bit 0 (`None` for keys with the top bit set or that don't map to a point). Non-canonical `s` is refused.
- `public_key(private_key)`: the X25519 public key.

The signatures are plain Ed25519 against `edwards_key`, which is how the Bun relay checks them (WebCrypto).

## Connecting to a host

```rust
let link = relay::connect_to_host(&LocalDevice::new(identity.id(), identity.private_key().to_bytes()), &target).await?;
link.tx.send(ClientMessage::Ping).await?;
```

- `LocalDevice { id, private_key }` (the key in `Zeroizing`; `Debug` leaves it out). `HostTarget { relay_url, host_id, host_key }`: a paired host.
- `connect_to_host(&local, &target) -> Result<HostLink, LinkError>`; `connect_to_host_within(.., timeout)` with another timeout than `HANDSHAKE_TIMEOUT` (15 s). Must run inside a tokio runtime, which keeps the link's task.
  1. Connects the `Socket`.
  2. Sends the IK first message as a `Handshake` frame `to: host_id, from: local.id`.
  3. Waits for the host's `Handshake` frame and finishes the session. A `Close` from the host means it refused (an unpaired device, or the wrong host key): `PeerClosed`. `Chunk` / `Final` frames left over from an earlier session are skipped.
  4. No reply within the timeout (the host is offline, or the relay dropped the frame) is `Timeout`; the whole of steps 1–3 counts.
- `HostLink { tx: mpsc::Sender<ClientMessage>, rx: mpsc::Receiver<HostMessage> }`: the same shape as `client::Connection`. One task owns the socket and the session:
  - each `ClientMessage` is `encode`d, sealed and sent as frames; each `Final` decrypts to a `HostMessage` (`decode`) on `rx`.
  - frames not `from: host_id, to: local.id` are dropped; the relay is meant to route correctly, but isn't trusted to.
  - dropping `tx` or `rx` sends a `Close` frame and closes the socket. A `Close` from the host, the relay closing, or any error ends it too, closing `rx`; errors are logged.

## Errors

`LinkError`: `InvalidUrl { url, reason }`, `Tls`, `Socket` (tungstenite: can't connect, or the socket broke), `Frame` (a malformed `RelayFrame`), `Noise` (handshake or decryption failed), `Codec`, `TooLarge`, `UnexpectedFrame(kind)`, `RelayClosed`, `PeerClosed`, `Timeout` (the login, the host's handshake, or the relay going quiet), `Login(reason)` (the relay broke the login protocol), `LoginRefused(reason)` (the relay closed the login, e.g. `unknown key`).

## TestRelay

With the `test-support` feature (the crate's own tests and `host`'s turn it on), `TestRelay::start().await` runs a relay on `127.0.0.1` inside the current tokio runtime that behaves like the [Bun one](../server.md#relay): the same challenge login (any key, or only the listed ones with `start_allowing(keys)`), a device ID held by one key at a time, registering before `Welcome`, routing by `to` and dropping frames whose `from` isn't the device. Unlike it, a replaced connection is dropped rather than closed with `LOGIN_REPLACED`, and it doesn't ping devices (it answers their pings). `url()`, `is_connected(device)`, `disconnect(device)` (drops the connection without a close handshake, like a network failure), and `stall(device)` (stops reading and writing the connection but keeps it open, like a network that silently went away).

## Tests

- `noise.rs`: the responder learning the initiator's key; messages of 0, 2 and 3½ Noise-messages' worth of bytes both ways; a wrong host key failing the handshake; a tampered payload and a handshake frame failing `open`; an oversized message.
- `socket.rs`: URL validation.
- `xeddsa.rs`: signatures verifying (and not for another message or key) across keys with both Edwards sign bits; every signature verifying with `ed25519-dalek`'s `verify_strict` against `edwards_key`; tampered signatures, a high `s` and a high-bit key refused; a fixed vector (`server/src/fixtures/`) that the Bun relay's tests verify too.
- `tests/host_link.rs`: against a `TestRelay` and a fake host that accepts one paired key: `Hello` → `Welcome`, a 200 KB request and its echoed reply, `Ping` → `Pong`; dropping the link sending `Close`; the host's `Close` ending the link; an unpaired device and a wrong host key refused (`PeerClosed`); an offline host timing out; an unreachable relay (`Socket`); the relay refusing a key it doesn't know (`LoginRefused("unknown key")`) and a device ID another key holds.
- `tests/keepalive.rs`: a quiet socket staying up while the `TestRelay` answers its pings; a stalled relay failing `recv` with `Timeout`; `the_bun_relay_answers_pings` (ignored, `KUNE_RELAY_URL` with device 1's key allowed) does the first against the real relay.
- `through_the_bun_relay` (ignored) runs the client and fake host through the real relay: `cd server && KUNE_RELAY_KEYS="…" bun src/index.ts`, then `KUNE_RELAY_URL=ws://127.0.0.1:8787/relay cargo test -p relay --test host_link -- --ignored`. Without `KUNE_RELAY_URL` it fails with the two keys to allow.

## Dependencies

[`protocol`](protocol.md), `snow`, `curve25519-dalek`, `sha2`, `getrandom`, `hex`, `serde_json`, `tokio` (`sync`, `time`, `macros`, `rt`, `net`), `tokio-tungstenite` (`rustls-tls-webpki-roots`), `rustls`, `webpki-roots`, `url`, `futures`, `zeroize`, `thiserror`, `tracing`. Dev: `uuid`, `x25519-dalek`, `ed25519-dalek`, itself with `test-support`.
