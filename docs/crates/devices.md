# devices

This device among the account's others: the [relay link](remote.md) while signed in, who may control this device, the devices it controls, and pairing in both directions. It's the GPUI side of [`remote`](remote.md): it holds the link and the trust store, connects them to [`account`](account.md) and [`client`](client.md), and gives the UI what to show.

## API

- `devices::init(ThisDevice, ConnectHost, cx) -> Result<(), TrustError>`: call once, after `client::init` and `account::init`. Sets the `Devices` global.
  - `ThisDevice { id, name, private_key }`, from `ThisDevice::new(&Identity)`.
  - `ConnectHost = Arc<dyn Fn(DeviceId) -> remote::Connection + Send + Sync>`: connects a device that was let in to this device's host, as a remote caller. The app passes `host.connect_as(Caller::Remote { device_id })`.
  - Loads `Trust` from `paths::remote_file()`. A corrupt file is moved aside to `remote.json.corrupt` and the device starts over: nobody trusted, incoming connections off. Other errors are returned and the global isn't set.
- `Devices::global(cx) -> Entity<Devices>`: observe it for changes. `Devices::try_global(cx)` is `None` when `init` failed; the UI uses it.
- `platform_name(platform)`: how people write an OS's name (`macos` → macOS), for the platform the directory reports.

Reading:
- `id()`: this device.
- `name()`: this device's name as the account knows it, else the identity's.
- `status() -> Option<LinkStatus>` and `link_state() -> Option<&LinkState>`: `None` while signed out.
- `others()`: the account's other devices, as the relay last said (`DirectoryDevice`: name, platform, version, key, `online`, `accepts_remote`).
- `trust() -> &TrustState`: whether incoming connections are on, the trusted controllers, the paired hosts.
- `requests()`: the devices waiting for this one's approval, as `(&DirectoryDevice, PairingCode)`, oldest first.
- `pairing(device) -> Option<Pairing>`: this device asking `device` to pair: `Waiting { code }` (the code once the handshake is done, for both screens), or `Failed(DialError)`.

Actions (all `&mut self, …, cx`):
- `set_accept_incoming(bool)`: saves it first; off also closes every incoming channel.
- `approve(device)` / `deny(device)`: answers its pairing request.
- `revoke(device)`: drops a controller's trust, durably, and closes its channels. It must pair again.
- `pair(device)`: dials with the directory's key and asks to pair. When the other device approves, its key is pinned (`KnownHost`) and its host added to `Hosts`.
- `cancel_pairing(device)`.
- `forget(device)`: removes the pinned host, closes the channels to it, and removes its client. The other device keeps trusting this one until it revokes it.
- `rename(device, name)` / `remove(device)`: through the account's devices API (failures are logged).

## Behavior

- **The link** runs while the account is signed in with a user ID that's a UUID. The relay is the account's server with `http` → `ws`, `https` → `wss`, and `/relay/v1`. Signing out stops it and drops pending requests and pairings; signing in as someone else starts a new one. Signing in again after the relay refused the token (`SignedOut`) calls `reconnect_now`.
- **The account's `accepts_remote`** follows `accept_incoming` as a hint: whenever the link is ready and the directory says otherwise, it's sent once (`update_device`; a failure is logged and not retried until the setting changes or the link restarts).
- **Tokens:** the link asks for one from its own thread; a GPUI task answers with `Account::access_token`, `None` if that fails.
- **The gate** is a `TrustGate` over the same `Trust`, connecting admitted devices with `ConnectHost`.
- **Pairing requests** each wait in their own task: one per device (a newer request replaces an older one, which expires), and one that expires, or whose device gave up, leaves `requests()` on its own.
- **Paired hosts** each get a client in `Hosts`, in the order they were paired, (`HostInfo { id, name, local: false }`) with a `RelayTransport`: a channel over the current link to the pinned key. A host whose pin changes or goes is replaced or removed. Only hosts this crate added are touched.
- **Connecting to a host** (`RelayTransport`): with no link, or the link `SignedOut`, it's refused as `SignedOut`. Dial errors map to the client's `Refusal` where retrying can't help: `PairingRequired` and denials for an identity change, a declined or expired pairing or a rate limit → `PairingRequired`; `IdentityChanged`, `Denied(Revoked)`, `Denied(IncomingDisabled)` and `Denied(Incompatible)` to their own. The rest (relay unavailable, host offline, timeouts, a closed channel) are I/O errors the client retries with its backoff. Its keepalive is 15 s, so a dead channel is noticed within 25 s.
- **Waking clients:** a refused client waits for `reconnect_now`, and one backing off may wait up to 10 s, so each link state change calls it on the added hosts that may be reachable now: every online host accepting connections when the link becomes ready or reconnects its socket (a new epoch, e.g. after the machine slept), and each host that came online or started accepting connections. Pairing again with a host calls it on that host's client.

## Dependencies

[`account`](account.md), [`client`](client.md), [`identity`](identity.md), [`paths`](paths.md), [`protocol`](protocol.md), [`remote`](remote.md), `gpui`, `futures`, `tokio` (sync), `tracing`, `uuid`, `x25519-dalek`.

## Tests

Unit tests for the relay URL, platform names, which dial errors are refusals, and which hosts a link state change wakes. The trust and pairing rules underneath are tested in [`remote`](remote.md)'s `tests/trust.rs`.
