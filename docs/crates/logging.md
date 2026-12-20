# logging

`tracing` setup: a daily file in `logs_dir()`, stderr in debug builds, filtered by `KUNE_LOG` (`EnvFilter` syntax, default `info`).

- Keep the `Guard` until exit (`let _guard`, not `let _`): dropping it stops the file writer.
- The panic hook flushes the file itself: GPUI runs app code in `extern "C"` callbacks, where a panic aborts and the guard never drops.
