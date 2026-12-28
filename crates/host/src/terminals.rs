use std::{
    collections::{HashMap, VecDeque},
    io::{Read, Write},
    ops::Range,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc as std_mpsc},
    thread,
    time::Duration,
};

use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize};
use protocol::{HostMessage, HostPath, Seq, TerminalData, TerminalId, TerminalSize};
use tokio::{
    runtime::Handle,
    sync::{mpsc, watch},
};

use crate::{HostError, images::on_another_share, shell_folder::ShellFolder};

// Output kept for clients that reconnect, about as much as fits their scrollback.
const MAX_LOG: usize = 1024 * 1024;
const MAX_CHUNK: usize = 64 * 1024;
// Between chunks while there's a lot to send. Output comes faster than anyone can draw it, and
// what piles up in the log meanwhile goes out as one.
const PACE: Duration = Duration::from_millis(4);
// A client that's gone for good never closes its terminals.
const ABANDONED: Duration = Duration::from_secs(30 * 60);
// For output still on its way when the shell has ended.
const DRAIN: Duration = Duration::from_secs(2);

// What terminals run, if not this device's usual shell.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Shell {
    Program(PathBuf),
    // A Linux distribution on Windows.
    Wsl(String),
}

// The shells running on this host. They have no stored state and end with it.
#[derive(Clone, Default)]
pub(crate) struct Terminals(Arc<Mutex<HashMap<TerminalId, Arc<Terminal>>>>);

struct Terminal {
    dir: PathBuf,
    io: std_mpsc::Sender<Io>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    log: Mutex<Log>,
    folder: ShellFolder,
    changed: watch::Sender<()>,
}

enum Io {
    Input(Vec<u8>),
    Resize(TerminalSize),
    Close,
}

fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

// Any program's output can name a folder as the shell's, so not one on just any server.
pub(crate) fn can_start_in(folder: &Path, root: &Path) -> bool {
    folder.is_absolute() && !on_another_share(root, folder) && folder.is_dir()
}

impl Terminals {
    // Blocks while the shell starts. A terminal that's already there is left as it is.
    pub fn open(
        &self,
        id: TerminalId,
        shell: Option<&Shell>,
        dir: &Path,
        size: TerminalSize,
    ) -> Result<(), HostError> {
        if lock(&self.0).contains_key(&id) {
            return Ok(());
        }
        if !dir.is_dir() {
            let message = format!("the folder {} isn't there", dir.display());
            return Err(HostError::NotFound(message));
        }
        let terminal = Terminal::start(shell, dir, size)
            .map_err(|error| HostError::InvalidState(format!("couldn't start a shell: {error}")))?;
        let mut terminals = lock(&self.0);
        if terminals.contains_key(&id) {
            terminal.close();
            return Ok(());
        }
        terminals.insert(id, terminal.clone());
        drop(terminals);
        self.expire(id, &terminal);
        Ok(())
    }

    pub fn input(&self, id: TerminalId, data: TerminalData) {
        self.io(id, Io::Input(data.0));
    }

    pub fn resize(&self, id: TerminalId, size: TerminalSize) {
        self.io(id, Io::Resize(size));
    }

    fn io(&self, id: TerminalId, io: Io) {
        if let Some(terminal) = self.get(id) {
            let _ = terminal.io.send(io);
        }
    }

    pub fn close(&self, id: TerminalId) {
        let terminal = lock(&self.0).remove(&id);
        if let Some(terminal) = terminal {
            terminal.close();
        }
    }

    pub fn close_all(&self) {
        let terminals = std::mem::take(&mut *lock(&self.0));
        for terminal in terminals.into_values() {
            terminal.close();
        }
    }

    // Ends the shells that were started in a folder, so it can be deleted.
    pub async fn close_in(&self, folder: &Path) {
        let inside: Vec<_> = (lock(&self.0))
            .extract_if(|_, terminal| terminal.dir.starts_with(folder))
            .map(|(_, terminal)| terminal)
            .collect();
        for terminal in &inside {
            terminal.close();
        }
        let ended = async {
            for terminal in &inside {
                let mut changed = terminal.changed.subscribe();
                while lock(&terminal.log).exited.is_none() {
                    if changed.changed().await.is_err() {
                        break;
                    }
                }
            }
        };
        let _ = tokio::time::timeout(2 * DRAIN, ended).await;
    }

