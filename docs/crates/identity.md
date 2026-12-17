# identity

This device's permanent identity: a device ID, a name, and a static X25519 keypair for Noise. This is identity, not settings. It never goes in the settings `device.json` under `home_dir()`, and losing or replacing it un-pairs the device.

## API

- `Identity::load_or_create() -> Result<Identity, IdentityError>`: loads the identity from `paths::identity_dir()` and the OS keychain, or generates and saves one on first run. Expects the directory to exist (`paths::ensure_dirs()`).
  - `id() -> DeviceId`, `name() -> &str`, `public_key() -> PublicKey`
  - `private_key() -> &x25519_dalek::StaticSecret`. `.as_bytes()` gives the raw 32-byte key that Noise (`snow`) takes.
  - `Debug` leaves out the private key.
- `Identity::load_or_create_in(dir)`: the same, in `dir` instead of `paths::identity_dir()`, with the private key always in `device.key` (no keychain). For tests and anything that keeps its identity elsewhere, like the debug second host.
- `DeviceId` and `PublicKey` are defined in [`protocol`](protocol.md) and re-exported here. The public key is computed as `PublicKey::from_bytes(x25519_dalek::PublicKey::from(&secret).to_bytes())`, so `protocol` doesn't need `x25519-dalek`.
- `IdentityError`:
  - `Io { path, source }`
  - `Corrupt { path, reason }`: unparsable `device.json`, a key that isn't 32 bytes, or a key that doesn't match `public_key`.
  - `Incomplete { path }`: `device.key` without `device.json`, or (`load_or_create_in`) `device.json` without `device.key`.
  - `KeyMissing`: `device.json` exists, but the key is in neither `device.key` nor the keychain.
  - `Keychain(String)`: the keychain failed while it holds the key, or its key is corrupt.
  - `Rng(getrandom::Error)`: the OS RNG failed.

## Storage

The private key is in the OS keychain (`keyring`): service `paths::keychain_service()` (the same as the account's refresh token), user `device-key`, the raw 32 bytes. The rest is in `paths::identity_dir()` (`0700` on Unix):

| File | Contents |
| --- | --- |
| `device.json` | `{ "id": "<uuid>", "name": "<name>", "public_key": "<hex>" }` |
| `device.key` | Raw 32-byte X25519 private key, `0600` on Unix. Only where the keychain doesn't work (e.g. headless Linux without a secret service), from before the keychain, or with `load_or_create_in` |

## Behavior

- **First run** (no `device.json` and no `device.key`): generates a `DeviceId::generate()` (UUIDv7), a private key from the OS RNG (`getrandom::SysRng` via `rand_core::TryRng`), and a name. The name is the hostname with a trailing `.local` removed, or `Unknown device` if the hostname is empty. The key goes to the keychain, and counts as stored only if it reads back the same; otherwise (logged) to `device.key`. Files are written to `<file>.tmp`, fsynced, then renamed into place. The key is stored first, so an existing `device.json` means the identity is complete.
- **Migration**: a `device.key` found by `load_or_create` (from before the keychain, or from a run where it failed) is moved into the keychain, and the file deleted once the keychain reads it back. If the keychain fails, the file stays and is tried again next launch. While the file exists it's the key that's used.
- **Fails loudly, never regenerates**: a corrupt `device.json`, a key that isn't 32 bytes or doesn't match the public key, a missing key, or a keychain that fails while holding the key is an error, and nothing is touched. Silently creating a new identity would un-pair the device.

## Dependencies

- [`paths`](paths.md), [`protocol`](protocol.md), `x25519-dalek` (`static_secrets`), `rand_core`, `getrandom` (`sys_rng`), `gethostname`, `keyring`, `serde`, `serde_json`, `thiserror`, `tracing` (the keychain's fallback warnings), `zeroize`

## Tests

Unit tests in `src/lib.rs`, with an in-memory vault standing in for the keychain: creating then loading, the files written, `0600` on Unix, corrupt, truncated, mismatched and missing parts failing; a new key going to the keychain only, a key file moving into it, a broken keychain keeping the file, and a key missing from or wrong in the keychain failing.
