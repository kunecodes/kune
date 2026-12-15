# kune_host

The `kune-host` binary: this device's [host](host.md) without the app, so paired devices can reach it while the app is closed (a desktop that stays on, a server). No GPUI, so it builds and runs without a display.

```
kune-host [--relay-url <url>] [--pairing-code]
```

## What it does

1. Creates the data folders (`paths::ensure_dirs`) and logs to `kune-host.<date>.log` in `logs_dir()` (stderr too in debug; `KUNE_LOG` filters).
2. Loads the device identity, and from `device.json` only `claude_path` and `relay_url` (read with serde, no `settings` crate; a missing or broken file is the defaults). `--relay-url` overrides `relay_url`.
3. Starts the host on `paths::host_db_file()` with `ClaudeCode` (and the `FakeHarness` in debug builds), as the app does. If the database is locked (the app, or another `kune-host`, runs a host already) it exits with an error saying so.
4. Serves the app on `paths::host_socket_path()` (`Host::listen_locally`), and with a relay URL listens on the relay (`Host::listen_on_relay`).
5. Prints the device's name and ID, and the relay it listens on (or that only this device can reach it without one). `--pairing-code` also prints a one-time `kune-pair:` code for another device to redeem (valid for `PAIRING_CODE_TTL`, 10 minutes); it needs a relay.
6. Runs until Ctrl-C (or `SIGTERM` on Unix), then shuts the host down.

The app, started while it runs, uses it as its local host instead of starting one ([kune](kune.md#local-host)).

Errors print as `kune-host: …` on stderr (and go to the log) and exit with status 1; `--help` prints the usage, and an unknown argument prints it after the error.

## Not yet

- Installing it as a service (launchd, systemd, a Windows service); run it however suits, e.g. `systemctl --user`.
- Pairing from the app while the daemon runs: pair with `--pairing-code` on this side.
- The macOS app bundle doesn't include it.

## Tests

Unit tests: parsing the arguments (both `--relay-url` forms, `--help`, a missing URL, an unknown flag), and reading only the host's fields from a `device.json` with others in it. The host and the local socket are tested in [host](host.md#tests).

## Dependencies

- `anyhow`, `futures`, `serde`, `serde_json`, `tokio` (`rt`, `signal`, `macros`), `tracing`
- [`host`](host.md), [`identity`](identity.md), [`logging`](logging.md), [`paths`](paths.md)
