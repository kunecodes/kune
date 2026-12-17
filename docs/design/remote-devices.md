# Remote devices: design and implementation plan

Status: proposal for review (2026-12-17). Nothing here is implemented yet.

Goal: any signed-in Kune can host and control at the same time. From a MacBook you open, run and steer agents on a Windows desktop at home, in the same sidebar and tabs as local threads, with no port forwarding, and the server never sees plaintext.

---

## 1. Findings from the reference projects

Clones at `E:\tmp\kune-refs\{zeron,t3code,synara}` (main, 2026-12-17). Each project's docs were checked against its current code.

### Zeron

- **Topology.** Cloudflare Worker plus Durable Objects. Each *target device* gets one DO (`d2/<deviceId>`). The host keeps one "host" socket into its own room. A controller opens a separate "client" socket into each target's room, so there's no single multiplexed socket per device.
- **Auth.**
  - A WorkOS JWT is passed in the URL query and checked at upgrade only. Revocation or expiry doesn't close open sockets.
  - The `host` role isn't bound to the device: any token from the same user can take over any device's room.
  - Ownership is TOFU per user.
- **Routing.**
  - The DO rebuilds `from`/`fromDevice` from socket state, so routing fields written by the client are ignored.
  - `connId` is chosen by the client and isn't checked for uniqueness.
  - Control replies use reserved kinds: `host_offline`, `client_gone`, `client_closed`, `host_closed`.
  - On the host, a virtual connection is created lazily for each `connId`. Each one has its own RPC server, tagged `Caller::Peer{device}`, with local-only methods denied.
- **Supersession.**
  - A new host socket closes the old one with `4409` and fences its late messages.
  - Bug: in the real DO, clients get no notice when the host is superseded. The Rust fake relay does send one, so the tests pass against behaviour production doesn't have.
- **Wire format.**
  - `uleb128(len) ‖ JSON header ‖ payload`, with no version field.
  - Only replies are chunked (512 KiB), and only when the client advertises support. Requests never are.
- **Liveness.**
  - Text `"ping"` is auto-answered so the room can hibernate. A host counts as live for 75 s.
  - A 25 s silence lease also catches stalled writes.
  - An end-to-end `echo` every 10 s through the host process catches "zombie" paths.
  - Dialing: readiness RPC, per-target dial lock, cooldown with decay, fast-fail when presence says the target is dark, immediate redial on wake or network change.
- **No end-to-end encryption.** The edge sees everything, including API keys pushed to devices.
- **Nudges and the CRDT chat relay.** Nudges are durable "open chat X" acks, about 600 lines with 25 tests. They exist because chats are multi-writer Loro documents and the DOs hibernate. Kune doesn't need either: its hosts are authoritative and have seq-replayable logs.
- **Docs vs code.** `relay-layer.md` and `relay-mobile.md` describe the *chat* relay, not the device relay. The device relay has no design doc.

### Synara

- **Moved from its own relay to managed Cloudflare tunnels (ADR 0016).** The new mint endpoint now returns `410`. The decision is thinly justified in the ADR; their plan says they didn't want to run a data-plane relay before launch.
  - What they accepted in return: Cloudflare account limits (1,000 tunnels), DNS and tunnel provisioning in their API, shipping a pinned `cloudflared` plus a guardian process, and an inner TLS 1.3 layer pinned to a per-host P-256 root because Cloudflare terminates the public TLS.
  - ADRs 0005 ("presence is the relay socket") and 0009 ("relay carries the client control channel") are superseded. Presence is now "try it". Revocation went from push to *polling*: every 10 s while a remote session is open, every 5 min when idle, with a 60 s fail-closed admission lease.
- **Pairing.**
  1. The host makes an invite (32-byte secret, 9 min) and publishes the bundle to the API. The bundle includes the secret, so the cloud holds it until redemption.
  2. The controller redeems an 8-character code with a device-key-signed JWT. Redemption is atomic and single-use, rate-limited per IP, user and code, and every failure returns the same error.
  3. The user compares the host's 64-hex TLS root fingerprint in a grid and ticks a checkbox.
  4. Pinned TLS, then a nonce challenge.
  5. If the controller holds a valid owner grant (API-signed, `cnf.jkt` bound), the host **approves automatically**. Manual approval only happens without a grant. The ADR says the host approves the exact device; the code is weaker than that.
- **Trust.**
  - `remote_device_trust` (on the host) and `remote_host_trust` (on the controller) are directional, with the pinned key in the primary key.
  - A changed key requires an explicit forget and re-pair.
  - A `generation` counter is bumped on revoke and carried in session credentials.
  - "Allow connections" (pause) is separate from per-device revoke and from account-level key revocation.
  - Terminal close codes are separate from retryable ones. An API outage never counts as a revocation, and permanent denial needs 3 confirmations spanning 5 min.
- **Transport.** No multiplexing: one outer WebSocket plus one TLS handshake per stream, capped at 8 per destination. Limits: 64 KiB chunks, 2 MiB commands, 32 MiB responses, 8 MiB backlog, 30 s no-progress kill.
- **Multi-host UI.**
  - One sandboxed **iframe per host**, chosen so they didn't have to thread a host variable through hundreds of reads.
  - The sidebar merges projects and chats keyed by `[environmentId, id]`, showing a globe icon and a muted host name.
  - A "Run on" picker on drafts.
  - Offline hosts are missing from the sidebar entirely (a gap), and there's no app-wide approval prompt.
- **Policy.** Owner only (org sharing is designed but not enforced). Remote sessions can't use native surfaces (open in editor, dev servers, computer use) or owner-only RPCs.

### T3 Code

- **No data relay.**
  - The "relay" is a control-plane Worker. Traffic goes over a Cloudflare Tunnel per environment, with TLS per hop and no end-to-end encryption.
  - `packages/contracts/src/relay.ts` is a REST API, not a frame format.
  - `RelayClientLedger` tracks orphaned `cloudflared` processes, not client connections.
- **Connect flow.**
  1. The client exchanges its token for a DPoP-bound one.
  2. The relay signs a 2-minute mint JWT (`jti`, nonce, `cnf.jkt`).
  3. The host checks it, writes replay markers by atomic create, issues a one-time credential bound to the client key, and signs its response.
  4. The client redeems the credential directly at the host.
- **Credentials.** Proofs live at most 5 minutes with 60 s skew allowed. A 401 from the relay marks the link revoked but keeps it, because clock skew causes false 401s. "Link complete" is written last.
- **Pairing codes.** 12 characters with no 0/O/1/I, consumed in one atomic `UPDATE`, optionally bound to a key. In device-approval mode, a verification code derived from the key thumbprint is shown.
- **Environments.**
  - Persistent `EnvironmentId`, plus `ScopedThreadRef{environmentId, threadId}` and `ScopedProjectRef`. These are used about 1,000 times; string keys are `env:id`.
  - One registry entry and one connection supervisor per environment.
  - The resolver *checks that the host's self-reported ID matches* before using a route.
  - An involuntary disconnect keeps cached state, and cached state is never shown as live.
  - Thread routes include the environment.
