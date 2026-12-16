# account

The Kune account on this device: signing in through the browser, keeping the session, and handing out access tokens for the [server](../server.md). Optional; everything local works signed out.

## API

- `account::init(DeviceInfo, cx)`: call once at startup. Creates the `Account` entity as a global and handles the `SignIn`, `CancelSignIn` and `SignOut` actions app-wide. They aren't keymap commands (no shortcut, not in the palette or the Keyboard page); the rail's account menu dispatches them. If `account.json` says a session exists, refreshes it in the background.
- `DeviceInfo { id, name, public_key, version }`: this device as it registers itself, from [`identity`](identity.md).
- `Account::global(cx) -> Entity<Account>`: observe it for state changes.
  - `state() -> &AccountState`: `SignedOut`, `SigningIn` (waiting for the browser), `SignedIn(Profile)`.
  - `profile() -> Option<&Profile>`: `Profile { server, user: User { id, email, name, avatar_url }, device: DeviceRef { id, name } }`.
  - `error() -> Option<&AccountError>`: the last failure, cleared by the next sign-in or refresh.
  - `avatar() -> Option<Arc<gpui::Image>>`: the user's avatar, downloaded in the background whenever the profile's `avatar_url` changes (GitHub's at 64px); `None` until it loads or if it fails.
  - `server()`: the server's base URL.
  - `sign_in(cx)`, `cancel_sign_in(cx)`, `sign_out(cx)`.
  - `access_token(cx) -> Task<Result<String, AccountError>>`: a valid access token, refreshed first if it expires within a minute. Concurrent callers share one refresh.
  - `devices(cx) -> Task<Result<Vec<Device>, _>>`: the account's signed-in devices, `Device { id, name, public_key, platform, version, created_at, last_seen_at, current, online, accepting }` (times as `protocol::Timestamp`; `online` and `accepting` as the relay saw them when the list was made).
  - `rename_device(id, name, cx) -> Task<Result<Device, _>>`: renaming this device also updates the profile and `account.json`.
  - `remove_device(id, cx) -> Task<Result<(), _>>`: signs that device out of the account.
  - `expire_access_token(token)`: for a token the server turned down elsewhere (the relay): the next `access_token` refreshes first.
  - These run the request off the main thread. A 401 (this device's session was ended elsewhere) drops the access token and tries once more after a refresh, which signs out if the session is gone.
- `Profile::display_name()`: the user's name, else the email.
- `server_url()`: `KUNE_SERVER_URL`, else `http://localhost:8787` in debug builds and `https://kune.codes` in release.
- `AccountError`: `Network`, `Rejected` (the server said no: `invalid_grant` and the like), `Unauthorized` (an access token the server refused), `Protocol`, `Keychain`, `Callback`, `TimedOut`, `Cancelled`, `SignedOut`. `is_rejected()`.

## Sign-in

OAuth-style authorization code with PKCE (S256) and a loopback redirect:

1. Binds `127.0.0.1:0`, makes a verifier, challenge and state, and opens `{server}/auth/desktop?code_challenge=…&code_challenge_method=S256&redirect_uri=http://127.0.0.1:{port}/callback&state=…` in the browser.
2. The user signs in on the server's page (GitHub or an email link). The server redirects the browser to the loopback `/callback?code=…&state=…`.
3. A dedicated thread waits up to 15 minutes for the callback, polling so it can be cancelled. It checks `state`, ignores unrelated requests (favicon, wrong state), and serves a self-contained "Return to Kune" page in the browser's light or dark theme. The desktop app reports the final result after the exchange.
4. Posts the code, verifier, redirect URI and device to `/api/auth/token`, which registers the device and returns an access token (1 hour), a refresh token and the user.

## Storage

- The refresh token is in the OS keychain (`keyring`): service `codes.kune` (`codes.kune.dev` in debug), user `refresh-token`, or `refresh-token:<home dir>` with `KUNE_HOME` set, so a second copy of the app (its own device and session) doesn't overwrite the first's token. The access token stays in memory.
- `paths::account_file()` (`account.json`) holds the `Profile`, so the app shows who's signed in before the server answers. It's also the marker for "signed in": without it, launch doesn't touch the keychain. A profile for a different server is ignored.

## Behavior

- **Refresh tokens rotate** on every refresh. The new one is saved to the keychain; if that fails, the session still works until quit.
- **Rejected refresh** (revoked, expired, reused token): signs out locally and deletes the token and `account.json`. A network failure keeps the session and the `SignedIn` state, so it works offline.
- **Sign-out** resets the state right away, then in the background ends the session on the server (refreshing first if the access token has expired) and deletes the token and `account.json`.
- A finished sign-in shows a "Signed in as …" toast; a failed one (not a cancelled one) an error toast with the reason.
- Sign-in and sign-out bump a generation counter, so a sign-in or refresh started before is dropped when it finishes.

## Dependencies

[`paths`](paths.md), [`protocol`](protocol.md), [`ui`](ui.md) (toasts), `gpui`, `futures`, `ureq` + `rustls` (ring, as in the host), `keyring`, `sha2`, `base64`, `getrandom`, `serde`, `serde_json`, `thiserror`, `tracing`.

## Tests

Unit tests: PKCE against the RFC 7636 example, the loopback callback (code returned, other requests ignored, wrong state rejected, browser errors, cancellation, percent-decoding), the sign-in URL, and the `account.json` round trip.
