# devices

The GPUI side of [`remote`](remote.md): the link while signed in, who may control this device, pairing both ways, and a `Client` in `Hosts` per paired host.

- `Devices::try_global` is `None` when the trust store couldn't be read; the UI must cope. A corrupt `remote.json` is moved aside and nobody is trusted.
- `accepts_remote` on the account is only a hint for other devices' lists. This device decides whom it admits.
- `forget` (a host this device controls) and `revoke` (a device that controls this one) are independent.
- Dial errors that retrying can't fix become `Refusal`s. Refused and backing-off clients are woken with `reconnect_now` when the link is ready again or the host comes online.
- Only hosts this crate added are touched in `Hosts`.