- **Recovery.**
  - One retry owner per environment. It probes the socket before replacing it, and resets backoff only after 30 s connected.
  - Streams resume with `afterSequence`, falling back to `snapshot-required`.
  - **Mutations are never replayed on reconnect.** Commands carry a `CommandId`, with host-side receipts and a per-thread outbox.

### What this means for Kune

1. A **data-plane relay with Noise end-to-end** is stronger than all three. None of them encrypts end to end through the operator's infrastructure: Zeron sends plaintext, T3 relies on TLS per hop, and Synara uses inner TLS through Cloudflare. A relay that carries data costs bandwidth, but Kune's traffic is mostly text events, and we avoid running tunnels for every device.
2. **Take from Zeron:** routing fields set by the relay, supersession with fencing, reserved control kinds, lazy per-connection host sessions with a caller tag, and two layers of liveness. **Avoid:** bearer tokens in the URL, checking auth only at upgrade, an unbound host role, not notifying clients on supersede, and a fake relay that diverges from the real one.
3. **Take from Synara:** directional trust keyed by the pinned key, generations, separate switches for pause, revoke and account removal, and retryable vs terminal close codes. **Avoid:** automatic approval that trusts the cloud's key binding, hex fingerprint comparison, polling for revocation, and hiding offline hosts.
4. **Take from T3:** scoped refs everywhere, checking the host's self-reported ID, one supervisor per host, health kept separate from freshness, sequence resume, and no replay of mutations.

---

## 2. What Kune already has

| Piece | Where | Status for remote |
| --- | --- | --- |
| `DeviceId`, name, static X25519 keypair | `identity` | ✅ Private key in the OS keychain, `device.key` (0600) as the fallback |
| Account sign-in, per-device sessions, `access_token()` with shared refresh | `account`, `server/src/auth` | ✅ |
| `devices` table keyed `(user_id, id)` with platform, version, last_seen, revoked_at | `server/migrations/0001` | ✅ Base exists. ⚠️ `exchangeCode` silently overwrites `public_key` and clears `revoked_at` |
| Host ↔ client only in protocol messages over `Connection` (mpsc pairs) | `host`, `client` | ✅ A remote transport only has to produce the same pair |
| `Transport` trait; framing and encryption "inside `connect`" | `client/src/transport.rs` | ✅ Only `TransportError::Io` today |
| Reconnect loop, resubscribe from `seq`, gap detection, host snapshot on every `Welcome` | `client` | ✅ Backoff has no jitter; no keepalive |
| Per-thread seq log, replay or snapshot (snapshot if an item is mid-stream), snapshot after 256/1024 messages of lag | `host` | ✅ This is exactly the recovery model we need |
| `RelayFrame` (`to`/`from` header), `split_message`, Noise IK constants, IK test | `protocol/src/relay.rs`, `tests/noise.rs` | ⚠️ Needs a redesign before freezing (§6) |
| `HostPath` (string, not `PathBuf`) | `protocol::model` | ✅ Already used for roots, attachments, `FileRef` |
| `SendMessage` refused while a turn runs or is pending | `host` thread owner | ✅ Partial guard against duplicates |
| `ResolveApproval` refused once already answered | `host` | ✅ Idempotent across controllers |

### Gaps the audit found

- **Single global client.** `client::init` sets one `GlobalClient`. `ThreadStore`'s `on_release` reaches it through `try_global`. Every UI crate calls `Client::global(cx)`: workspace, sidebar, thread_view, settings_ui. That's about 60 call sites, listed in Appendix A.
- **Keys with no host.**
  - `workspace::Location::{Thread(ThreadId), Draft(ProjectId)}`, the back/forward history, and `SavedTab` in `device.json`.
  - The sidebar's `Row`, its collapsed / expanded / icon / titling maps, and `ThreadViewEvent::Created`.
  - The settings UI's archived list and `OpenThreadHandler(ThreadId)`.
- **Tabs close on snapshot.** `Workspace::close_missing` closes tabs whenever the one store's snapshot lacks a thread. With several hosts, each tab must be judged only by its own host's snapshot, and never because its host is offline.
- **The UI reads the filesystem directly.**
  - File tree: `read_dir`, a `notify` watcher, create / rename / trash, and reveal.
  - `file_search`, which feeds the file tree and the `@` mention menu.
  - The add-project folder picker.
  - Attachments read local bytes and upload them. That is *correct* for remote hosts.
  - `HostPath → Path` conversions happen in `workspace::active_root`, `file_tree`, `thread_view::root` and the Providers page.
  - Project icons, attachment thumbnails and skills already go through the host.
- **Host config bypasses the protocol.** `harness_paths` is applied straight onto the in-process `Host`. That's fine as local-only configuration.
- **The host trusts `Hello.device_id`.** It logs it and never verifies it, and has no notion of who is calling.
- **No idempotency keys.** `CreateThread` and `SendMessage` have none, so a lost reply makes the outcome unknown.

---

## 3. Critique of the proposed architecture

The overall shape is right: one outbound WebSocket per device, an in-memory relay in the existing server, Noise IK end to end, the remote transport behind `Transport`, and a host-scoped client. I'd change the following:

1. **Make the relay connection a sibling of the host and client.** The diagram puts it under the local host. In practice one per-device `RelayLink` serves two roles:
   - *Incoming* channels are gated and bridged to `Host::connect_as(Remote{device})`.
   - *Outgoing* channels are what `RelayTransport` hands to a remote `Client`.
2. **Let the relay stamp the sender.** Replace the `to`/`from` header with a single `peer` field. The sender writes the destination, and the relay *overwrites it with the authenticated sender* before delivering. The forged-sender problem then can't happen, instead of being something the relay must remember to check. Also add a logical **channel ID** and an initiator bit, so A→B and B→A connections and parallel connections never collide (§6).
3. **The server can revoke trust but never grant it.**
   - The account directory is for *discovery* only.
   - Trust lives on the host, and is created only by approving a pairing whose short code, derived from the Noise handshake hash, matches on both screens. A compromised server that swaps a key in the directory produces different codes.
   - The server can still *revoke*: removing a device from the account is a deny-list the host applies.
   - This deliberately departs from Synara's automatic approval.
