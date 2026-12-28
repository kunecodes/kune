# server

Backend for kune.codes: accounts, desktop sign-in, the device directory, and the relay between an account's devices. Bun + Hono on Postgres. The app's side is [`account`](crates/account.md) (sign-in), [`devices`](crates/devices.md) and [`remote`](crates/remote.md) (relay).

## Map

| File in `server/` | Holds |
| --- | --- |
| `src/index.ts` | Entry: config, migrations, relay, app, clean shutdown |
| `src/app.ts` | `createApp`: mounts the routes. Tests use it too |
| `src/config.ts` | `loadConfig`: the environment variables |
| `src/db.ts` | `connect`, `migrate` |
| `src/limits.ts` | Sign-in limits: `DEFAULT_SIGN_IN_LIMITS`, `RateLimiter`, `clientKey` (who's asking) |
| `src/tokens.ts` | Random tokens, their hashes, PKCE |
| `src/email.ts` | `createMailer`, `signInEmail` |
| `src/auth/web.ts` | `webAuth`: the browser's side of signing in, GitHub and email |
| `src/auth/api.ts` | `authApi`: tokens, logout. `requireAuth`, `parseDevice` |
| `src/auth/me.ts` | `meApi`: `/api/me` |
| `src/auth/accounts.ts` | The queries behind both: `upsertUser`, `completeRequest`, `exchangeCode`, `refresh`, `authenticate`, `deleteUser`, `deleteOldSignIns`, `revokeKey`, `revokeSession` |
| `src/auth/pages.ts`, `pages.css` | The HTML pages |
| `src/devices/api.ts` | `devicesApi`; `activeDevices`, the directory |
| `src/relay/relay.ts` | `createRelay`: sockets, routing, control messages. `CLOSE` |
| `src/relay/frames.ts` | `parseHeader`, `stampSender` |
| `src/relay/registry.ts` | `Registry`: which device has which socket |
| `src/relay/limits.ts` | The relay's: `DEFAULT_LIMITS`, `TokenBucket` |
| `migrations/` | The schema, numbered SQL files |
| `deploy/` | `kune-deploy` and `kune-server.service`, both installed on the server by hand |

## Routes

| Route | |
| --- | --- |
| `GET /health` | |
| `GET /auth/desktop` | Where the app sends the browser: checks the request and starts it |
| `GET /auth/sign-in` | The page with the ways to sign in |
| `GET /auth/github`, `GET /auth/github/callback` | |
| `POST /auth/email`, `GET` and `POST /auth/email/verify` | The sign-in link |
| `POST /api/auth/token` | `authorization_code` (with the device) or `refresh_token` |
| `POST /api/auth/logout` | |
| `GET /api/me`, `GET /api/devices` | |
| `DELETE /api/me` | Deletes the account |
| `PATCH /api/devices/:id` | The name of any of the account's devices; `accepts_remote` only by the device itself |
| `DELETE /api/devices/:id` | Any but the device asking |
| `GET /relay/v1` | The WebSocket |

API errors are `{ error, error_description }`.

## Running

In `server/`: `bun run dev` (reloads), `bun run migrate`, `bun run typecheck`. `server/.env` (gitignored):

| Variable | |
| --- | --- |
| `DATABASE_URL` | Required. Locally `kune_dev`. |
| `TEST_DATABASE_URL` | For `bun run test`, which **wipes it**. Locally `kune_test`. |
| `PUBLIC_URL` | For OAuth and email links. Default `http://localhost:8787`. |
| `PORT` | Default `8787`. |
| `GITHUB_CLIENT_ID`, `GITHUB_CLIENT_SECRET` | Callback `{PUBLIC_URL}/auth/github/callback`. Without them there's no GitHub button. |
| `RESEND_API_KEY`, `EMAIL_FROM` | Without the key, sign-in links are printed to the console. |
| `EMAILS_PER_DAY` | Sign-in emails to everyone together, at most a quarter of them in an hour. Default `100`; keep it within the Resend plan. |

The sign-in pages read the repo's `assets/` (themes, fonts, icons), so deploy it alongside `server/`.

## Deploying

`.github/workflows/ci.yml` tests the server. A push to `main` runs `release.yml`, whose `deploy` job goes out with every [app release](crates/updater.md#making-a-release), after its approval, and otherwise when `server/` or `assets/` changed. It sends both folders over SSH to `kune-deploy`, which unpacks them into `/opt/kune/releases/<time>`, points `/opt/kune/current` there, restarts `kune-server` and checks `/health`. An unhealthy release is switched back. To redeploy, run `release.yml` on `main` by hand; that never releases the app.

- A rollback doesn't undo migrations, so each one has to work with the previous release's code too.
- The SSH key (`KUNE_DEPLOY_KEY` in GitHub) can only run `kune-deploy`, as a user of the same name that can't read the settings in `/etc/kune-server.env`. Other sites run on that machine: don't give the key more.
- Changes in `deploy/` reach the server only when copied there: `kune-deploy` to `/usr/local/bin/`, the unit to `/etc/systemd/system/`.
- Bun's version is set in both places: in the workflows, and as `/usr/local/bin/bun` on the server.
- Caddy serves `api.kune.codes`. The sign-in limits go by the address it adds to `X-Forwarded-For`; without that, everyone counts as one. Its DNS record bypasses Cloudflare's proxy, since the relay's connections are long-lived.

## Data

Tables: `users`, `identities` (a user's GitHub or email), `devices`, `sessions`, `device_key_revocations`, `retired_refresh_tokens`, and for signing in `auth_requests`, `auth_codes`, `email_tokens`, `emails_sent`. Tokens are stored as hashes.

- Migrations are append-only and run on start.
- Device IDs aren't secret, so a device is only unique within its account; another account's answers `not_found`.
- Replacing or removing a device's key retires it for good (`device_key_revocations`): hosts drop trust in it, so a new identity never inherits the old one's.
- `accepts_remote` is only a hint for device lists; the device decides whom it admits.
- A name the user gave a device survives signing in again (`renamed_at`).
- Deleting a user relies on `on delete cascade`, so a new table about users needs it too. `email_tokens` has only the address; `deleteUser` clears it.
- `deleteOldSignIns` runs on start and every hour. It deletes `auth_requests` after a day, and `email_tokens` with them, so the address of someone who never finished signing in doesn't stay.
- The privacy page in the website's repo (`src/legal/Privacy.tsx`) says what's kept and for how long: change it with this. The sign-in page links to it and to the terms.

## Sign-in

`/auth/desktop` stores an `auth_requests` row with the app's PKCE challenge and redirect → the user proves who they are with GitHub or an email link → `completeRequest` makes an `auth_codes` row and redirects to the app → `exchangeCode` trades it for a session, registering the device.

- Redirects go only to a loopback `/callback` (`isLoopbackRedirect`).
- A verified email address links to the existing user, whichever way they signed in before.
- `GET /auth/email/verify` only shows a button, since mail scanners follow links; the `POST` signs in.
- Refresh tokens rotate (`rotate`). The reply with the new one can get lost, so the one just replaced works again for a short while; trying again doesn't extend that. Any other replaced token (`retired_refresh_tokens`) ends the session, also a new one that was given up for a retry: if it's used after all, two are using the session.

**Limits** (`src/limits.ts`): pages, started sign-ins, emails and token requests, per IP address and in all.

- An address's emails are counted per IP first, so nobody can block someone else's sign-in from one place. The count from all places is higher, and only there against flooding a mailbox.
- The limits on emails per address and in all are counted in the database, under a lock, so a restart or a burst doesn't get around them. The rest is in memory.
- Too many token requests answer 503, not 429: apps from before the limits sign out on any 4xx from a refresh.

## Relay

Frame format and control messages: [`protocol`](crates/protocol.md#relay). A change to either needs `frames.ts` or `relay.ts`, `crates/protocol/src/relay.rs`, and the fake relay in `crates/remote/tests/common/`.

On connecting, a device gets `ready` with the account's devices and revoked keys, and the others get `presence`. Binary frames go through the limits, `parseHeader` and `stampSender` (`relay.ts: route`), then to the addressed device's socket; if that's not possible the sender gets `undeliverable`.

The HTTP routes tell the relay what changed (`signedIn`, `deviceChanged`, `deviceRemoved`, `sessionEnded`, `accountDeleted` on `Relay`), and it closes sockets or sends `device_updated` and `device_revoked`.

- One account can send any amount of frames to made-up device IDs, so a frame never runs a query or leaves anything behind: `directories` has the devices of accounts that are connected, and handshakes are only counted for devices that are.
- It never reads a payload and stores nothing. The registry is in memory, so it runs as one process.
- It routes only within the sender's account and overwrites `peer` with the sender.
- `ready` comes first; nothing is routed before it. Epochs only go up, also across restarts.
- A socket belongs to the session, not the access token, so it outlives the token. `revalidate` regularly closes those whose session ended.
- A full queue (backpressure) resets the channel at both ends instead of blocking.
- Too many handshakes answer `undeliverable` with `busy`; the socket stays. Too many sockets are refused with HTTP 429.

| Close | Why |
| --- | --- |
| `1001` | The server is stopping; `going_away` comes first |
| `4401` | Signed out, signed in again, or the account was deleted |
| `4403` | Device removed |
| `4409` | A newer socket for the same device |
| `4413` | Bad frame |
| `4429` | Too many frames or bytes (`src/relay/limits.ts`) |

## Tests

`bun run test` in `server/`, on `TEST_DATABASE_URL`.

- `test/auth.test.ts`, `test/limits.test.ts`, `test/me.test.ts`, `test/devices.test.ts`, `test/relay.test.ts`. `test/support.ts: testApp` makes an app on an empty schema, `test/sign-in.ts: signInDevice` a signed-in device, each from its own IP address (`from`).
- `test/relay-fixture.ts` runs the real relay for `crates/remote`'s tests.
