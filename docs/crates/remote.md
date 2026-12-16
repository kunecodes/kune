# remote

The [relay](relay.md) in the app: keeps this device on the relay while signed in, lets the account's other devices use this one's host when the user allows it, and connects to theirs: each paired host gets a [`Client`](client.md#hosts), so its projects show in the sidebar.

## API

- `remote::init(identity, serve, version, cx) -> Result<(), RelayError>`: call after `account::init` and `client::init`. Starts a small tokio runtime (`kune-relay`, 2 workers) and the `Node` (trust in `paths::trust_file()`), and sets the `Remote` global. `serve` gives each device let in its own connection to the local host. On quit, the runtime shuts down in the background.
- `Remote::global(cx) -> Entity<Remote>`: observe it.
  - `status() -> &RelayStatus`: `SignedOut`, `Connecting`, `Online`, `Offline { error }`.
  - `presence(device_id) -> Option<Presence>`: online and accepting, live from the relay; `None` while this device isn't on it.
  - `trust() -> &Trust`, `is_host(device_id)` (paired with as a host), `is_client(device_id)` (may use this host), `connected_clients()` (using it now, with names).
  - `forget_host(device_id, cx)`: stops using its host (its client goes, and with it its projects); using it again takes pairing. An error toast if the trust file can't be saved.
  - `remove_client(device_id, cx)`: takes its access back and cuts it off; an error toast if the trust file can't be saved.
  - `connect(DialTarget, on_pending, cx) -> Task<Result<String, DialError>>`: pairs if needed, says `Hello`, waits for `Welcome` (15 s) and hangs up, returning the host's name. `on_pending(code, cx)` runs if the host is asking its user. Once paired, the host's client is added on its own (see below).

## Behavior

- **Connecting**: whenever a user is signed in ([`account`](account.md)), a loop takes an access token, runs the node against `relay_url(account::server_url())`, and starts again after a backoff when the link drops. The backoff starts at 1 s, doubles up to 60 s, and goes back to 1 s after a link that lasted 30 s. Close code 4000 (another copy of this device connected) waits the full 60 s. A sign-out close (401 or 4001) expires the access token first, so the next try refreshes, which signs out if the session is gone. Signing out stops the loop and aborts the link.
- **Accepting** follows the device setting `remote_access` (see [settings](settings.md)), whether or not the relay is up.
- **Names**: hosts see the account's name for this device (`Profile.device.name`), so a rename shows up there.
- **Other devices' hosts**: while signed in, every host in `trust.hosts` has a `Client` in [`Hosts`](client.md#hosts), named as it was when paired, added and removed as trust changes (pairing, `forget_host`, a host that turned this device away) and all removed on sign-out. Its transport (`RelayTransport`, `transport.rs`) runs on the relay runtime: each connect waits until the device is reachable (`wait_until_reachable`), then `reconnect`s, so a device that's offline or not accepting just waits instead of retrying, and never prompts its user. Dropping the connect (the client removed) aborts the wait.
- **Pairing prompt**: a persistent info toast, "<name> wants to use this computer". It explains that the device can run agents in projects here and asks to allow it only if the other device shows the code. Its actions are Deny and Allow. It's dismissed when the request ends some other way (timeout, the other side giving up, access turned off).

## Dependencies

[`account`](account.md), [`client`](client.md), [`identity`](identity.md), [`paths`](paths.md), [`protocol`](protocol.md), [`relay`](relay.md), [`settings`](settings.md), [`ui`](ui.md) (toasts), `gpui`, `tokio`, `futures`, `tracing`.