4. **Deliver revocations on the relay socket, with no polling.** Remote traffic can only arrive through the relay. So the relay sends the account's revoked keys in its `ready` message, *before it routes any frame*, and pushes new revocations live. A host that was offline learns about revocations before it can admit anyone. No leases or polling are needed.
5. **Route the filesystem through the host for local projects too.** Running the file tree, search and mentions through host commands for *every* host avoids two code paths. The in-process round trip is microseconds. Otherwise we'd maintain a local path and a remote path for the same features forever.
6. **Use client-generated IDs stored in the event log for idempotency, instead of a receipt table.**
   - `CreateThread { thread_id }` and `SendMessage { message_id }`: the host treats an ID it already has as success.
   - The thread's own log is the durable receipt, it survives restarts, and it costs no extra schema.
   - Nothing is retried automatically. The UI retries explicitly with the same ID.
7. **Build the multi-host client before the network.** The `Client::global` refactor is the largest and riskiest change, and it doesn't depend on networking. A debug-only second in-process `Host`, with its own identity and DB, lets us build and test the multi-host sidebar, tabs and ownership rules first. It also makes it easy to test that switching tabs never sends to the wrong host.
8. **Shard the relay by account when it grows.** All of an account's devices only ever talk to each other. Routing every socket of one account to the same instance (consistent hash on `user_id`) keeps the in-memory registry correct across many instances, with no Redis or pub/sub for routing. Presence for the directory API can come from Postgres `LISTEN/NOTIFY` later.
9. **Leave out:** CRDTs, nudges, offline message delivery, per-device tunnels, and `cloudflared`. Our event log and seq replay cover all of it. An "offline outbox" (§12) can come later as an explicit feature.

One honest constraint of item 3: **the first pairing needs someone at both machines**, to compare a 6-digit code. That's the one-time price of not trusting the server. See open question Q1.

---

## 4. Crate and module structure

```
crates/
  protocol/        + relay.rs v2 (frame, channel gate messages, SAS), + idempotency fields; fs commands in milestone 10
  remote/   (new)  no GPUI. RelayLink (WebSocket + control), Noise channels, mux and reassembly,
                   TrustStore, pairing state machine, RelayTransport, incoming acceptor
  devices/  (new)  GPUI state: Devices entity (directory, presence, link status, pending pairings,
                   trust list), directory REST calls; glue between remote and the UI
  client/          Hosts registry (local + remotes), Client per host, ThreadRef / ProjectRef
  host/            Caller (Local | Remote{device}), connect_as, policy checks, fs commands
  kune/            wires the identity, account token source, remote, devices and local host together
  workspace/ sidebar/ thread_view/ app_shell/ settings_ui/   host-scoped refs, Devices UI
  file_search/     core walk without GPUI, so the host can call it
server/src/
  relay/    (new)  socket.ts (upgrade, auth), registry.ts (account → device → socket), frames.ts,
                   presence.ts, limits.ts, control.ts (JSON control messages)
  devices/  (new)  api.ts (GET/PATCH/DELETE /api/devices), revocations
```

Why two new Rust crates:

- `remote` has to stay GPUI-free so a headless host can reuse it. It runs its own small tokio runtime thread, like `host`, and talks over channels.
- Settings, sidebar and app shell need an observable GPUI entity, which is `devices`.
- I'd rather not put pairing UI state into `account` (sign-in) or `client` (the protocol layer).

**New dependencies**

- `tokio-tungstenite`: WebSocket client, with rustls `ring` to match `ureq`.
- `snow`: moves from dev-dependency to dependency in `remote`.
- `sha2`: already a workspace dependency, for the SAS.
- Nothing new on the server: Bun has native WebSockets.

---

## 5. Server: directory, schema, REST

### Migration `0002_devices_remote.sql`

```sql
alter table devices add column accepts_remote boolean not null default false;
alter table devices add column renamed_at timestamptz;        -- name set by the user wins over re-sign-in

-- Keys the account has retired: removed devices, and old keys replaced by a new identity.
create table device_key_revocations (
    user_id uuid not null references users on delete cascade,
    device_id uuid not null,
    public_key text not null,
    reason text not null,                 -- 'removed' | 'key_replaced'
    revoked_at timestamptz not null default now(),
    primary key (user_id, device_id, public_key)
);
```

**Changes to `exchangeCode`**

- When the device's `public_key` changes, insert the old key into `device_key_revocations` with `key_replaced`. A new identity can never inherit trust.
- Keep `name` if `renamed_at` is set.

**Re-sign-in after removal**

- Signing in again on a removed device still reactivates it. That's the user proving account access, and it's needed to recover.
- Its *key*, however, stays in the revocations list. Hosts that trusted it must pair it again.

### Routes (Bearer)

| Route | Effect |
| --- | --- |
| `GET /api/devices` | This account's active devices: id, name, platform, version, public_key, created_at, last_seen_at, accepts_remote, `online` (from the relay registry), `current`. Mainly for the settings page on first load; live changes come over the relay. |
| `PATCH /api/devices/:id` | `{ name }` for any of your devices; `{ accepts_remote }` for the current device only. Pushes `device_updated` to the account's sockets. |
| `DELETE /api/devices/:id` | Remove from the account. Revokes its sessions and sets `revoked_at`, records the key revocation, kicks its relay socket (`4403`), and pushes `device_revoked` to every other socket of the account. A device can't remove itself this way; that's sign-out. |

**Presence**

- `online` means the device has a live relay socket in the registry.
- `last_seen_at` is written on connect and disconnect, and at most every 5 min while connected.

### Five different actions

| Action | Where | Effect |
| --- | --- | --- |
| **Sign out** | the device itself | Ends its session and closes its relay socket. Local trust stays, so signing in again reconnects with no re-pairing. Remote tabs go offline. |
| **Remove device** | any device, the account | Its sessions end. Its key is revoked account-wide, so **every host drops trust in it**. It must sign in again *and* be paired again. |
| **Allow incoming off** | the host | Closes all incoming channels and refuses new ones (`incoming_disabled`). Trust is kept. |
| **Revoke** | the host, per controller | Closes that controller's channels, tombstones its key locally (durable), and refuses it until it pairs again. |
| **Forget** | the controller, per host | Drops the pinned host key and closes the client. |

---

## 6. Relay wire protocol (v2)

One WebSocket per device:

```
GET /relay/v1
Authorization: Bearer <access token>
Sec-WebSocket-Protocol: kune-relay.2
```

- The token goes in a header, never the URL.
- The subprotocol is the relay version. An unknown version is rejected at upgrade with `426`.
- **Binary messages are data frames.** The relay reads only the header.
- **Text messages are JSON control messages** between a device and the relay.

### Data frame

```text
off  size
0    1    version = 2
1    1    kind: 1 Handshake | 2 Chunk | 3 Final | 4 Abort
2    1    flags: bit 0 = sender is the channel's initiator; other bits must be 0
3    1    reserved = 0
4    16   peer DeviceId    on send: the destination; on delivery: the relay-stamped sender
20   8    channel u64 BE   random, chosen by the initiator per connection attempt
28   …    payload ≤ 65 535 (Noise message)
```

