# identity

This device's permanent identity: a device ID, a name, and a static X25519 keypair for Noise. This is identity, not settings. It never goes in the settings `device.json` under `home_dir()`, and losing or replacing it un-pairs the device.

## API

- `Identity::load_or_create() -> Result<Identity, IdentityError>`: loads the identity from `paths::identity_dir()`, or generates and saves one on first run. Expects the directory to exist (`paths::ensure_dirs()`).
  - `id() -> DeviceId`, `name() -> &str`, `public_key() -> PublicKey`
  - `private_key() -> &x25519_dalek::StaticSecret`. `.as_bytes()` gives the raw 32-byte key that Noise (`snow`) takes.
  - `Debug` leaves out the private key.
- `DeviceId`: UUIDv7 newtype. `Display`/`FromStr` use the hyphenated UUID form. Serde serializes it as that string. `as_uuid()`.
- `PublicKey`: the raw 32-byte X25519 public key. `from_bytes`, `as_bytes`. `Display`/`FromStr` use lowercase hex, and serde serializes it as the same hex string. `From<&StaticSecret>`.
- `IdentityError`:
  - `Io { path, source }`
  - `Corrupt { path, reason }`: unparsable `device.json`, a key that isn't 32 bytes, or a key that doesn't match `public_key`.
  - `Incomplete { path }`: one of the two files is missing.
  - `Rng(getrandom::Error)`: the OS RNG failed.

`DeviceId` and `PublicKey` live here for now. `protocol` can depend on this crate for them or take them over.

## Files

Both files are in `paths::identity_dir()` (`0700` on Unix):

| File | Contents |
| --- | --- |
| `device.json` | `{ "id": "<uuid>", "name": "<name>", "public_key": "<hex>" }` |
| `device.key` | Raw 32-byte X25519 private key, `0600` on Unix |

## Behavior

- **First run** (neither file exists): generates a `DeviceId::generate()` (UUIDv7), a private key from the OS RNG (`getrandom::SysRng` via `rand_core::TryRng`), and a name. The name is the hostname with a trailing `.local` removed, or `Unknown device` if the hostname is empty. Each file is written to `<file>.tmp`, fsynced, then renamed into place. `device.key` is written first, so an existing `device.json` means the identity is complete.
- **Fails loudly, never regenerates**: if either file is corrupt, the key doesn't match the public key, or only one file exists, it returns an error and leaves the files untouched. Silently creating a new identity would un-pair the device.
- The private key is stored on disk for now. Moving it to the OS keychain (`keyring`) is planned for shipping.

## Dependencies

- [`paths`](paths.md), `x25519-dalek` (`static_secrets`), `rand_core`, `getrandom` (`sys_rng`), `uuid` (`v7`, `serde`), `gethostname`, `hex`, `serde`, `serde_json`, `thiserror`, `zeroize`
