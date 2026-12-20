# remote

This device's relay connection and the end-to-end encrypted channels to the account's other devices. No GPUI; that side is [`devices`](devices.md). Wire format: [`protocol`](protocol.md#relay).

## Link

- Runs on its own thread; nothing is routed before the relay's `ready`.
- `SignedOut`, `Removed` and `Incompatible` wait for `reconnect_now`; the rest reconnects with jittered backoff. `4409` (another socket took over) waits 60 s so two instances don't fight.
- It compares the wall and monotonic clocks to notice sleep and reconnects at once. Monotonic time stops during sleep on macOS and Linux, not on Windows, so both are needed.
- Every `presence` closes the channels with that device: its socket changed.

## Channels

- Each frame is one Noise message, so a reordered, replayed or lost frame ends the channel.
- A peer is admitted only with the key it just proved matching the directory, and after its `Gate::Open` decrypts.
- Incoming channels are capped per device and in all.

## Trust

- `remote.json` is written before a change takes effect; a corrupt file is an error, never an empty store.
- Incoming connections are off by default. `controllers` and `hosts` are separate; neither implies the other.
- Trust is by exact key: a new key is a new device. An account revocation at or after `approved_at` means pairing again.
- A declined device is blocked for 5 minutes; a request expires after 2.

## Tests

The scenarios run on a fake relay, and on the real one with `KUNE_RELAY_TEST=1` (needs `bun` and the server's `TEST_DATABASE_URL`), so the fake can't drift.
