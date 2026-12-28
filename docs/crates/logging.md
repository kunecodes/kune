# logging

`tracing` setup, all in `src/lib.rs`. `init` writes a daily file named after the component in `logs_dir()` ([`paths`](paths.md)), and to stderr in debug builds. Only the newest `MAX_LOG_FILES` are kept; older ones are deleted when the app starts or a new day's file opens. `crates/kune/src/main.rs` calls it right after `paths::ensure_dirs`. Elsewhere, just use `tracing`'s macros.

`KUNE_LOG` filters both (`EnvFilter` syntax, default `info`): `KUNE_LOG=info,host=debug`.

- Keep the `Guard` until exit (`let _guard`, not `let _`): dropping it stops the file writer.
- `install_panic_hook` logs the panic with a backtrace and flushes the file itself: GPUI runs app code in `extern "C"` callbacks, where a panic aborts and the guard never drops. Look for the target `panic` in the log.
- After a panic nothing more reaches the file, even if the app lives on.
- If the file can't be opened, the app runs without it.