- **Channel key** at each end: `(peer, channel, initiator?)`. A→B channel 7 and B→A channel 7 are different channels, so both directions work at once.
- **Channel IDs and stale frames.** Each connection attempt picks a fresh random channel ID. Frames for an unknown channel are dropped, except a `Handshake` with the initiator bit set, which opens one. So frames from before a reconnect are harmless.
- **Ordering and replay.**
  - Order: WebSocket over TCP, plus a single-threaded relay forwarding in arrival order.
  - Each `Chunk` and `Final` is one Noise transport message with an implicit, incrementing nonce, so reordered, replayed or dropped frames fail to decrypt. Any decrypt failure kills the channel, and the client reconnects with a new one.
- **Reassembly.**
  - `Chunk`s are appended until `Final`, with a cap of `codec::MAX_FRAME` (16 MiB) per message.
  - Channels are capped too: 16 incoming per controller device and 64 in total.
  - So reassembly memory is bounded at about 16 MiB × the number of channels mid-message. In practice only one big message per channel is in flight.
- **`Abort`** is an unauthenticated hint to drop a channel. The relay can drop traffic anyway, so the hint gives it no new power. There is no in-band goodbye: a host that revokes or disables incoming just closes the channel, and the controller's reconnect gets `Gate::Denied` with the reason.

### Noise

- Pattern: `Noise_IK_25519_ChaChaPoly_BLAKE2s`. The initiator is the controller; it needs the host's static key, either pinned or, the first time, from the directory.
- **Prologue:** `"kune-relay/2" ‖ account user_id ‖ initiator DeviceId ‖ responder DeviceId ‖ channel`. A frame re-routed to another device, account or channel fails the handshake. The relay version is included, so a downgrade is caught.
- Handshake payloads are empty. **Nothing is admitted on message 1**, because IK's first message can be replayed. The host admits a channel only after the initiator's first transport message decrypts, which proves the ephemeral key is live.
- Handshake timeout: 10 s.
- **Binding identities:**
  1. The host checks that the relay-stamped `peer` has a directory entry or pinned key equal to `get_remote_static()`.
  2. The bridge ignores `ClientMessage::Hello.device_id` and uses the authenticated peer. The `host` crate takes the caller from `connect_as`, not from `Hello`.
  3. The controller's `RelayTransport` fails the connection unless `Welcome.host_id` equals the device it dialed.
- **SAS:** `SHA-256("kune-sas/1" ‖ handshake_hash)`, first 4 bytes mod 1,000,000 → a 6-digit decimal shown as `482 913`. An attacker in the middle runs two separate handshakes, so the two screens show different codes. The chance of a match is 10⁻⁶ per attempt, and attempts are rate-limited.

### Channel gate (first encrypted messages)

These are `protocol::relay::{GateRequest, GateReply}` messages, JSON, before any `ClientMessage`:

```
C → H  Gate::Open { name, platform, app_version, protocol: ProtocolVersion }
H → C  Gate::Admitted
     | Gate::PairingRequired          (unknown key, incoming enabled)
     | Gate::Denied { reason }        (revoked | incoming_disabled | identity_changed | rate_limited | incompatible)
C → H  Gate::PairingRequest           (after PairingRequired; both sides now show the SAS)
H → C  Gate::Paired | Gate::Denied { reason: "declined" | "expired" }
then:  ClientMessage / HostMessage, exactly as over the in-process connection
```

### Control messages (JSON text)

**Relay → device**

- `ready { device_id, epoch, devices: [DirectoryEntry], revoked_keys: [{device_id, public_key, revoked_at}] }`. Sent first. No data frame is routed to this socket before `ready`.
- `presence { device_id, online, epoch, accepts_remote }`. `epoch` increases with each new socket for that device. A peer whose epoch changed has lost every channel with you.
- `device_updated { entry }`, `device_revoked { device_id, public_key }`.
- `undeliverable { peer, channel, reason: "offline" | "unknown_device" | "busy" }`.
- `channel_reset { peer, channel }`. The relay dropped frames because of backpressure.
- `going_away { retry_after_ms }`. Sent before a server restart.

**Device → relay:** none needed in v1. Data frames and WebSocket pings are enough, and `accepts_remote` changes go through REST.

### Close codes

| Code | Meaning | Client reaction |
| --- | --- | --- |
| `1001` / `4500` | Server restarting | Reconnect with jitter |
| `4401` | Session ended or token invalid | Refresh the token once; if rejected, signed out |
| `4403` | Device removed | Stop; show "Removed from account" |
| `4409` | Superseded by a newer socket for this device | Don't fight it: back off for 60 s and log (normally a cloned identity) |
| `4408` | Heartbeat timeout | Reconnect |
| `4413` / `4429` | Frame too large / rate limited | Reconnect with backoff; a bug if it repeats |

---

## 7. Relay server

`server/src/relay/` uses Bun's native WebSocket server through Hono's Bun adapter. Every piece is a small module with no I/O in its core, so the registry can later move behind an interface.

- **Upgrade.**
  - Parse the bearer, then `authenticate()`, which gives `{sessionId, user, device}`.
  - Check the subprotocol, and that the device isn't revoked.
  - Socket data is `{userId, deviceId, sessionId, epoch, buckets}`.
- **Registry.** `Map<userId, Map<deviceId, Socket>>`. Routing looks up the sender's *own account* map only, so cross-account routing can't be expressed.
  - Same device ID in two accounts: two separate maps.
  - A new socket for the same `(user, device)` closes the old one with `4409` first. Late frames from the old socket are fenced with `socket !== registry.current(user, device)`. Peers get `presence` with the new epoch, which tells them every old channel is dead. This avoids Zeron's silent-supersede bug.
- **Routing.**
  1. Parse the header. Reject a bad version, kind, reserved bits or size by closing with `4413`.
  2. Find the destination in the same account. If missing, send `undeliverable`.
  3. Rewrite `peer` to the sender's device ID.
  4. Send.
- **Backpressure.**
  - Bun's `ws.send` reports backpressure and `getBufferedAmount()` gives the queue size. If the destination is above 8 MiB, drop the frame and send `channel_reset` to both ends.
  - Recovery is cheap because clients resubscribe from `seq`. Requests in flight fail, and idempotency covers them (§10).
  - Inbound: a token bucket per socket of 4 MiB/s, burst 16 MiB, 2,000 frames/s.
  - Handshake frames: 30 per minute per (sender, peer).
  - At most 32 sockets per account.
- **Heartbeat.**
  - Clients send WebSocket pings every 20 s. Bun's `idleTimeout: 60`, with server pings on, closes dead sockets.
  - The end-to-end layer is separate: the client sends a `Ping` on each channel (§9).
