# server

Backend for kune.codes: accounts, desktop sign-in, the account's device directory and the relay between its devices so far. Bun + Hono, in `server/`, Postgres through `Bun.sql`. Entry point: `server/src/index.ts`.

## Commands

Run from `server/`:

```sh
bun install         # install dependencies
bun run dev         # watch mode (bun --hot); applies migrations on start
bun run start       # run once
bun run migrate     # apply migrations only
bun run test        # tests (needs TEST_DATABASE_URL; drops and recreates its schema)
bun run typecheck   # bun check
bun fmt             # format
```

Listens on `PORT` (default `8787`).

## Configuration

Environment, from `server/.env` locally (gitignored):

| Variable | |
| --- | --- |
| `DATABASE_URL` | Postgres URL. Required. Local dev: database `kune_dev`. |
| `TEST_DATABASE_URL` | Database the tests wipe. Local: `kune_test`. |
| `PUBLIC_URL` | Where the server is reached, for OAuth and email links. Default `http://localhost:8787`. |
| `GITHUB_CLIENT_ID`, `GITHUB_CLIENT_SECRET` | GitHub OAuth app; callback `{PUBLIC_URL}/auth/github/callback`. Without them the GitHub button is hidden. |
| `RESEND_API_KEY` | Sends sign-in emails through Resend. Without it the link is printed to the console. |
| `EMAIL_FROM` | Default `Kune <login@kune.codes>`. |

## Layout

| Path | |
| --- | --- |
| `src/index.ts` | Loads config, migrates, serves the app and the relay's WebSocket; on SIGINT / SIGTERM tells relay sockets it's going away |
| `src/app.ts` | `createApp(sql, config, mailer, relay)`: the routes (tests use it directly) |
| `src/db.ts` | `connect`, `migrate` |
| `src/auth/web.ts` | Browser pages: desktop sign-in, GitHub, email links |
| `src/auth/api.ts` | `/api/auth/*` JSON, `requireAuth` middleware |
| `src/auth/accounts.ts` | Users, codes, sessions, tokens, key revocations |
| `src/devices/api.ts` | `/api/devices`: the account's device list, rename, `accepts_remote`, removal |
| `src/relay/relay.ts` | `createRelay(sql, { limits?, revalidateMs? })`: the upgrade, the socket handlers, routing, presence, and what the REST side tells it (`deviceChanged`, `deviceRemoved`, `signedIn`, `sessionEnded`) |
| `src/relay/frames.ts` | The frame header: parsing it, stamping the sender |
| `src/relay/registry.ts` | Live sockets by account, then device |
| `src/relay/limits.ts` | `Limits` and their defaults, `TokenBucket` |
| `src/auth/pages.ts`, `src/auth/pages.css` | Browser sign-in pages use the system color preference and Kune's light and dark themes. Keep the repo's `assets/` directory alongside `server/` for the themes, logo, icons and Geist fonts. |
| `migrations/` | `NNNN_name.sql`, append-only |

## Database

Migrations in `migrations/` run in name order, once each, recorded in `schema_migrations`, all in one transaction under an advisory lock. Never edit a migration that has shipped; add a new one.

- `users` (email unique, lowercased), `identities` (`provider` + `subject` → user; `github` by GitHub user ID, `email` by address). A sign-in with a verified email matching an existing user links to that user.
- `devices`: keyed by `(user_id, id)`. Device IDs aren't secret, so a device is only unique within its account. `accepts_remote` (default false) is the device saying it takes connections from the account's other devices, a hint for their device list; the device itself decides whom it admits. `renamed_at` is set when the user renames it, and then signing in again keeps that name instead of the one the device sends.
- `device_key_revocations`: `(user_id, device_id, public_key)` with `reason` (`removed`, `key_replaced`) and `revoked_at`. The account's retired device keys: hosts drop trust in them. Signing in with a new key retires the device's old one (`key_replaced`), so a new identity never inherits the old one's trust. Removing a device retires its key (`removed`); signing in again brings the device back, but the key stays retired, so hosts that trusted it must pair it again. A key retired again gets the new `revoked_at`.
- `sessions`: one per signed-in device; tokens stored as SHA-256 hashes.
- `auth_requests`, `auth_codes`, `email_tokens`: short-lived sign-in state.