    fn get(&self, id: TerminalId) -> Option<Arc<Terminal>> {
        lock(&self.0).get(&id).cloned()
    }

    // Sends a client the output from `since` on, until the shell has ended.
    pub async fn forward(self, id: TerminalId, since: Option<Seq>, tx: mpsc::Sender<HostMessage>) {
        let Some(terminal) = self.get(id) else {
            let gone = HostMessage::TerminalExited {
                terminal_id: id,
                code: None,
            };
            let _ = tx.send(gone).await;
            return;
        };
        let mut changed = terminal.changed.subscribe();
        lock(&terminal.log).watch(1);
        let _watching = Watching {
            terminals: self,
            id,
            terminal: terminal.clone(),
        };
        let mut at = since.map(|seq| seq.0);
        let mut folder = None;
        loop {
            changed.borrow_and_update();
            let next = lock(&terminal.log).next(&mut at);
            match next {
                Next::Output {
                    data,
                    reset,
                    replay,
                } => {
                    let big = data.len() >= MAX_CHUNK / 4;
                    let output = HostMessage::TerminalOutput {
                        terminal_id: id,
                        seq: Seq(at.unwrap_or_default()),
                        data: TerminalData(data),
                        reset,
                        replay,
                    };
                    if tx.send(output).await.is_err() {
                        return;
                    }
                    if big {
                        tokio::time::sleep(PACE).await;
                    }
                }
                Next::Exited(code) => {
                    let exited = HostMessage::TerminalExited {
                        terminal_id: id,
                        code: Some(code),
                    };
                    let _ = tx.send(exited).await;
                    return;
                }
                Next::Wait => {
                    // A shell prints its prompt after going to another folder.
                    let now = terminal.folder.get();
                    if let Some(path) = now.as_deref().filter(|_| now != folder) {
                        let moved = HostMessage::TerminalFolder {
                            terminal_id: id,
                            path: HostPath::from(path),
                        };
                        if tx.send(moved).await.is_err() {
                            return;
                        }
                        folder = now;
                    }
                    if changed.changed().await.is_err() {
                        return;
                    }
                }
            }
        }
    }

    // Closes the terminal if nobody starts watching it for long enough.
    fn expire(&self, id: TerminalId, terminal: &Arc<Terminal>) {
        let Ok(runtime) = Handle::try_current() else {
            return;
        };
        let (terminals, terminal) = (self.clone(), Arc::downgrade(terminal));
        let Some(watch) = terminal.upgrade().map(|terminal| lock(&terminal.log).watch) else {
            return;
        };
        runtime.spawn(async move {
            tokio::time::sleep(ABANDONED).await;
            let abandoned =
                (terminal.upgrade()).is_some_and(|terminal| lock(&terminal.log).watch == watch);
            if abandoned {
                tracing::info!(%id, "closing a terminal nobody watches");
                terminals.close(id);
            }
        });
    }
}

struct Watching {
    terminals: Terminals,
    id: TerminalId,
    terminal: Arc<Terminal>,
}

impl Drop for Watching {
    fn drop(&mut self) {
        let watchers = lock(&self.terminal.log).watch(-1);
        if watchers == 0 {
            self.terminals.expire(self.id, &self.terminal);
        }
    }
}

impl Terminal {
    fn start(shell: Option<&Shell>, dir: &Path, size: TerminalSize) -> Result<Arc<Self>, String> {
        let mut command = command(shell)?;
        command.cwd(dir);
        let pty = portable_pty::native_pty_system()
            .openpty(pty_size(size))
            .map_err(|error| format!("{error:#}"))?;
        let mut child = (pty.slave.spawn_command(command)).map_err(|error| format!("{error:#}"))?;
        // Holding on to it would keep the reader from ever seeing the end.
        drop(pty.slave);
        let master = pty.master;
        let mut reader = (master.try_clone_reader()).map_err(|error| format!("{error:#}"))?;
        let writer = (master.take_writer()).map_err(|error| format!("{error:#}"))?;

        let (io, incoming) = std_mpsc::channel();
        let terminal = Arc::new(Self {
            dir: dir.to_owned(),
            io: io.clone(),
            killer: Mutex::new(child.clone_killer()),
            log: Mutex::default(),
            folder: ShellFolder::new(child.process_id()),
            changed: watch::Sender::new(()),
        });

        // Threads, as all three block for as long as the shell runs.
        let (drained_tx, drained) = std_mpsc::channel::<()>();
        spawn("terminal-read", {
            let terminal = terminal.clone();
            move || {
                let mut buffer = vec![0; MAX_CHUNK];
                while let Ok(read @ 1..) = reader.read(&mut buffer) {
                    terminal.folder.read(&buffer[..read]);
                    lock(&terminal.log).push(&buffer[..read]);
                    terminal.changed.send_replace(());
                }
                drop(drained_tx);
            }
        })?;
        spawn("terminal-write", move || write(master, writer, incoming))?;
        spawn("terminal-wait", {
            let terminal = terminal.clone();
            move || {
                let code = child.wait().map_or(1, |status| status.exit_code());
                // On Windows the output only ends once the console is closed.
                let _ = io.send(Io::Close);
                let _ = drained.recv_timeout(DRAIN);
                lock(&terminal.log).exited = Some(code);
                terminal.changed.send_replace(());
            }
        })?;
        Ok(terminal)
    }