- **Session revalidation.**
  - Logout, device removal and a new sign-in on the same device (which ends earlier sessions) call `registry.kickSession(sessionId)` directly, since it's the same process.
  - Every 5 minutes each socket's session is checked again (revoked, or refresh expired), as a backstop.
  - The access token's own 1-hour expiry doesn't close the socket. The *session* is what's authorized.
- **Presence.**
  - Connect and disconnect broadcast `presence`, update `last_seen_at`, and fill the directory's `online`.
  - Disconnect cleanup: remove from the registry, send `presence offline`. There's no per-channel state to clean, because the relay keeps none.
- **Stores nothing:** no payloads, no channel tables. Only counters and the registry, in memory.
- **Restart.** Send `going_away`, close with `1001`. Clients reconnect with full jitter (0–5 s) to avoid a thundering herd.
- **Multi-instance later.** Shard by `user_id` (a sticky route from a consistent hash), and fan out presence or revocations via Postgres `LISTEN/NOTIFY`. Only the registry module changes.

---

## 8. Pairing and trust model

### Local stores (in `remote`, a `remote.json` next to the identity, atomic writes like `identity`)

```
trusted_controllers: [{ device_id, public_key, name, platform, approved_at, generation, last_connected_at }]
revoked:             [{ device_id, public_key, revoked_at, source: "local" | "account" }]   // tombstones
known_hosts:         [{ device_id, public_key, name, platform, paired_at, connect: bool }]  // hosts I control
settings:            { accept_incoming: bool }   // defaults to false
```

These are keyed by `(device_id, public_key)`, so a key change is a different identity and never matches.

**As built (milestone 7):** no tombstones and no `generation`. Revoking removes the controller's entry, durably, so it must pair again; pairing is the only way back in either way. An account revocation counts when its `revoked_at` is at or after the controller's `approved_at` (the gate then drops the entry), and approving sets `approved_at` to after any revocation of that key, even with the host's clock behind the server's. Remote harness sign-in is refused (`Forbidden`) rather than flagged.

### Flow

1. Both devices are signed in to the same account. On the host, **Settings → Devices → "Allow other devices to connect"** turns on. This sets `accept_incoming` locally and `accepts_remote` on the server, which is a discovery hint only.
2. On the controller, *Your devices* lists the host as online and accepting. Click **Connect**.
3. The controller opens a channel with IK, using the host's key: the *pinned* key if paired, otherwise the directory key. It sends `Gate::Open`.
4. The host's gate checks, in order:
   1. `accept_incoming`; if off, `Denied(incoming_disabled)`.
   2. Is the key in tombstones, or in the relay's `revoked_keys` with a `revoked_at` after the controller was approved? If so, `Denied(revoked)`. (A removed device that signs in again keeps its key, which stays in `revoked_keys`; pairing it again must still work.)
   3. Does the peer's directory key match the Noise static key? If not, `Denied(identity_changed)`.
   4. Is `(device_id, key)` in `trusted_controllers`? If so, `Admitted`.
   5. Otherwise `PairingRequired`.
5. The controller sends `PairingRequest`. The host shows an app-wide **approval dialog**: "*MacBook Pro* wants to control this computer", with the 6-digit code and a note to check that MacBook Pro shows the same code, plus **Deny** / **Approve**.
   - The controller shows the same code in its row: "Approve on Gaming PC · code 482 913", with **Cancel**.
   - One pending request per controller. A declined request blocks that device for 5 minutes, and the request expires after 2 minutes.
6. **Approve** writes the trusted controller (generation + 1) and sends `Paired`. The controller pins the host key in `known_hosts`. The *same channel* then continues to `Hello` / `Welcome`.
7. From then on the controller reconnects automatically: pinned key, `Admitted`, with no prompt.

### Key changes

- A pinned host whose directory key changed shows "Gaming PC's identity changed. Forget and pair again". The controller never dials with the new key on its own.
- A controller with a new key fails trust and appears as a new pairing request. Its old key is in the account's revocations (`key_replaced`).

### Directionality

- A trusting B (A is a host with B as controller) says nothing about B trusting A.
- Both directions can be active at once: separate channels (initiator bit) and separate stores.

### How revocation reaches the host

| Path | How |
| --- | --- |
| Host revokes locally | Tombstone written first, then the channels closed; reconnecting gets `Denied(revoked)`. Survives restarts. |
| Account removes the device | Server → `device_revoked` to every online socket. The host adds it to tombstones (`source: account`), then closes channels. |
| Host was offline at the time | Its next relay socket gets `revoked_keys` in `ready`, applied before any routing. There's no other way in, so there's no readmission window. |
| Controller forgets a host | Pin removed; the host keeps its trust until revoked there (shown as "last connected …"). |

### What remote access permits (enforced on the host)

- A paired controller is treated as **the owner, remotely**. It may use every protocol command, because an agent with tools is equivalent to shell access anyway, and pretending otherwise would be misleading.
- `host::Caller` (`Local | Remote { device_id }`) comes from `Host::connect_as`. The policy table lives in `host/src/policy.rs` with a test per row:
  - **Local only, never in the protocol:** trust management (pair, revoke, `accept_incoming`), harness binary paths, identity.
  - **Remote allowed, flagged in the UI:** harness `SignIn`. The OAuth callback goes to the host's loopback, so for Claude Code it can only finish on the host. We show "Sign in on Gaming PC" instead of opening the browser locally (Q2).
  - **Filesystem:**
    - Reads and mutations only inside a project root or worktree, checked by canonicalizing and rejecting symlinks that escape.
    - `BrowseFolders` lists *directory names* anywhere, which is needed to add a project.
    - `GetAttachment` is limited to `attachments_dir`, as today.
  - **Denied for remote callers:** anything that opens a native window or app on the host. There are no such commands yet; this is a rule for future ones like `OpenInEditor`.

---

## 9. Rust transport (`remote`)

```
RelayLink (one per device, its own tokio thread)
  ├─ socket loop: connect(token) → ready → frames/control; ping 20 s; reconnect with full-jitter
  │  backoff 0.5 s → 30 s, reset after 60 s stable; immediately on token change; stop on 4401/4403
  ├─ outgoing: open_channel(peer, host_key) → Channel   (used by RelayTransport)
  ├─ incoming: Acceptor callback (gate → Host::connect_as) per admitted channel
  └─ events: LinkStatus, Presence, Directory, Revoked, PairingRequest (→ devices crate → GPUI)

Channel = Noise TransportState + reassembly + two mpsc pairs (ClientMessage / HostMessage)
```

- **`RelayTransport { link, peer }` implements `client::Transport`** (in the app's glue: `client` is a GPUI crate, `remote` isn't; `remote` offers `Link::dial`). `connect()`:
  1. Waits for the link to be `ready` (with a timeout).
  2. Fails fast with `TransportError::Offline` if presence says the peer is offline.
  3. Opens a fresh channel, does the handshake and the gate.
  4. Returns a `client::Connection`.

  Terminal failures stop the client's retry loop: `TransportError::{Unauthorized(Revoked|Declined), IdentityChanged, Incompatible, SignedOut}`.
