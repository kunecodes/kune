# account

The optional Kune account on this device: browser sign-in to the [server](../server.md), the session, and access tokens. Everything local works signed out.

- Sign-in is an authorization code with PKCE and a loopback redirect, on a thread that can be cancelled.
- The refresh token is in the OS keychain, the access token only in memory. `account.json` is the "signed in" marker: without it launch doesn't touch the keychain.
- Refresh tokens rotate, and reusing one ends the session, so always go through `access_token()`, which shares one refresh.
- A rejected refresh signs out; a network error keeps the session, so it works offline.
- A generation counter drops refreshes and sign-ins started before a sign-in or sign-out.
- `SignIn` / `SignOut` are deliberately not keymap commands.
- Server: `KUNE_SERVER_URL`, else `localhost:8787` in debug and `https://kune.codes` in release.
