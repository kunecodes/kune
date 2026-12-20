# identity

This device's permanent identity: ID, name and X25519 keypair. Losing or replacing it un-pairs the device.

## Map

All in `src/lib.rs`:

- `Identity`: `load_or_create` (the app's), `load_or_create_in` (any folder), then `id`, `name`, `public_key`, `private_key`.
- `IdentityError`: why it couldn't be loaded.
- `Vault` and `Keychain`: where the private key goes; tests use one in memory. `store` counts a key as stored only once it reads back the same.
- `default_name`: the computer's name, for a new identity.

Files, in `paths::identity_dir()`: `device.json` (ID, name, public key) and, only as a fallback, `device.key`. `remote.json` next to them belongs to [`remote`](remote.md).

Who uses it: `crates/kune/src/main.rs` loads it once; `host` names itself with it in `Welcome`; [`account`](account.md) registers the ID and public key when signing in; `devices` gives the private key to the link.

## Gotchas

- Never regenerate on an error: anything corrupt, mismatched or missing fails loudly and nothing is touched.
- The private key is in the OS keychain. `device.key` is the fallback where that doesn't work, and is moved into the keychain once it does.
- The key is stored before `device.json`, so an existing `device.json` means the identity is complete.
- `load_or_create_in` never uses the keychain: for tests and the debug second host.
- `paths::keychain_service()` differs between debug and release and per `KUNE_HOME`, so instances don't share a key.
- This `device.json` (in `identity/`) isn't the settings file of the same name.

Tests are in the same file: `cargo test -p identity`.