- **One retry owner per layer.**
  - `RelayLink` owns socket retries.
  - `Client::run` owns channel retries, with jittered backoff capped at 30 s for remote clients.
  - `Client::reconnect_now()` is triggered by link `ready` and by peer `presence online`, so a reconnect waits for a signal instead of a blind timer.
- **Keepalive.** `Transport::keepalive() -> Option<Duration>`: `None` in process, 15 s for relay.
  - The client sends `ClientMessage::Ping`. If no `Pong` arrives within 10 s, the connection is closed and goes through the normal reconnect.
  - This catches the zombie case of a live relay with a dead or asleep host.
  - The socket-level silence check catches a stalled link.
- **Sleep and wake.** A wall clock jumping against the monotonic clock by more than 10 s means the machine slept. The link reconnects at once instead of waiting for a ping timeout.
- **Host side.**
  - Each admitted channel calls `host.connect_as(Caller::Remote{device})`. Two bridge tasks run decrypt → decode → `tx` and `rx` → encode → split → encrypt.
  - The host's existing 256-capacity channels, and its snapshot-on-lag behaviour, act as backpressure.
  - Multiple controllers mean multiple channels, which means multiple independent host connections.

---

## 10. Reconnection, consistency, idempotency

- **Recovery uses only what exists today.**
  1. A new channel, then `Hello` / `Welcome`.
  2. The host stream gets a fresh snapshot.
  3. Each open thread resubscribes with `since: Some(seq)`.
  4. The host replays the missing events, or sends a snapshot if an item is mid-stream or the replay isn't possible.
- **No mutation is ever retried automatically.** A request that fails with `Disconnected` or `Timeout` has an *unknown* outcome.
- **Idempotent commands (protocol 0.17, `#[serde(default)]`).**
  - `CreateThread { thread_id: Option<ThreadId> }`. The draft generates the ID. The host returns the existing thread if that ID already exists in the same project, and answers `InvalidState` if it's in another project.
  - `SendMessage { message_id: Option<ItemId> }`. The `UserMessage` item uses this ID. If an item with the ID already exists in the thread, the host answers `Ok` and does nothing. This is durable because the item is in the event log.
  - Already idempotent: `ResolveApproval` (pending check), `Interrupt`, `StopThread`, `Rename` / `Archive` / `Pin` (same state = no-op).
  - `UploadAttachment` duplicates are harmless.
  - `CreateProject` on an existing root keeps returning `InvalidState`. The UI treats that as "already added".
- **UI flow for an unknown outcome.**
  1. The composer keeps the message as "Sending…".
  2. After resubscribing, if the thread contains `message_id`, it's marked sent.
  3. Otherwise the composer offers **Retry**, which sends the same `message_id`, so it's safe.
- **Failure handling.**

| Failure | Behaviour |
| --- | --- |
| Network drop / sleep / network change | Ping timeout or wake detection, link reconnect, `presence` / `ready`, clients `reconnect_now`, resubscribe |
| Relay restart | `going_away`, jittered reconnect. Hosts can't admit channels until `ready`. Clients show "Reconnecting" |
| Access token expired | Doesn't affect an open socket. The next connect refreshes through `account` |
| Account sign-out | Socket closed (`4401`). Remote clients go `Disconnected(SignedOut)`. Local keeps working. Trust kept |
| Host shutdown | Channel closes, `presence offline`. Client shows "Gaming PC is offline", tabs stay |
| Superseded socket | Peers see the new epoch and drop old channels, then reconnect |
| Slow consumer | Host-side snapshot on lag (existing). Relay `channel_reset`, then reconnect plus resubscribe |
| Protocol mismatch | `Gate::Denied(incompatible)` or `VersionMismatch` → terminal "Update Kune on Gaming PC" |
| Reconnect races | A new channel ID per attempt, and old channels dropped by epoch. `ThreadStore` ignores pre-snapshot events (existing) |

---

## 11. Multi-host client state

**`client` crate**

- `Hosts` replaces `GlobalClient`:
  - `Hosts::local(cx) -> Client`, `Hosts::get(host_id, cx) -> Option<Client>`, `Hosts::all(cx)`.
  - `add_remote(device, transport)` / `remove`.
  - It emits `HostsEvent::{Added, Removed}`.
- `Client` gains `host_id()` (known up front: the local identity, or the dialed device) and `is_local()`.
- `ThreadStore`'s release goes through the owning `Client`'s weak `Inner`, not through a global.
- `ThreadRef { host: DeviceId, thread: ThreadId }` and `ProjectRef { host, project }` are client-side types (serde), since the wire never needs them.

**Binding to the owning host**

- **`ThreadView` holds its `Client`** from construction. Every operation uses `self.client`, and async tasks capture the handle, so a reply can't run against another host after a tab switch. This covers drafts, send, interrupt, approvals, model and config, skills, attachments, auto-title and generate-title.
- **`workspace`:**
  - `Location::{Thread(ThreadRef), Draft(ProjectRef)}`, and the history holds refs.
  - `close_missing` runs *per host*, only on that host's own snapshot, and never because the host disconnected.
  - `SavedTab` gains `host_id` (missing means local, for compatibility). Remote tabs restore as soon as that host's store loads. Until then, or while offline, the tab shows "Gaming PC is offline" instead of being dropped.
- **`sidebar`:** rows and maps keyed by refs. One section per host, from `Hosts`.
- **`settings_ui`:**
  - Providers gets a host switcher, shown only with more than one host.
  - Archived is grouped by host.
  - `OpenThreadHandler(ThreadRef)`.
- **Settings stay mostly global.**
  - `starred_models`, `default_harness`, `default_access` and `text_generation_model` remain global preferences.
  - The text generation model runs on the *thread's* host, falling back to that host's default if it lacks that harness.
  - `harness_paths` stays local-host config.
- **Local-only stays unchanged.** With no remote hosts, `Hosts` holds one client and every view renders exactly as today.

---

## 12. UX

### Settings → Devices (new category; existing settings rows, switches and menus)

- **This device**
  - Name (editable; updates the server).
  - Platform.
  - **Allow other devices to connect** (switch, off by default).
  - Status: *Connected to Kune* / *Connecting…* / *Offline* / *Sign in to use devices*.
- **Your devices** (account directory)
  - Each row: platform icon, name, a dot (filled = online, hollow = offline), "Last seen 5m ago" or "Remote access off", version.
  - Actions: **Connect** / **Disconnect**, plus a `⋯` menu with Rename and Remove from account (with a confirm dialog explaining that hosts will drop trust).
  - A pairing in progress replaces the action with "Approve on *Gaming PC* · 482 913" and **Cancel**.
  - Identity changed: a warning row with **Forget**.
