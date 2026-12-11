# logging

Process-wide logging built on `tracing`.

## API

- `logging::init(component: &str) -> Guard` — installs the global `tracing` subscriber and a panic hook. Call once per process, as early as possible (after `paths::ensure_dirs()`). Panics if a global subscriber is already set.
  - **File**: always on. Daily-rotated file in `paths::logs_dir()` named `<component>.<YYYY-MM-DD>.log`, plain text, written by a background thread (`tracing_appender::non_blocking`). If the file can't be opened, logging continues without it and an error is logged.
  - **stderr**: debug builds only, with ANSI colors.
  - **Filter**: `KUNE_LOG` with `EnvFilter` syntax (e.g. `KUNE_LOG=debug`, `KUNE_LOG=info,gpui=warn`). Unset or empty means `info`; invalid directives are ignored.
  - **`log` bridge**: records from the `log` crate (GPUI and other deps) are forwarded into `tracing` (via `tracing-subscriber`'s `tracing-log` feature).
- `Guard` — keep it alive until the process exits (`let _log_guard = …`, not `let _ = …`). Dropping it flushes and stops the file writer.

```rust
let _log_guard = logging::init("kune");
tracing::info!("started");
```

## Panics

The panic hook logs `thread '<name>' panicked at <location>:\n<message>\n<backtrace>` at `ERROR` with target `panic`; the backtrace is always captured, regardless of `RUST_BACKTRACE`. It then flushes the file writer itself, because GPUI runs app code inside `extern "C"` callbacks where panics abort instead of unwinding, so `Guard` would never drop. After a panic, file logging stops; stderr keeps working.

Release builds also run Rust's default hook afterwards; debug builds skip it since the stderr layer already printed the panic.

## Dependencies

- [`paths`](paths.md), `tracing`, `tracing-subscriber` (`env-filter`, `tracing-log`), `tracing-appender`