    fn close(&self) {
        // portable-pty reports success as an error on Windows.
        let _ = lock(&self.killer).kill();
        // Also ends what the shell started: closing the terminal hangs up on all of it.
        let _ = self.io.send(Io::Close);
    }
}

fn spawn(name: &str, run: impl FnOnce() + Send + 'static) -> Result<(), String> {
    let thread = thread::Builder::new().name(name.into()).spawn(run);
    thread.map(|_| ()).map_err(|error| error.to_string())
}

// Apart from the connection, as writing waits for the program to read.
fn write(
    master: Box<dyn MasterPty + Send>,
    mut writer: Box<dyn Write + Send>,
    incoming: std_mpsc::Receiver<Io>,
) {
    for io in incoming {
        match io {
            Io::Input(data) => {
                let written = writer.write_all(&data).and_then(|()| writer.flush());
                if let Err(error) = written {
                    tracing::debug!(%error, "couldn't write to a terminal");
                }
            }
            Io::Resize(size) => {
                if let Err(error) = master.resize(pty_size(size)) {
                    tracing::debug!(%error, "couldn't resize a terminal");
                }
            }
            Io::Close => break,
        }
    }
}

fn pty_size(size: TerminalSize) -> PtySize {
    PtySize {
        // ConPTY takes signed sizes and refuses 0.
        cols: size.cols.clamp(1, 1000),
        rows: size.rows.clamp(1, 1000),
        pixel_width: 0,
        pixel_height: 0,
    }
}

fn command(shell: Option<&Shell>) -> Result<CommandBuilder, String> {
    let mut command = match shell {
        // Not followed, as programs from the Microsoft Store are links that can't be.
        Some(Shell::Program(path)) if path.symlink_metadata().is_err() => {
            return Err(format!("{} isn't there", path.display()));
        }
        Some(Shell::Program(path)) => program(path),
        Some(Shell::Wsl(distribution)) => wsl(distribution)?,
        None => usual_shell(),
    };
    command.env("TERM", "xterm-256color");
    command.env("COLORTERM", "truecolor");
    command.env("TERM_PROGRAM", "kune");
    command.env("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"));
    // Set when Kune itself runs inside Claude Code, which then refuses to start in here.
    command.env_remove("CLAUDECODE");
    // Apps opened from the Finder have no locale, and programs then print `?` for non-ASCII.
    if cfg!(target_os = "macos")
        && ["LC_ALL", "LC_CTYPE", "LANG"]
            .iter()
            .all(|name| std::env::var_os(name).is_none())
    {
        command.env("LANG", "en_US.UTF-8");
    }
    // Git Bash otherwise may start in the home folder.
    if cfg!(windows) {
        command.env("CHERE_INVOKING", "1");
    }
    Ok(command)
}

fn wsl(distribution: &str) -> Result<CommandBuilder, String> {
    let path = which::which("wsl").map_err(|_| "WSL isn't installed".to_owned())?;
    let mut command = CommandBuilder::new(path);
    command.args(["--distribution", distribution]);
    // The variables it takes along into Linux.
    let mut shared = std::env::var("WSLENV").unwrap_or_default();
    for name in ["COLORTERM", "TERM_PROGRAM", "TERM_PROGRAM_VERSION"] {
        if !shared.is_empty() {
            shared.push(':');
        }
        shared.push_str(name);
    }
    command.env("WSLENV", shared);
    Ok(command)
}