- **Can control this computer** (trusted controllers): name, "Connected" or "Last connected 2h ago", and **Revoke**.

### Approval dialog

An app-wide `ui::Modal` opened by `app_shell` from `Devices` events, even when settings is closed:

- Device name and platform.
- The 6-digit code in Geist Mono.
- The line "Make sure *MacBook Pro* shows the same code".
- **Deny** / **Approve**, with Approve not the default focus.
- It expires and closes after 2 minutes.

### Sidebar

- **One host:** exactly as today.
- **More than one host:** collapsible host headers ("This Mac" first, then remotes in directory order). Each header has the name, an online dot, and a menu with New thread, Add project…, Disconnect and Device settings.
- **Offline host:** collapsed by default. Its projects and threads are muted. Actions that need the host are disabled. Already-loaded state stays readable.
- **Add project on a remote host:** a folder browser popover backed by `BrowseFolders`. The local folder picker is used only for the local host.

### Tabs and thread view

- Remote tabs get a small device glyph, and the tooltip says "on Gaming PC".
- The thread header shows "Gaming PC" next to the project.
- Offline: the existing `connection_banner` becomes per host ("Gaming PC is offline · Reconnecting…"). The composer stays editable, and the draft is kept, but **Send** is disabled.

### New thread

- The selected project decides the host. `NewThread` and the draft's harness, model and skills all come from that host's store.
- No separate "Run on" picker is needed, because a project belongs to one host.

---

## 13. Remote filesystem

New commands, all *scoped* and checked on the host. The client sends `HostPath`s or project-relative strings, never local paths.

| Command | Reply | Scope |
| --- | --- | --- |
| `ListDirectory { project_id, path: String, show_hidden }` | `Entries { entries: [{ name, kind, hidden }] }` | Inside the project or worktree root |
| `SearchFiles { project_id, query, show_hidden, limit }` | `FileMatches { paths, hidden, truncated, incomplete }` | Same; reuses `file_search::find` (split from GPUI) |
| `ReadFile { project_id, path, max_bytes }` | `FileData { media_type, data, truncated }` | Same; for future file previews |
| `CreateEntry / RenameEntry / TrashEntry { project_id, path, … }` | `Ok` | Same; `trash` runs on the host |
| `BrowseFolders { path: Option<HostPath> }` | `Folders { path, parent, folders }` | Anywhere, directory names only (home if `None`) |
| `Stream::Files { project_id }` (subscribe) | `FilesChanged { project_id, paths }` | Watcher on the host (moves `notify` out of `app_shell`) |

- **File tree, mentions and search go through the host for local projects too**, the unification in §3. "Reveal in Finder", "Open" and "Copy path" stay local-host only. They're hidden for remote hosts, because a remote path means nothing locally.
- Path rules: `HostPath` stays a string end to end. A Windows host returns `C:\…`, and a macOS controller never converts it to `PathBuf`. Relative paths use `/` on the wire, and the host joins them natively.
- **Attachments are already right.** The controller reads its *local* file and uploads it to the thread's host. The 10 MiB cap means about 14 MiB of base64, so about 220 relay frames on one channel; other traffic on that channel waits behind it, which is acceptable in v1.

---

## 14. Security boundaries and threat model

| Adversary | Can | Cannot |
| --- | --- | --- |
| Relay or server operator, or a compromised server | See who talks to whom, when, and how much. Drop, delay or reset traffic. Remove devices (deny-list). Put a wrong key in the directory | Read or alter traffic (Noise). Create trust (SAS). Replay into an admitted session (nonces) |
| Network attacker | See TLS metadata | Anything more (TLS plus Noise) |
| Stolen access or refresh token | Connect to the relay as that device: presence, DoS of that device's socket | Pass a Noise handshake (needs the device private key) |
| Stolen device private key plus account session | Act as that controller towards hosts that trust it | Survive *Remove device* or a host *Revoke* |
| Another account | — | Route to your devices (registry is per account; prologue includes `user_id`) |
| Compromised trusted controller | Full control of the host, like an owner | Change trust or remote settings on the host; read files outside projects except folder names |

**Limits**

- Frame ≤ 64 KiB, message ≤ 16 MiB.
- Rate buckets per socket; handshake and pairing-request limits.
- One pending pairing per controller, and a cooldown after a decline.
- Gate messages are decoded with strict length limits.

**Private keys**

- `device.key` is 0600 today. On Windows it relies on the profile ACL.
- **Before shipping remote access:** move it to the OS keychain (`keyring`, already a dependency). Keep the file as a fallback for headless Linux, and migrate once.

---

## 15. Testing strategy

**Protocol** (`protocol/tests`)

- Frame v2 encode and decode pinned byte for byte, including reserved bits, bad version or kind, and oversize.
- Gate JSON pinned.
- SAS derivation vectors.
- Prologue binding: a handshake fails across a different channel, account or peer.
- An IK handshake replayed doesn't admit.

**Server** (`server/test/relay.test.ts`, real `Bun.serve` plus WebSocket clients against `TEST_DATABASE_URL`)

- Two devices in one account route correctly.
- A different account gets `undeliverable` (`unknown_device`).
- The same device ID in two accounts stays isolated.
- The delivered `peer` is always the authenticated sender.
- Malformed and oversized frames close the socket.
- A superseded socket gets `4409`, and peers get the new epoch.
- Logout, removal and re-sign-in kick the socket.
- `ready` carries `revoked_keys`.
- Backpressure triggers `channel_reset`.
- Rate limits.
- Presence and `last_seen_at`.
- Directory REST: account scoping, rename, `accepts_remote`, removal.
- A key change records a revocation.

**`remote` crate** (Rust; an in-process `FakeRelay` with *exactly* the server semantics, plus the shared frame vectors)

- Mux with many channels in both directions.
- Chunk reassembly and its cap.
- Stale-channel frames dropped.
- Handshake timeout; wrong key; directory key mismatch.
- Gate paths: admitted, pairing, declined, revoked, incoming disabled, identity changed.
- Revocation while connected closes the channel.
- Revocation while offline is applied from `ready` before admission.
- Trust survives a restart (reload `remote.json`).

**Relay conformance** (`remote/tests/real_relay.rs`)

- Runs the same scenarios against the real Bun server when `KUNE_RELAY_TEST_URL` is set, and is skipped otherwise.
- This stops the fake relay drifting from the real one, the bug Zeron has.

**Host**

- A `policy.rs` table test.
- Filesystem scoping: `..`, absolute paths, symlink escapes, Windows drive letters.
- Idempotent `CreateThread` and `SendMessage`, including across a host restart.

**Client, workspace, thread_view** (`#[gpui::test]`)

- `Hosts` with two in-process hosts.
- `ThreadRef` tabs, and restore with an offline host.
- Switching tabs mid-request sends to the right host.
- `close_missing` per host only.
- A disconnected host leaves tabs and drafts in place.
- Send with an unknown outcome, then Retry deduplicates.

