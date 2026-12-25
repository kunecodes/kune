# account

The optional Kune account on this device: browser sign-in to the [server](../server.md), the session, and access tokens. Everything local works signed out.

## Map

| File | Holds |
| --- | --- |
| `src/lib.rs` | `init`, the `Account` global entity, `AccountState`, `DeviceInfo`, `server_url`; the actions `SignIn`, `SignOut`, `CancelSignIn` |
| `src/api.rs` | `Api`: the server's endpoints, blocking, so always called off the main thread |
| `src/callback.rs` | `Callback`: the loopback listener the browser comes back to, and its page `callback.html` |
| `src/pkce.rs` | `Pkce` |
| `src/store.rs` | The refresh token (keychain, or a file on macOS), and `Profile` in `account.json` |
| `src/error.rs` | `AccountError`; `ends_session`: the server said the session is over; `is_temporary`: trying again may work |

`Account` is read through `state`, `profile`, `avatar` and `deleting`. `devices` uses `access_token`, `replace_token`, `update_device` and `remove_device`; the rail's account menu dispatches the actions; settings' Account page calls `sign_in`, `sign_out` and `delete`.

## How it works

- **Sign-in**: `Account::sign_in` → `Callback::bind` → the browser opens `/auth/desktop` → `Callback::wait` gets the code → `Api::exchange_code`, which also registers this device and its public key → `signed_in` stores the session. It waits on a thread of its own, since minutes of waiting would hold up a background executor thread; `cancel_sign_in` ends it.
- **Tokens**: `access_token` returns the current token or joins the one running `refresh`. `replace_token` does the same after the server refused a token that looked current.
- **Ending**: `sign_out` tells the server in the background and forgets locally at once (`reset`). `delete` waits for the server first, and only then forgets.

## Gotchas

- The refresh token is in the OS keychain, on macOS in `paths::refresh_token_file()` ([why](identity.md#gotchas)); `load_or_move` takes over one an older version left in the keychain. The access token is only in memory. `account.json` is the "signed in" marker: without it launch doesn't look for a token. A profile from another server is ignored.
- Refresh tokens rotate, and reusing one ends the session, except shortly after, when the reply got lost. So always go through `access_token()`, which shares one refresh.
- `Expiry` checks the wall and the monotonic clock: monotonic time stops during sleep on macOS and Linux, so alone it takes an expired token for a current one after waking.
- Only `invalid_grant` from a refresh signs out. Every other failure keeps the session: being offline, too many requests, a Wi-Fi sign-in page answering instead.
- A generation counter drops refreshes and sign-ins started before a sign-in or sign-out.
- `SignIn` and `SignOut` are deliberately not keymap commands.
- Server: `KUNE_SERVER_URL`, else `localhost:8787` in debug and `https://api.kune.codes` in release.

`cargo test -p account` covers the callback, PKCE, store, token expiry and which errors sign out. The `Account` entity itself has no tests.
