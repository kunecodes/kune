use std::{
    backtrace::Backtrace,
    panic,
    sync::{Arc, Mutex},
};

use tracing_appender::{
    non_blocking::WorkerGuard,
    rolling::{Builder, Rotation},
};
use tracing_subscriber::{
    EnvFilter, filter::LevelFilter, fmt, layer::SubscriberExt, util::SubscriberInitExt,
};

const MAX_LOG_FILES: usize = 14;

type Worker = Arc<Mutex<Option<WorkerGuard>>>;

#[must_use = "file logs are lost unless the guard lives until exit"]
pub struct Guard(Worker);

impl Drop for Guard {
    fn drop(&mut self) {
        flush(&self.0);
    }
}

pub fn init(component: &str) -> Guard {
    let filter = EnvFilter::builder()
        .with_default_directive(LevelFilter::INFO.into())
        .with_env_var("KUNE_LOG")
        .from_env_lossy();

    let (file_layer, worker, file_error) = match Builder::new()
        .rotation(Rotation::DAILY)
        .filename_prefix(component)
        .filename_suffix("log")
        .max_log_files(MAX_LOG_FILES)
        .build(paths::logs_dir())
    {
        Ok(appender) => {
            let (writer, worker) = tracing_appender::non_blocking(appender);
            let layer = fmt::layer().with_ansi(false).with_writer(writer);
            (Some(layer), Some(worker), None)
        }
        Err(e) => (None, None, Some(e)),
    };

    let stderr_layer = cfg!(debug_assertions).then(|| fmt::layer().with_writer(std::io::stderr));

    tracing_subscriber::registry()
        .with(filter)
        .with(stderr_layer)
        .with(file_layer)
        .init();

    if let Some(e) = file_error {
        tracing::error!(
            "failed to open log file in {}: {e}",
            paths::logs_dir().display()
        );
    }

    let worker = Arc::new(Mutex::new(worker));
    install_panic_hook(worker.clone());
    Guard(worker)
}

fn install_panic_hook(worker: Worker) {
    let default_hook = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let thread = thread.name().unwrap_or("<unnamed>");
        let location = info.location().map(|l| l.to_string()).unwrap_or_default();
        let message = info.payload_as_str().unwrap_or("Box<dyn Any>");
        let backtrace = Backtrace::force_capture();
        tracing::error!(
            target: "panic",
            "thread '{thread}' panicked at {location}:\n{message}\n{backtrace}"
        );

        // GPUI runs app code in `extern "C"` callbacks, so panics there abort without
        // unwinding and `Guard` never drops. Flush here; later file logs are dropped.
        flush(&worker);

        // Debug builds already print the panic via the stderr layer.
        if !cfg!(debug_assertions) {
            default_hook(info);
        }
    }));
}

fn flush(worker: &Mutex<Option<WorkerGuard>>) {
    // `try_lock` so a panic while flushing can't deadlock the panic hook.
    if let Ok(mut worker) = worker.try_lock() {
        drop(worker.take());
    }
}