**End-to-end milestone** (`kune/tests/remote.rs` or `remote/tests/e2e.rs`)

1. Two `Host`s (FakeHarness, temp dirs, separate identities).
2. Both signed in to one test account.
3. Both connected to the relay.
4. Paired, with the SAS checked on both sides.
5. The remote project is visible.
6. `CreateThread` remotely.
7. `SendMessage`.
8. Deltas stream in.
9. The controller channel is killed mid-generation; generation continues on the host.
10. Reconnect, and the final `ThreadState` equals the host's.
11. Revoke, and connections fail with `Unauthorized(Revoked)`.

The test runs against `FakeRelay` always, and against the real server when available.

---

## 16. Implementation milestones

I suggest one change to the order: the multi-host client comes early, using a second in-process host. Each milestone builds, passes its tests and is reviewable alone.

1. **Protocol groundwork.** Relay frame v2, `Gate`, SAS, relay control messages, the idempotency fields, protocol 0.17 (filesystem command types move to milestone 10, next to their implementation). Tests: wire, noise, SAS.
2. **Multi-host client core.** `Hosts`, `ThreadRef` / `ProjectRef`, `ThreadView` owning its `Client`, workspace locations and `SavedTab.host_id`, per-host `close_missing`, sidebar refs. Also a debug-only second in-process host (`KUNE_DEBUG_SECOND_HOST=1`). Tests: gpui multi-host.
3. **Host caller and policy, plus idempotency.** `connect_as`, the `Caller` policy table, `CreateThread.thread_id`, `SendMessage.message_id`, and the composer's Retry flow.
4. **Server directory.** Migration 0002, `/api/devices`, key-change revocations. Tests: bun.
5. **Relay server.** `server/src/relay/*`. Tests: bun relay.
6. **`remote` crate.** `RelayLink`, channels, `RelayTransport`, the acceptor, `FakeRelay`. Tests: unit plus conformance.
7. **Trust and pairing.** `TrustStore`, the gate, revocation handling, the `devices` crate, wiring in `kune` (token source, acceptor → `connect_as`).
8. **Devices UI.** Settings → Devices, the approval dialog, controller pairing states.
9. **Sidebar host grouping, remote tabs, offline states, remote new threads, the remote add-project folder browser.**
10. **Remote filesystem.** Commands, `file_search` split, file tree / mentions / watcher through the host.
11. **Resilience and the end-to-end milestone.** Keepalive, wake detection, `reconnect_now`, terminal errors, the e2e test, the key moved to the keychain, docs and AGENTS.md.

---

## 17. Tradeoffs and open questions

**Tradeoffs we're accepting**

- **Relay bandwidth runs through our server.** Fine for text events. Attachments are capped at 10 MiB. P2P or LAN can come later behind the same `Transport` and the same Noise trust.
- **Head-of-line blocking within one channel** for big messages. Acceptable in v1; a separate bulk channel can come later.
- **The relay sees metadata** (pairs, timing, sizes). Unavoidable for a relay.
- **First pairing needs both machines present.** That's the cost of not trusting the server.
- **No offline delivery.** A message to an offline host fails visibly and stays in the composer.

**Decisions** (2026-12-17: the recommendations below were accepted, and Q6 means a per-account byte budget from day one)

- **Q1. Pairing strictness.** Should we only allow approval with SAS comparison (recommended)? Or also offer "Approve without comparing codes", which trusts the account directory the way Synara does, for when you're away from the host? That option is weaker: a compromised server could then pair a device.
- **Q2. Harness sign-in on a remote host.** Should we disable it remotely and show "Sign in on Gaming PC" (recommended for v1)? Or try device-code flows where the CLI supports them (Codex)?
- **Q3. Offline cache.** Should a remote host's last `HostSnapshot` be persisted locally, so the sidebar shows its projects after a restart while it's offline? My recommendation: not in v1; show the host header as offline with no projects.
- **Q4. Filesystem unification.** OK to route the *local* file tree, search and mentions through host commands as well (recommended), rather than keeping direct filesystem access for local projects?
- **Q5. Keychain timing.** Should moving the private key to the OS keychain block the first remote release (recommended), or follow right after?
- **Q6. Relay bandwidth limits.** Do you want a per-account byte budget from day one, given where the server is hosted?

---

## Appendix A: single-host call sites to migrate

- **client** (`client.rs`): `init`/`GlobalClient`/`Client::global` (45–92), `on_release` via the global (110–113), single `host_store` (644–653).
- **kune** (`local_host.rs`): `LocalHost` global, `client::init(InProcessTransport)`, `harness_paths` applied to the local host only (stays).
- **workspace** (`workspace.rs`):
  - `Location` (16–20), `Tab` history (25–32), `host_store` (74, 104–108).
  - `active_root` (137–150), `open_thread` (181), `new_thread` (201), `travel` (294–318), `create_view` (385–399).
  - `ensure_tab`/`project_of` (507–537), `close_missing` (561–595), `restore`/`save` (599–663).
  - `tab_bar.rs` 384–416.
  - `settings/src/device.rs` 78–105 (`SavedTab`).
- **sidebar** (`sidebar.rs`):
  - `Row` (38–43) and the maps (131–149).
  - `Client::global` at 155, 232, 467, 522, 1095, 1118, 1128.
  - `selected_project` (256), `rows` (267), `connection_status` (930).
  - Also `lib.rs` `add_project` (25–51) and `thread_card.rs` 21.
- **thread_view** (`thread_view.rs`):
  - `ThreadTarget` and the `Created` event (55–80), `build` (296).
  - `open` (449), `root` (651), `start_thread` (837), `send_to` (881), `upload` (1030), `load_thumbnail` (1106).
  - `interrupt_turn` (1248), `answer` (1261), `list_skills` (1485), `set_config` (1612), `stop_session` (1642).
  - `connection_banner` (1892), `auto_title`/`generate_title`/`text_generation_model`/`rename` (2213–2303).
- **settings_ui**:
  - `lib.rs` `OpenThreadHandler`; `view.rs` 53.
  - `archived.rs` 16–92.
  - `providers.rs` 20–52, 200, 374–431, 623 (and 443–505 `binary_row`, which stays local).
  - `categories.rs` 618–673.
- **Filesystem in the UI:**
  - `app_shell/src/file_tree.rs` (`read_dir`, `notify`, create/rename/trash, reveal, copy path).
  - `file_search` (`search`, `search_with_hidden`).
  - `thread_view/src/mention_menu.rs`.
  - `thread_view.rs` 380–382 (`root → PathBuf`).
  - `sidebar/src/lib.rs` 26 (folder picker).
  - `settings_ui/src/providers.rs` 452 (`HostPath::as_path`).
