# paths

Where Kune keeps its files: `KUNE_HOME`, else `~/.kune` (`~/.kune.dev` in debug builds). One function per location, all in `src/lib.rs`; what each holds is in [architecture](../architecture.md).

- **A new location**: a function here derived from `home_dir()`, so dev and release data never mix. A directory also goes in `ensure_dirs()`, the only function that touches the disk; `crates/kune/src/main.rs` calls it before anything else, logging included.
- `keychain_service()` includes `KUNE_HOME`, so two installs keep separate secrets.
- `home_dir()` is read once, so setting `KUNE_HOME` later in the process does nothing.
- `identity_dir()` holds private keys and, on macOS, the refresh token, and is made readable by the user only (on Unix).
- `link_previews_dir()` is only a cache, safe to delete.
- `speech_models_dir()` holds what [`voice`](voice.md) downloads, a folder per model.