## Routes

- `GET /health` → `{ "ok": true }`

### Desktop sign-in (browser)

1. `GET /auth/desktop?code_challenge&code_challenge_method=S256&redirect_uri&state`: the app opens this. `redirect_uri` must be `http://127.0.0.1|localhost|[::1]:<port>/callback`. Stores the request (15 min) and redirects to `/auth/sign-in?request=…`.
2. `GET /auth/sign-in`: "Continue with GitHub" and an email form.
3. GitHub: `GET /auth/github?request` → GitHub (state also in an httpOnly cookie) → `GET /auth/github/callback`. Uses the account's primary verified email.
4. Email: `POST /auth/email` sends a one-use link in HTML and plain text. The check-email page lets users resend or change the address. Resends count toward the limit of 3 per address per 15 minutes. All links expire with the original desktop request. Submitting a different address retires the previous address's links for that request. Validation and delivery errors appear on the form. `GET /auth/email/verify?token` only shows a "Sign in" button, since mail scanners follow links. `POST /auth/email/verify` signs in.
5. Either way, the browser is redirected to `redirect_uri?code=…&state=…` (code valid 5 min, once).

### API

Errors are `{ error, error_description }`: `invalid_request` (400), `invalid_grant` / `invalid_token` (401), `forbidden` (403), `not_found` (404).

- `POST /api/auth/token`
  - `{ grant_type: "authorization_code", code, code_verifier, redirect_uri, device: { id, name, public_key, platform, version } }`: checks PKCE, registers or updates the device, ends its earlier sessions, starts a new one.
  - `{ grant_type: "refresh_token", refresh_token }`: rotates both tokens. Presenting an already-rotated refresh token ends the session.
  - Both return `{ access_token, expires_in, refresh_token, user: { id, email, name, avatar_url }, device: { id, name } }`. Access tokens last 1 hour, refresh tokens 60 days from their last use.
- `POST /api/auth/logout` (Bearer): ends the session. 204.
- `GET /api/me` (Bearer) → `{ user, device }`.

### Devices (Bearer)

The signed-in account's devices. A device is `{ id, name, platform, version, public_key, created_at, last_seen_at, accepts_remote, online, current }`; `online` while it has a relay socket, `current` marks the caller. Another account's device answers `not_found`, like one that doesn't exist.

- `GET /api/devices` → `{ devices }`: the active ones (not removed), oldest first.
- `PATCH /api/devices/:id` `{ name?, accepts_remote? }` → the device. `name` (1 to 100 characters, trimmed) for any of the account's devices; `accepts_remote` only for the caller itself (`forbidden` otherwise). The account's relay sockets get `device_updated`.
- `DELETE /api/devices/:id`: removes another device from the account: ends its sessions, sets `revoked_at` and retires its key (`removed`). 204. The caller can't remove itself (`invalid_request`); that's sign-out. Its relay socket is closed (`4403`) and the account's other sockets get `device_revoked`.

### Relay (`GET /relay/v1`, WebSocket)

One socket per signed-in device, carrying end-to-end encrypted traffic between the account's devices. The relay never reads a payload.

- **Upgrade.** Needs `Authorization: Bearer <access token>` and `Sec-WebSocket-Protocol: kune-relay.2`, which is echoed back.
  - A missing or other version gets 426. No valid session gets 401. An account already at its socket limit gets 429.
  - The socket belongs to the session, not to the access token, so it outlives the token's hour.
