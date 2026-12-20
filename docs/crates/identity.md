# identity

This device's permanent identity: ID, name and X25519 keypair. Losing or replacing it un-pairs the device.

- Never regenerate on an error: anything corrupt, mismatched or missing fails loudly and nothing is touched.
- The private key is in the OS keychain. `device.key` is the fallback where that doesn't work, and is moved into the keychain once it does.
- The key is stored before `device.json`, so an existing `device.json` means the identity is complete.
- `load_or_create_in(dir)` never uses the keychain: for tests and the debug second host.
- This `device.json` (in `identity/`) isn't the settings file of the same name.
