use std::{
    fs::{File, OpenOptions, TryLockError},
    io::{self, BufRead, BufReader, Read, Write},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result};
use futures::{
    StreamExt,
    channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded},
};
use gpui::{App, Global};
use interprocess::{
    ConnectWaitMode,
    local_socket::{ConnectOptions, Listener, ListenerOptions, Name, Stream, prelude::*},
};
use serde::{Deserialize, Serialize};

const CONNECT_DEADLINE: Duration = Duration::from_secs(5);
const RETRY_INTERVAL: Duration = Duration::from_millis(100);
const MAX_MESSAGE_LEN: u64 = 64 * 1024;

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Message {
    Activate,
}

pub struct Primary {
    lock: File,
    messages: Option<UnboundedReceiver<Message>>,
}

struct InstanceLock {
    _file: File,
}

impl Global for InstanceLock {}

fn open_lock() -> Result<(File, Name<'static>)> {
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(paths::lock_file())
        .with_context(|| format!("failed to open {}", paths::lock_file().display()))?;
    let name = socket_name().context("invalid single-instance socket name")?;
    Ok((lock, name))
}

// From an instance that's quitting, so it gets no message.
pub fn take_over() -> Result<Primary> {
    let (lock, name) = open_lock()?;
    let deadline = Instant::now() + CONNECT_DEADLINE;
    while let Err(error) = lock.try_lock() {
        if Instant::now() >= deadline {
            return Err(error).context("the instance before didn't let go of the lock");
        }
        thread::sleep(RETRY_INTERVAL);
    }
    Ok(Primary::start(lock, name))
}

/// `None` means another instance is running and got `message`; the caller should exit.
pub fn acquire(message: Message) -> Result<Option<Primary>> {
    let (lock, name) = open_lock()?;
    let deadline = Instant::now() + CONNECT_DEADLINE;
    loop {
        match lock.try_lock() {
            Ok(()) => return Ok(Some(Primary::start(lock, name))),
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Error(err)) => {
                return Err(err).context("failed to lock the single-instance lock file");
            }
        }

        // The lock holder may not be listening yet, or may be shutting down,
        // so retry both the connection and the lock until the deadline.
        match send(&name, &message) {
            Ok(()) => return Ok(None),
            Err(err) if Instant::now() < deadline => {
                tracing::debug!(%err, "running instance not reachable yet; retrying");
                thread::sleep(RETRY_INTERVAL);
            }
            Err(err) => {
                return Err(err).context("Kune is already running but isn't responding");
            }
        }
    }
}

impl Primary {
    fn start(lock: File, name: Name<'static>) -> Self {
        let messages = match listen(name) {
            Ok(listener) => {
                let (tx, rx) = unbounded();
                let spawned = thread::Builder::new()
                    .name("single-instance".into())
                    .spawn(move || accept_loop(listener, tx));
                match spawned {
                    Ok(_) => Some(rx),
                    Err(err) => {
                        tracing::error!(%err, "failed to spawn the single-instance thread");
                        None
                    }
                }
            }
            Err(err) => {
                tracing::error!(
                    %err,
                    path = %paths::socket_path().display(),
                    "failed to listen on the single-instance socket"
                );
                None
            }
        };
        Self { lock, messages }
    }

    pub fn serve(self, cx: &mut App) {
        cx.set_global(InstanceLock { _file: self.lock });
        let Some(mut messages) = self.messages else {
            return;
        };
        cx.spawn(async move |cx| {
            while let Some(message) = messages.next().await {
                cx.update(|cx| handle(message, cx));
            }
        })
        .detach();
    }
}

fn handle(message: Message, cx: &mut App) {
    tracing::info!(?message, "received message from another instance");
    match message {
        Message::Activate => {
            cx.activate(true);
            if let Some(window) = cx.windows().into_iter().next() {
                window
                    .update(cx, |_, window, _| window.activate_window())
                    .ok();
            }
        }
    }
}

fn socket_name() -> io::Result<Name<'static>> {
    #[cfg(windows)]
    {
        use interprocess::local_socket::GenericNamespaced;
        // Pipe names are machine-wide and can't contain `\`, so derive one from
        // the socket path to keep users and dev/release builds apart.
        let path = paths::socket_path().to_string_lossy().replace('\\', "/");
        format!("kune:{path}").to_ns_name::<GenericNamespaced>()
    }
    #[cfg(not(windows))]
    {
        use interprocess::local_socket::GenericFilePath;
        paths::socket_path().to_fs_name::<GenericFilePath>()
    }
}

fn listen(name: Name<'static>) -> io::Result<Listener> {
    // We hold the lock, so an existing socket file is stale.
    ListenerOptions::new()
        .name(name)
        .try_overwrite(true)
        .create_sync()
}

fn accept_loop(listener: Listener, tx: UnboundedSender<Message>) {
    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                let tx = tx.clone();
                thread::spawn(move || read_messages(stream, tx));
            }
            Err(err) => tracing::warn!(%err, "failed to accept single-instance connection"),
        }
    }
}

fn read_messages(stream: Stream, tx: UnboundedSender<Message>) {
    let reader = BufReader::new(stream.take(MAX_MESSAGE_LEN));
    for line in reader.lines() {
        let line = match line {
            Ok(line) => line,
            Err(err) => {
                tracing::warn!(%err, "failed to read single-instance message");
                return;
            }
        };
        match serde_json::from_str(&line) {
            Ok(message) => {
                if tx.unbounded_send(message).is_err() {
                    return;
                }
            }
            Err(err) => tracing::warn!(%err, line, "invalid single-instance message"),
        }
    }
}

fn send(name: &Name<'static>, message: &Message) -> io::Result<()> {
    let mut stream = ConnectOptions::new()
        .name(name.borrow())
        .wait_mode(ConnectWaitMode::Timeout(Duration::from_secs(1)))
        .connect_sync()?;
    let mut line = serde_json::to_vec(message)?;
    line.push(b'\n');
    stream.write_all(&line)?;
    stream.flush()
}
