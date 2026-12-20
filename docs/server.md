# server

Backend for kune.codes: accounts, desktop sign-in, the device directory, and the relay between an account's devices. Bun + Hono on Postgres. Scripts are in `server/package.json`.

## Running

`server/.env` (gitignored):

| Variable | |
| --- | --- |
| `DATABASE_URL` | Required. Locally `kune_dev`. |
| `TEST_DATABASE_URL` | For `bun run test`, which **wipes it**. Locally `kune_test`. |
| `PUBLIC_URL` | For OAuth and email links. Default `http://localhost:8787`. |
| `GITHUB_CLIENT_ID`, `GITHUB_CLIENT_SECRET` | Callback `{PUBLIC_URL}/auth/github/callback`. Without them there's no GitHub button. |
| `RESEND_API_KEY`, `EMAIL_FROM` | Without the key, sign-in links are printed to the console. |

The sign-in pages read the repo's `assets/`, so deploy it alongside `server/`.

## Data

- Migrations are append-only and run on start.
- Device IDs aren't secret, so a device is only unique within its account; another account's answers `not_found`.
- Replacing or removing a device's key retires it for good (`device_key_revocations`): hosts drop trust in it, so a new identity never inherits the old one's.
- `accepts_remote` is only a hint for device lists; the device decides whom it admits.
- A name the user gave a device survives signing in again (`renamed_at`).

## Sign-in

- Authorization code with PKCE; redirects only to a loopback `/callback`.
- `GET /auth/email/verify` only shows a button, since mail scanners follow links; the `POST` signs in.
- Refresh tokens rotate, and presenting an old one ends the session.

## Relay

Frame format and control messages: [`protocol`](crates/protocol.md#relay).

- It never reads a payload and stores nothing. The registry is in memory, so it runs as one process.
- It routes only within the sender's account and overwrites `peer` with the sender.
- `ready` comes first; nothing is routed before it. Epochs only go up, also across restarts.
- A socket belongs to the session, not the access token, so it outlives the token.
- A full queue (backpressure) resets the channel at both ends instead of blocking.

| Close | Why |
| --- | --- |
| `4401` | Signed out, or signed in again |
| `4403` | Device removed |
| `4409` | A newer socket for the same device |
| `4413` | Bad frame |
| `4429` | Over a limit (`src/relay/limits.ts`) |

`test/relay-fixture.ts` runs the real relay for `crates/remote`'s tests.
