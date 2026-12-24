use std::{
    io::{self, BufRead, BufReader, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use futures::{
    StreamExt as _,
    channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use settings::WindowState;

// On the new version's command line: `<port>:<token>` of the old one's socket.
const ARGUMENT: &str = "--updated-from";
const POLL: Duration = Duration::from_millis(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

// What the process that takes over needs to know. Versions of Kune can be far apart: only add
// fields, with a default.
#[derive(Clone, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Baton {
    // The version that was running.
    pub from: String,
    // How many threads were stopped at work.
    pub stopped: usize,
    // The version that didn't start, when this one is taking over again.
    pub failed: Option<String>,
}

// The old version's window, for the new one to open its own over it.
#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Stand {
    pub window: Option<WindowState>,
    pub active: bool,
    pub minimized: bool,
    // The native handle, on Windows.
    pub handle: Option<i64>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum FromOld {
    Baton(Baton),
    Show(Stand),
    #[serde(other)]
    Unknown,
}

#[derive(PartialEq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum FromNew {
    Hello {
        token: String,
    },
    // Everything but its window is up.
    Ready,
    // Its window has drawn.
    Shown,
    #[serde(other)]
    Unknown,
}

// The process taking over, as the old one sees it. Every wait ends with `false` if it exits or
// goes quiet, but only the caller puts a limit on the time.
pub struct Successor {
    child: Child,
    stream: TcpStream,
    messages: UnboundedReceiver<FromNew>,
}

impl Successor {
    // Blocks until it has connected, up to `timeout`.
    pub fn start(executable: &Path, baton: &Baton, timeout: Duration) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let token = token()?;
        let mut child = command(executable)
            .arg(ARGUMENT)
            .arg(format!("{}:{token}", listener.local_addr()?.port()))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        match accept(&listener, &token, &mut child, timeout) {
            Ok((mut stream, reader)) => {
                write(&mut stream, &FromOld::Baton(baton.clone()))?;
                Ok(Self {
                    child,
                    stream,
                    messages: read(reader)?,
                })
            }
            Err(error) => {
                let _ = child.kill();
                Err(error)
            }
        }
    }

    pub fn process_id(&self) -> u32 {
        self.child.id()
    }

    pub async fn ready(&mut self) -> bool {
        self.wait_for(FromNew::Ready).await
    }

    pub fn show(&mut self, stand: Stand) -> io::Result<()> {
        write(&mut self.stream, &FromOld::Show(stand))
    }

    pub async fn shown(&mut self) -> bool {
        self.wait_for(FromNew::Shown).await
    }

    async fn wait_for(&mut self, wanted: FromNew) -> bool {
        while let Some(message) = self.messages.next().await {
            if message == wanted {
                return true;
            }
        }
        false
    }

    // Blocks until it's gone, so its files can be moved.
    pub fn kill(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn command(executable: &Path) -> Command {
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut command = Command::new(executable);
    // macOS blocks signals on the background threads this runs on. The new version would inherit
    // that and never quit on SIGTERM, and neither would anything it starts.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        // SAFETY: only calls what's allowed between fork and exec.
        unsafe {
            command.pre_exec(|| {
                let mut none = std::mem::zeroed();
                libc::sigemptyset(&mut none);
                match libc::pthread_sigmask(libc::SIG_SETMASK, &none, std::ptr::null_mut()) {
                    0 => Ok(()),
                    error => Err(io::Error::from_raw_os_error(error)),
                }
            });
        }
    }
    command
}

fn accept(
    listener: &TcpListener,
    token: &str,
    child: &mut Child,
    timeout: Duration,
) -> io::Result<(TcpStream, BufReader<TcpStream>)> {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false)?;
                stream.set_nodelay(true)?;
                stream.set_read_timeout(Some(CONNECT_TIMEOUT))?;
                let mut reader = BufReader::new(stream.try_clone()?);
                // Anything on this machine can connect.
                if matches!(read_one(&mut reader), Ok(FromNew::Hello { token: sent }) if sent == token)
                {
                    stream.set_read_timeout(None)?;
                    return Ok((stream, reader));
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                if let Some(status) = child.try_wait()? {
                    return Err(io::Error::other(format!("it exited with {status}")));
                }
                thread::sleep(POLL);
            }
            Err(error) => return Err(error),
        }
    }
    Err(io::ErrorKind::TimedOut.into())
}

// The process handing over, as the new one sees it.
pub struct Predecessor {
    pub baton: Baton,
    stream: TcpStream,
    messages: UnboundedReceiver<FromOld>,
}

impl Predecessor {
    // `None` if this process wasn't started by an update, or whoever did is gone.
    pub fn connect() -> Option<Self> {
        let mut arguments = std::env::args().skip_while(|argument| argument != ARGUMENT);
        let address = arguments.nth(1)?;
        Self::connect_to(&address)
            .inspect_err(|error| tracing::warn!(%error, "couldn't reach the version before"))
            .ok()
    }

