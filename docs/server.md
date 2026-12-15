# server

Backend for kune.codes. Bun + Hono, in `server/`. Entry point: `server/src/index.ts`. Besides the HTTP routes it's the relay: devices log in over a WebSocket and it forwards their encrypted frames to each other.

## Commands

Run from `server/`:

```sh
bun install         # install dependencies
bun run dev         # watch mode (bun --hot)
bun run start       # run once
bun run test        # bun test
bun run typecheck   # bun check
bun fmt             # format
```

Listens on `PORT` (default `8787`). TLS is left to whatever is in front of it (`wss://kune.codes/relay` → `ws://…:8787/relay`).

## Configuration

| Variable | |
| --- | --- |
| `KUNE_RELAY_KEYS` | Device public keys allowed to log in: hex X25519 keys (`identity`'s `public_key`, in `device.json`), separated by whitespace or commas |
| `KUNE_RELAY_KEYS_FILE` | A file of more keys, the same format; `#` starts a comment |
| `PORT` | Default `8787` |

There are no accounts: the allowlist is the list of your own devices. With no keys, nobody can log in (it warns at startup). Changing the list takes a restart.

## Routes

- `GET /health` → `{ "ok": true }`
- `GET /relay`: the relay's WebSocket. A plain request gets `426`.

## Relay

`src/relay.ts` (`createRelay({ allowlist, loginTimeoutMs?, log? })` → `{ upgrade, websocket, isConnected }`), with `src/frame.ts` mirroring [`protocol::relay`](crates/protocol.md#relay-format), `src/xeddsa.ts` and `src/allowlist.ts`.

### Login

Text messages, before any frame ([`protocol::relay::LoginMessage`](crates/protocol.md#relay-format)):

1. On connect, the relay sends `{"type":"challenge","nonce":"<32 random bytes, hex>"}`.
2. The device answers `{"type":"login","device_id":"<uuid>","public_key":"<hex>","signature":"<64 bytes, hex>"}`. The signature is XEdDSA with the device's X25519 key over `"kune relay login v1\0" ‖ nonce ‖ device ID bytes` (`login_payload`).
3. The relay checks that the key is on the allowlist, then the signature, then that no other key holds that device ID. It answers `{"type":"welcome"}` and registers the device before sending it, so a welcomed device is always reachable.

A refusal closes the socket with code `4001` (`LOGIN_REFUSED`) and the reason: `unknown key`, `bad signature`, `device ID in use by another key`, `malformed login`, `expected a login` (anything else first, including a frame), or `login timed out` (10 s). A second login of the same device and key replaces the first connection, which is closed with `4002` (`LOGIN_REPLACED`).

XEdDSA lets a device sign with the X25519 key it already has for Noise, so the allowlist holds the same keys devices pair with. Its signatures are plain Ed25519 against the Edwards form of the key (`u` → `y = (u − 1) / (u + 1)`, sign bit 0), so the relay checks them with WebCrypto's Ed25519 and needs no crypto dependency. Keys with the top bit set, `u ≥ p` or `u = −1` are refused.

### Forwarding

- Each binary message is one `RelayFrame`. The relay reads only the 34-byte header (`parseHeader`); a malformed one (short, over `34 + 65535` bytes, another version, an unknown kind) closes the socket with `1003`.
- A frame whose `from` isn't the logged-in device is dropped (and logged). Otherwise it goes, unchanged, to the device named by `to`, if it's connected; frames for an offline device are dropped.
- Bun's limits: messages up to one frame, a 16 MiB send buffer per device (a device that falls further behind is closed), 120 s idle timeout with pings.

### Tests

`bun run test`:

- `xeddsa.test.ts`: verifies the vector the Rust side makes (`fixtures/`, checked by `crates/relay/src/xeddsa.rs` too); rejects another message, a tampered signature or key, and keys that aren't X25519 keys.
- `frame.test.ts`: the header layout, rejected frames, the login payload, parsing the allowlist.
- `relay.test.ts`: a relay on a random port with real WebSockets. Its devices sign with Ed25519 keys whose Edwards point has sign bit 0 (exactly what XEdDSA verifies against). Routing by `to` both ways; dropping a spoofed `from` and frames for offline devices; refusing an unknown key, a signature by another key, a device ID held by another key, a frame before login, a slow login; replacing a connection of the same key; closing on a malformed frame; `426` without an upgrade.

The Rust side runs against it too: see [relay](crates/relay.md#tests).