fn program(path: &Path) -> CommandBuilder {
    // With backslashes on Windows: cmd takes the parts of its own path after a `/` for options.
    let path: PathBuf = path.components().collect();
    let mut command = CommandBuilder::new(&path);
    let name = path.file_stem().unwrap_or_default().to_string_lossy();
    match name.to_lowercase().as_str() {
        "pwsh" | "powershell" => command.arg("-NoLogo"),
        // Login shells read the profile, where Git Bash, too, gets its `PATH`.
        "bash" | "dash" | "fish" | "ksh" | "nu" | "sh" | "zsh" => command.args(["-l", "-i"]),
        _ => {}
    }
    #[cfg(windows)]
    crate::shell_folder::report(&name.to_lowercase(), &mut command);
    command
}

#[cfg(windows)]
fn usual_shell() -> CommandBuilder {
    let powershell = (["pwsh", "powershell"].iter()).find_map(|name| which::which(name).ok());
    powershell.map_or_else(CommandBuilder::new_default_prog, |path| program(&path))
}

// The user's own, as a login shell, so it has the `PATH` an app started from the desktop lacks.
#[cfg(not(windows))]
fn usual_shell() -> CommandBuilder {
    CommandBuilder::new_default_prog()
}

#[derive(Default)]
struct Log {
    bytes: VecDeque<u8>,
    // Counted from the shell's first byte, like all positions here.
    end: u64,
    // How far anyone has been sent it.
    sent: u64,
    exited: Option<u32>,
    watchers: i32,
    // Goes up whenever `watchers` changes.
    watch: u64,
}

#[derive(PartialEq, Eq, Debug)]
enum Next {
    Output {
        data: Vec<u8>,
        reset: bool,
        replay: bool,
    },
    Exited(u32),
    Wait,
}

impl Log {
    fn push(&mut self, bytes: &[u8]) {
        self.bytes.extend(bytes);
        self.end += bytes.len() as u64;
        let excess = self.bytes.len().saturating_sub(MAX_LOG);
        self.bytes.drain(..excess);
    }

    fn start(&self) -> u64 {
        self.end - self.bytes.len() as u64
    }

    fn watch(&mut self, change: i32) -> i32 {
        self.watch += 1;
        self.watchers += change;
        self.watchers
    }

    // What to send a client that has everything up to `at`, which it moves on.
    fn next(&mut self, at: &mut Option<u64>) -> Next {
        let start = self.start();
        let (from, reset) = match *at {
            Some(at) if (start..=self.end).contains(&at) => (at, false),
            None if start == 0 => (0, false),
            _ => (start + self.first_line(), true),
        };
        if from == self.end && !reset {
            return self.exited.map_or(Next::Wait, Next::Exited);
        }
        let mut to = self.end.min(from + MAX_CHUNK as u64);
        let replay = from < self.sent;
        if replay {
            to = to.min(self.sent);
        }
        self.sent = self.sent.max(to);
        *at = Some(to);
        Next::Output {
            data: self.copy((from - start) as usize..(to - start) as usize),
            reset,
            replay,
        }
    }

    // The log can begin in the middle of a character or an escape sequence.
    fn first_line(&self) -> u64 {
        let newline = (self.bytes.iter().take(MAX_CHUNK)).position(|byte| *byte == b'\n');
        newline.map_or(0, |at| at as u64 + 1)
    }

    fn copy(&self, range: Range<usize>) -> Vec<u8> {
        self.bytes.range(range).copied().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_client_too_far_behind_starts_over_at_a_line() {
        let mut log = Log::default();
        log.push(b"start");
        let mut at = None;
        log.next(&mut at);
        log.push(&vec![b'x'; MAX_LOG]);
        log.push(b"\nlast");
        assert_eq!(log.bytes.len(), MAX_LOG);
        // No line begins near the front, so it's cut anywhere.
        let Next::Output { reset, data, .. } = log.next(&mut at) else {
            panic!("expected output");
        };
        assert!(reset);
        assert_eq!(data.len(), MAX_CHUNK);

        let mut log = Log::default();
        log.push(b"a\nb");
        log.push(&vec![b'x'; MAX_LOG - 2]);
        assert_eq!(log.start(), 1);
        let mut at = None;
        let Next::Output { reset, data, .. } = log.next(&mut at) else {
            panic!("expected output");
        };
        assert!(reset);
        assert_eq!(data[..2], *b"bx");
    }
}
