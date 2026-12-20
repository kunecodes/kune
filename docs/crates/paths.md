# paths

Where Kune keeps its files: `KUNE_HOME`, else `~/.kune` (`~/.kune.dev` in debug builds).

- Add new locations here, derived from `home_dir()`, so dev and release data never mix. Directories also go in `ensure_dirs()`, the only function that touches the disk.
- `keychain_service()` includes `KUNE_HOME`, so two installs keep separate secrets.