    fn connect_to(address: &str) -> io::Result<Self> {
        let (port, token) = (address.split_once(':'))
            .and_then(|(port, token)| Some((port.parse().ok()?, token.to_owned())))
            .ok_or(io::ErrorKind::InvalidInput)?;
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let mut stream = TcpStream::connect_timeout(&address, CONNECT_TIMEOUT)?;
        stream.set_nodelay(true)?;
        write(&mut stream, &FromNew::Hello { token })?;
        stream.set_read_timeout(Some(CONNECT_TIMEOUT))?;
        let mut reader = BufReader::new(stream.try_clone()?);
        let FromOld::Baton(baton) = read_one(&mut reader)? else {
            return Err(io::ErrorKind::InvalidData.into());
        };
        stream.set_read_timeout(None)?;
        Ok(Self {
            baton,
            stream,
            messages: read(reader)?,
        })
    }

    pub fn ready(&mut self) -> io::Result<()> {
        write(&mut self.stream, &FromNew::Ready)
    }

    // `None` if the old version went away first.
    pub async fn show(&mut self) -> Option<Stand> {
        while let Some(message) = self.messages.next().await {
            if let FromOld::Show(stand) = message {
                return Some(stand);
            }
        }
        None
    }

    pub fn shown(&mut self) -> io::Result<()> {
        write(&mut self.stream, &FromNew::Shown)
    }

    // Until the old process has ended.
    pub async fn gone(mut self) {
        while self.messages.next().await.is_some() {}
    }
}

fn token() -> io::Result<String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(io::Error::other)?;
    Ok(hex::encode(bytes))
}

fn write(stream: &mut TcpStream, message: &impl Serialize) -> io::Result<()> {
    let mut line = serde_json::to_vec(message)?;
    line.push(b'\n');
    stream.write_all(&line)
}

fn read_one<T: DeserializeOwned>(reader: &mut BufReader<TcpStream>) -> io::Result<T> {
    let mut line = String::new();
    if reader.read_line(&mut line)? == 0 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(serde_json::from_str(&line)?)
}

// Ends when the other side closes.
fn read<T: DeserializeOwned + Send + 'static>(
    mut reader: BufReader<TcpStream>,
) -> io::Result<UnboundedReceiver<T>> {
    let (tx, rx): (UnboundedSender<T>, _) = unbounded();
    thread::Builder::new()
        .name("kune-handoff".into())
        .spawn(move || {
            while let Ok(message) = read_one(&mut reader) {
                if tx.unbounded_send(message).is_err() {
                    return;
                }
            }
        })?;
    Ok(rx)
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;

    // Both ends in this process, without the child.
    fn pair(baton: Baton) -> (TcpStream, UnboundedReceiver<FromNew>, Predecessor) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let new = thread::spawn(move || Predecessor::connect_to(&format!("{port}:secret")));
        let (mut stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let hello: FromNew = read_one(&mut reader).unwrap();
        assert_eq!(
            hello,
            FromNew::Hello {
                token: "secret".into()
            }
        );
        write(&mut stream, &FromOld::Baton(baton)).unwrap();
        (stream, read(reader).unwrap(), new.join().unwrap().unwrap())
    }

    #[test]
    fn the_window_changes_hands() {
        let baton = Baton {
            from: "0.1.0".into(),
            stopped: 2,
            failed: None,
        };
        let (mut old, mut messages, mut new) = pair(baton.clone());
        assert_eq!(new.baton, baton);
        new.ready().unwrap();
        assert_eq!(block_on(messages.next()), Some(FromNew::Ready));
        let stand = Stand {
            active: true,
            handle: Some(42),
            ..Stand::default()
        };
        write(&mut old, &FromOld::Show(stand.clone())).unwrap();
        assert_eq!(block_on(new.show()), Some(stand));
        new.shown().unwrap();
        assert_eq!(block_on(messages.next()), Some(FromNew::Shown));
        old.shutdown(std::net::Shutdown::Both).unwrap();
        block_on(new.gone());
    }

    #[test]
    fn a_newer_versions_words_are_skipped() {
        let (mut old, _messages, mut new) = pair(Baton::default());
        old.write_all(b"{\"type\":\"dance\"}\n").unwrap();
        old.shutdown(std::net::Shutdown::Both).unwrap();
        assert_eq!(block_on(new.show()), None);
    }

    #[test]
    fn a_program_that_never_connects_isnt_waited_for() {
        let missing = Path::new("no-such-program-for-kune");
        let started = Successor::start(missing, &Baton::default(), Duration::from_secs(1));
        assert!(started.is_err());
    }

    #[cfg(unix)]
    #[test]
    fn the_new_version_can_be_told_to_quit() {
        use std::os::unix::process::ExitStatusExt as _;

        let status = thread::spawn(|| {
            // As on the background threads `Successor::start` runs on.
            // SAFETY: only changes this thread's mask.
            unsafe {
                let mut all = std::mem::zeroed();
                libc::sigfillset(&mut all);
                libc::pthread_sigmask(libc::SIG_BLOCK, &all, std::ptr::null_mut());
            }
            command(Path::new("/bin/sh"))
                .args(["-c", "kill -TERM $$; exit 0"])
                .status()
                .unwrap()
        });
        assert_eq!(status.join().unwrap().signal(), Some(libc::SIGTERM));
    }
}