- **Data frames.** Binary messages are `protocol::relay::RelayFrame`s.
  - The relay checks the header: version 2, kind 1 to 4, no flag but the initiator bit, reserved byte 0, and a payload of at most 65,535 bytes. A bad header closes the socket with `4413`.
  - It looks for the destination only among the sender's own account's sockets.
  - It overwrites `peer` with the sender, then forwards the frame.
  - Text messages from devices are ignored.
- **Control messages** are JSON text, `protocol::relay::RelayControl`:
  - `ready { device_id, epoch, devices, revoked_keys }` comes first; nothing is routed to a socket before it. `devices` is the account's directory as `DirectoryDevice`s (times in ms, with `online`). `revoked_keys` is every retired key, with `revoked_at` in ms.
  - `presence { device_id, online, epoch, accepts_remote }` goes to the account's other sockets when a device connects or leaves. Epochs only go up, also across restarts, so a new epoch means every channel with that device is gone.
  - `device_updated` and `device_revoked` follow REST changes and sign-ins: a new device, a new name, a replaced key.
  - `undeliverable { peer, channel, reason }` has one of three reasons:
    - `offline`: the device is in the account but not connected;
    - `unknown_device`: it's not in the account, it was removed, or it's the sender itself;
    - `busy`: too many handshakes to that device.
  - `channel_reset { peer, channel }` goes to both ends when the destination has more than `backpressureBytes` queued, or the send failed.
  - `going_away { retry_after_ms: 5000 }` is sent on shutdown, then the socket is closed with `1001`.
- **Close codes.**
  - `4401`: the device signed out, signed in again, or its session ended. Sessions are also checked every 5 min.
  - `4403`: the device was removed.
  - `4409`: a newer socket for the same device replaced this one. Frames still arriving on the old socket are dropped.
  - `4413`: a bad frame.
  - `4429`: over a limit.
- **Limits** (`DEFAULT_LIMITS`):
  - per socket: 4 MiB/s (burst 16 MiB) and 2,000 frames/s;
  - per account, shared by all its sockets: 8 MiB/s (burst 32 MiB);
  - 30 handshakes a minute per sender and destination;
  - 32 sockets per account;
  - 8 MiB queued per socket.
- An idle socket closes after 60 s; the server sends pings.
- `last_seen_at` is written on connect, on leaving, and every 5 min.
- The relay stores nothing. The registry and the counters are in memory, in one process.

## Tests

`test/auth.test.ts` runs the app against `TEST_DATABASE_URL`: the email flow through code, tokens, `/api/me`, refresh and logout; code reuse; a wrong PKCE verifier; refresh-token reuse ending the session; the same device ID in two accounts; the email rate limit; loopback redirect validation.

`test/support.ts` (`testApp`) sets the others up the same way. `test/sign-in.ts` (`signInDevice`) signs devices in through `completeRequest`, not email. `test/relay-fixture.ts` is not a test: it runs the real relay for `crates/remote/tests/real_relay.rs` (see [remote](crates/remote.md#tests)).

`test/relay.test.ts`, with a real `Bun.serve` and WebSocket clients, and small limits:
- what the upgrade needs;
- routing between an account's devices, with the sender stamped and the rest of the frame unchanged, plus `ready`, presence and `online`;
- `offline` / `unknown_device`;
- the same device ID in another account never getting the frames;
- malformed and oversized frames (`4413`);
- a new socket replacing the old one (`4409`, the new epoch);
- signing out, signing in again (`4401`) and removal (`4403`, `device_revoked`);
- `revoked_keys` in `ready`, and a replaced key announced;
- renames and `accepts_remote` pushed;
- `last_seen_at`;
- a session ended in the database noticed;
- the handshake limit, the socket limit and the account's shared budget (`4429`), and the socket cap (429);
- `going_away`, and `channel_reset` on a full queue.

`test/devices.test.ts`: the list (this account's only, `current`, needs a token); renaming any device, the name kept through signing in again, bad names; `accepts_remote` only for the device itself; another account's devices out of reach; removal (not of itself; sessions end, key retired, signing in again brings the device back with its key still retired); a new key retiring the old one, the same key not.
