# server

Backend for kune.codes: accounts, desktop sign-in, the account's devices, and the relay between them. Bun + Hono, in `server/`, Postgres through `Bun.sql`. Entry point: `server/src/index.ts`.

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
| `src/index.ts` | Loads config, migrates, serves |
| `src/app.ts` | `createApp(sql, config, mailer, relay?)`: the routes (tests use it directly); `serve(app, relay)`: Bun's `fetch` and `websocket`, sending `/relay` to the relay |
| `src/relay.ts` | `Relay`: the WebSocket relay and presence |
| `src/db.ts` | `connect`, `migrate` |
| `src/auth/web.ts` | Browser pages: desktop sign-in, GitHub, email links |
| `src/auth/api.ts` | `/api/auth/*` JSON, `requireAuth` middleware |
| `src/auth/accounts.ts` | Users, codes, sessions, tokens |
| `src/devices.ts` | `/api/devices`: list, rename, sign out |
| `src/auth/pages.ts`, `src/auth/pages.css` | Browser sign-in pages use the system color preference and Kune's light and dark themes. Keep the repo's `assets/` directory alongside `server/` for the themes, logo, icons and Geist fonts. |
| `migrations/` | `NNNN_name.sql`, append-only |

## Database

Migrations in `migrations/` run in name order, once each, recorded in `schema_migrations`, all in one transaction under an advisory lock. Never edit a migration that has shipped; add a new one.

- `users` (email unique, lowercased), `identities` (`provider` + `subject` → user; `github` by GitHub user ID, `email` by address). A sign-in with a verified email matching an existing user links to that user.
- `devices`: keyed by `(user_id, id)`. Device IDs aren't secret, so a device is only unique within its account. The name is the account's: set by the first sign-in, then only by a rename. `revoked_at` is set when another device signs it out.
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

Errors are `{ error, error_description }`: `invalid_request` (400), `invalid_grant` / `invalid_token` (401), `not_found` (404).

- `POST /api/auth/token`
  - `{ grant_type: "authorization_code", code, code_verifier, redirect_uri, device: { id, name, public_key, platform, version } }`: checks PKCE, registers or updates the device (a known one keeps its name and is no longer revoked), ends its earlier sessions, starts a new one.
  - `{ grant_type: "refresh_token", refresh_token }`: rotates both tokens. Presenting an already-rotated refresh token ends the session.
  - Both return `{ access_token, expires_in, refresh_token, user: { id, email, name, avatar_url }, device: { id, name } }`. Access tokens last 1 hour, refresh tokens 60 days from their last use.
- `POST /api/auth/logout` (Bearer): ends the session. 204.
- `GET /api/me` (Bearer) → `{ user, device }`.
- `GET /api/devices` (Bearer) → `{ devices: [{ id, name, public_key, platform, version, created_at, last_seen_at, current, online, accepting }] }` (`online` and `accepting` from the relay): the devices with a live session (not revoked, signed in, refresh token unexpired), this one first, then by `last_seen_at`. Times are Unix milliseconds; `last_seen_at` moves on sign-in and refresh.
- `PATCH /api/devices/:id` (Bearer) `{ name }` → the device. 1 to 100 characters, trimmed.
- `DELETE /api/devices/:id` (Bearer): signs the device out: revokes it, ends its sessions (its next refresh fails) and closes its relay connection. 204. Works on this device too. `POST /api/auth/logout` also closes the device's relay connection.
- Both answer 404 for a device that isn't the account's or is already revoked.

### Relay

`GET /relay` with `Authorization: Bearer <access token>` upgrades to a WebSocket for that device. It's handled before Hono, in `serve`, since Bun wants nothing returned from an upgraded request. One process holds every connection, so an account's devices only reach each other when they're connected to the same server.

- **Binary messages** are `RelayFrame`s ([protocol](crates/protocol.md#relay-format)), at most the 38-byte header plus 64 KiB. The relay checks the version and that `from` is the connection's device, then forwards the bytes unchanged to `to` if it's one of the same account's connected devices. Otherwise it answers `{ type: "undeliverable", device_id, channel }` (the raw channel field). Frames with a forged `from` are dropped. The payload is end-to-end encrypted ([relay](crates/relay.md)); the server never sees it.
- **Text messages** are JSON.
  - On connect the relay sends `{ type: "ready", device_id, peers: [{ device_id, accepting, connection }] }`.
  - The device sends `{ type: "status", accepting }`; presence changes go to the account's other connected devices as `{ type: "presence", device_id, online, accepting, connection }`.
  - `connection` is a number that's new for every WebSocket a device opens. A peer whose `connection` changed came back without its channels, so the others end theirs with it.
- **Never a lost frame**: a channel's Noise session can't go on past a missing frame. Bun drops sends once a socket has 16 MiB waiting (`backpressureLimit`); the relay closes that socket instead (`closeOnBackpressureLimit`, and code 4002 if a send still comes back dropped). Its peers see it go offline and end their channels with it.
- **Close codes**: a device connecting again closes its older connection with 4000; signing out (`DELETE /api/devices/:id`, logout) closes it with 4001; falling 16 MiB behind closes it with 4002.
- Bun pings idle connections and drops them after 120 s.

## Tests

`test/support.ts` rebuilds the schema once per run and holds the shared app and sign-in helpers. `test/relay.test.ts` serves the app on a free port and checks:

- the relay needs a valid token;
- frames are forwarded between an account's devices and presence is reported, including through `/api/devices`, with a new `connection` when a device connects again;
- a device whose frames Bun drops is closed with 4002 (with stand-in sockets whose `sendBinary` returns 0);
- a forged `from` is dropped and an offline device is reported undeliverable;
- other accounts' devices are unreachable;
- signing out and connecting again close the connection with their codes.

`test/auth.test.ts` runs the app against `TEST_DATABASE_URL`: the email flow through code, tokens, `/api/me`, refresh and logout; code reuse; a wrong PKCE verifier; refresh-token reuse ending the session; the same device ID in two accounts; a renamed device keeping its name on the next sign-in; the email rate limit; loopback redirect validation. Devices: the list (signed-out devices left out, this one first), renaming and its limits, signing another device out (its tokens stop working), and other accounts' devices answering 404.
