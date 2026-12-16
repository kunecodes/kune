# paths

Filesystem locations used by Kune. No dependencies.

## API

- `paths::home_dir() -> &'static Path` — Kune's data directory. Computed once (`LazyLock`).
  - `KUNE_HOME`, if set and non-empty, is used as-is (in both debug and release builds). `is_custom_home()` tells.
  - Otherwise, debug builds: `~/.kune.dev`
  - Otherwise, release builds: `~/.kune`

  - Panics if `KUNE_HOME` is unset and the OS reports no home directory.

Every other location lives under `home_dir()`, and each is computed once:

| Function | Path | Purpose |
| --- | --- | --- |
| `settings_file()` | `settings.json` | Synced settings scope |
| `device_settings_file()` | `device.json` | Device-only settings scope |
| `account_file()` | `account.json` | Who's signed in to the Kune account ([`account`](account.md)) |
| `trust_file()` | `trust.json` | Devices this one paired with through the relay ([`relay`](relay.md)) |
| `identity_dir()` | `identity/` | Device ID and keys (`0700` on Unix) |
| `logs_dir()` | `logs/` | Log files |
| `data_dir()` | `data/` | SQLite databases |
| `host_db_file()` | `data/host.db` | The host's SQLite database ([`host`](host.md)) |
| `worktrees_dir()` | `data/worktrees/` | Git worktrees the host creates for threads |
| `lock_file()` | `app.lock` | Single-instance lock for the app (the daemon will use its own `host.lock`) |
| `socket_path()` | `app.sock` | Single-instance IPC socket (on Windows, the named pipe name is derived from it) |

- `paths::ensure_dirs() -> io::Result<()>` — creates `home_dir()`, `identity_dir()`, `logs_dir()`, `data_dir()` and `worktrees_dir()` if missing, and sets `identity_dir()` to `0700` on Unix on every call. Idempotent. Files are not created. `kune` calls it once at startup, before booting GPUI, and panics on error.

## Conventions

- Add new locations here as functions returning `&'static Path`, derived from `home_dir()`, so dev and release data never mix.
- Other functions only compute paths; only `ensure_dirs()` touches the filesystem. When a new location is a directory, add it to `ensure_dirs()`.
