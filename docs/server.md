# server

Backend for kune.codes: accounts, desktop sign-in and the account's device directory so far. Bun + Hono, in `server/`, Postgres through `Bun.sql`. Entry point: `server/src/index.ts`.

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
| `src/app.ts` | `createApp(sql, config, mailer)`: the routes (tests use it directly) |
| `src/db.ts` | `connect`, `migrate` |
| `src/auth/web.ts` | Browser pages: desktop sign-in, GitHub, email links |
| `src/auth/api.ts` | `/api/auth/*` JSON, `requireAuth` middleware |
| `src/auth/accounts.ts` | Users, codes, sessions, tokens, key revocations |
| `src/devices/api.ts` | `/api/devices`: the account's device list, rename, `accepts_remote`, removal |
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

The signed-in account's devices. A device is `{ id, name, platform, version, public_key, created_at, last_seen_at, accepts_remote, current }`; `current` marks the caller. Another account's device answers `not_found`, like one that doesn't exist.

- `GET /api/devices` → `{ devices }`: the active ones (not removed), oldest first.
- `PATCH /api/devices/:id` `{ name?, accepts_remote? }` → the device. `name` (1 to 100 characters, trimmed) for any of the account's devices; `accepts_remote` only for the caller itself (`forbidden` otherwise).
- `DELETE /api/devices/:id`: removes another device from the account: ends its sessions, sets `revoked_at` and retires its key (`removed`). 204. The caller can't remove itself (`invalid_request`); that's sign-out.

Not yet: `online` (from the relay's connected sockets) and pushing changes and removals to the account's other devices, which come with the relay.

## Tests

`test/auth.test.ts` runs the app against `TEST_DATABASE_URL`: the email flow through code, tokens, `/api/me`, refresh and logout; code reuse; a wrong PKCE verifier; refresh-token reuse ending the session; the same device ID in two accounts; the email rate limit; loopback redirect validation.

`test/devices.test.ts`, the same way (signing in through `completeRequest`, not email): the list (this account's only, `current`, needs a token); renaming any device, the name kept through signing in again, bad names; `accepts_remote` only for the device itself; another account's devices out of reach; removal (not of itself; sessions end, key retired, signing in again brings the device back with its key still retired); a new key retiring the old one, the same key not.
