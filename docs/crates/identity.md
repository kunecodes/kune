# identity

This device's permanent identity: ID, name and X25519 keypair. Losing or replacing it un-pairs the device.

## Map

All in `src/lib.rs`:

- `Identity`: `load_or_create` (the app's), `load_or_create_in` (any folder), then `id`, `name`, `public_key`, `private_key`.
- `IdentityError`: why it couldn't be loaded.
- `KeyStore`: whether the private key is in `device.key` or a `Vault`; `load_or_create` picks by OS. `move_from` and `move_to` carry a key from one to the other.
- `Vault` and `Keychain`: the OS keychain; tests use one in memory. `store` counts a key as stored only once it reads back the same.
- `default_name`: the computer's name, for a new identity.

Files, in `paths::identity_dir()`: `device.json` (ID, name, public key) and `device.key` (the private key, on macOS or as a fallback). `remote.json` next to them belongs to [`remote`](remote.md).

Who uses it: `crates/kune/src/main.rs` loads it once; `host` names itself with it in `Welcome`; [`account`](account.md) registers the ID and public key when signing in; `devices` gives the private key to the link.

## Gotchas

- Never regenerate on an error: anything corrupt, mismatched or missing fails loudly and nothing is touched.
- On macOS the private key is in `device.key`, readable only by the user. Without an Apple Team ID the keychain trusts only the exact build that made an item, so it would ask for the password after every build, "Always Allow" or not. A key an older version left in the keychain is moved out on the first launch, which asks one last time.
- Elsewhere it's in the OS keychain. `device.key` is the fallback where that doesn't work, and is moved into the keychain once it does.
- The key is stored before `device.json`, so an existing `device.json` means the identity is complete.
- `load_or_create_in` never uses the keychain: for tests and the debug second host.
- `paths::keychain_service()` differs between debug and release and per `KUNE_HOME`, so instances don't share a key.
- This `device.json` (in `identity/`) isn't the settings file of the same name.

Tests are in the same file: `cargo test -p identity`.
