use std::{
    path::{Path, PathBuf},
    process::{Output, Stdio},
    sync::{Arc, Mutex, MutexGuard, RwLock, RwLockReadGuard, RwLockWriteGuard},
    time::Duration,
};

use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::{Child, Command},
};

use super::{HarnessError, shell_path};

const SIGN_IN_START_TIMEOUT: Duration = Duration::from_secs(30);
const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(10 * 60);

// Without this, a GUI app spawning a console program flashes a window.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

// A harness's CLI: the path asked for (`None`: `command` on `PATH`), the binary found there, and
// its version once known.
#[derive(Clone)]
pub(super) struct Binary {
    command: &'static str,
    path: Arc<RwLock<Option<PathBuf>>>,
    found: Arc<RwLock<Option<PathBuf>>>,
    version: Arc<RwLock<Option<String>>>,
}

impl Binary {
    // The version is read on a thread of its own, so it's `None` until `--version` answers.
    pub(super) fn new(command: &'static str, path: Option<&Path>) -> Self {
        let binary = Self {
            command,
            path: Arc::new(RwLock::new(path.map(Path::to_owned))),
            found: Arc::new(RwLock::new(find_quickly(command, path))),
            version: Arc::new(RwLock::new(None)),
        };
        if let Some(found) = binary.found() {
            let version = binary.version.clone();
            let spawned = std::thread::Builder::new()
                .name(format!("kune-{command}-version"))
                .spawn(move || {
                    let read = read_version(&found);
                    let mut version = write(&version);
                    if version.is_none() {
                        *version = read;
                    }
                });
            if let Err(error) = spawned {
                tracing::warn!(%error, "couldn't read the {command} version");
            }
        }
        binary
    }

    pub(super) fn found(&self) -> Option<PathBuf> {
        read(&self.found).clone()
    }

    pub(super) fn version(&self) -> Option<String> {
        read(&self.version).clone()
    }

    pub(super) fn set_version(&self, version: Option<String>) {
        *write(&self.version) = version;
    }

    pub(super) fn set_path(&self, path: Option<PathBuf>) {
        let found = find_quickly(self.command, path.as_deref());
        *write(&self.path) = path;
        *write(&self.found) = found;
        *write(&self.version) = None;
    }

    // For the host's start: looks where `new` didn't, if that found nothing. `true` when it's there.
    pub(super) async fn load(&self) -> bool {
        if self.found().is_some() {
            return false;
        }
        let Ok(found) = self.locate().await else {
            return false;
        };
        let version = tokio::task::spawn_blocking(move || read_version(&found)).await;
        self.set_version(version.ok().flatten());
        true
    }

    // Looks for it again, since it may have been installed or moved; again if `set_path`
    // changed the path meanwhile. Not found, the error is for a path that was asked for.
    pub(super) async fn locate(&self) -> Result<PathBuf, Option<String>> {
        let (requested, found) = loop {
            let requested = read(&self.path).clone();
            let (command, lookup) = (self.command, requested.clone());
            let found = tokio::task::spawn_blocking(move || find(command, lookup.as_deref()))
                .await
                .ok()
                .flatten();
            if *read(&self.path) == requested {
                break (requested, found);
            }
        };
        *write(&self.found) = found.clone();
        found.ok_or_else(|| {
            self.set_version(None);
            requested.map(|path| format!("{} wasn't found.", path.display()))
        })
    }
}

// Blocking: may ask the login shell for its `PATH`.
fn find(command: &str, path: Option<&Path>) -> Option<PathBuf> {
    find_quickly(command, path).or_else(|| {
        if path.is_some() {
            return None;
        }
        which::which_in_global(command, shell_path::refresh())
            .ok()?
            .next()
    })
}

fn find_quickly(command: &str, path: Option<&Path>) -> Option<PathBuf> {
    if let Some(path) = path {
        return which::which(path).ok();
    }
    which::which(command)
        .ok()
        .or_else(|| find_in(command, install_dirs()))
}

fn find_in(command: &str, dirs: Vec<PathBuf>) -> Option<PathBuf> {
    let dirs = std::env::join_paths(dirs).ok()?;
    which::which_in_global(command, Some(dirs)).ok()?.next()
}

// Where the CLIs' installers, Homebrew, npm and Bun put them. `PATH` can lack these: an app opened
// from the Finder doesn't get the shell's, and one that's running keeps the `PATH` from before an
// installer changed it.
fn install_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = std::env::home_dir() {
        dirs.push(home.join(".local/bin"));
        dirs.push(home.join(".bun/bin"));
    }
    if cfg!(windows) {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            dirs.push(Path::new(&local).join("Programs/OpenAI/Codex/bin"));
        }
        if let Some(roaming) = std::env::var_os("APPDATA") {
            dirs.push(Path::new(&roaming).join("npm"));
        }
    } else {
        dirs.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    }
    dirs
}

fn read<T>(lock: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(|e| e.into_inner())
}

fn write<T>(lock: &RwLock<T>) -> RwLockWriteGuard<'_, T> {
    lock.write().unwrap_or_else(|e| e.into_inner())
}

// Every start of a CLI goes through this, for the `PATH` it and what it runs need.
pub(super) fn command(binary: &Path) -> Command {
    let mut command = Command::new(binary);
    if let Some(path) = shell_path::get() {
        command.env("PATH", path);
    }
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);
    command
}

// Blocking: `<binary> --version`, for a harness's first `info()`.
fn read_version(binary: &Path) -> Option<String> {
    let mut command = command(binary).into_std();
    command
        .arg("--version")
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    let output = command.output().ok()?;
    parse_version(&String::from_utf8_lossy(&output.stdout))
}

pub(super) fn parse_version(text: &str) -> Option<String> {
    (text.split_whitespace())
        .map(|word| word.trim_start_matches('v'))
        .find(|word| word.starts_with(|c: char| c.is_ascii_digit()) && word.contains('.'))
        .map(str::to_owned)
}

pub(super) fn last_lines(text: &str) -> String {
    let text = strip_ansi(text);
    let lines: Vec<&str> = (text.lines())
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    lines[lines.len().saturating_sub(4)..].join(" ")
}

// The last lines a command printed, else its exit status.
pub(super) fn complaint(name: &str, output: &Output) -> String {
    let stderr = last_lines(&String::from_utf8_lossy(&output.stderr));
    if !stderr.is_empty() {
        return stderr;
    }
    let stdout = last_lines(&String::from_utf8_lossy(&output.stdout));
    if !stdout.is_empty() {
        return stdout;
    }
    format!("{name} exited with {}.", output.status)
}

pub(super) fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('[') => {
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            Some(']') => {
                while let Some(c) = chars.next() {
                    if c == '\u{7}' || (c == '\u{1b}' && chars.next_if_eq(&'\\').is_some()) {
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out
}

// Blocking. ring is deprecated for its lack of post-quantum key exchange, which a public
// version number doesn't need; aws-lc-rs needs CMake and NASM to build on Windows.
#[allow(deprecated)]
pub(super) fn http_get(url: &str, timeout: Duration) -> Result<String, HarnessError> {
    let failed = |error: ureq::Error| HarnessError::Failed(error.to_string());
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::Rustls)
        .unversioned_rustls_crypto_provider(provider)
        .build();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .tls_config(tls)
        .build()
        .into();
    let mut response = agent.get(url).call().map_err(failed)?;
    response.body_mut().read_to_string().map_err(failed)
}

// What a CLI prints to stdout and stderr, as one text.
#[derive(Clone, Default)]
pub(super) struct Printed(Arc<Mutex<String>>);

impl Printed {
    pub(super) fn collect(child: &mut Child) -> Self {
        let printed = Self::default();
        if let Some(stdout) = child.stdout.take() {
            tokio::spawn(printed.clone().read(stdout));
        }
        if let Some(stderr) = child.stderr.take() {
            tokio::spawn(printed.clone().read(stderr));
        }
        printed
    }

    async fn read(self, mut reader: impl AsyncRead + Unpin) {
        let mut buf = [0u8; 4096];
        while let Ok(n) = reader.read(&mut buf).await {
            if n == 0 {
                break;
            }
            self.text().push_str(&String::from_utf8_lossy(&buf[..n]));
        }
    }

    pub(super) fn text(&self) -> MutexGuard<'_, String> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    // The last lines printed after the last `marker`, or all of them without it.
    fn last_lines_after(&self, marker: &str) -> String {
        let text = self.text();
        let after = (text.rsplit_once(marker)).map_or(text.as_str(), |(_, rest)| rest);
        last_lines(after)
    }
}

// The URL a sign-in command prints for when the browser didn't open.
pub(super) async fn sign_in_page(
    child: &mut Child,
    printed: &Printed,
    name: &str,
) -> Result<String, HarnessError> {
    let failed = HarnessError::Failed;
    let deadline = tokio::time::Instant::now() + SIGN_IN_START_TIMEOUT;
    loop {
        if let Some(url) = sign_in_url(&printed.text()) {
            return Ok(url);
        }
        if let Ok(Some(_)) = child.try_wait() {
            tokio::time::sleep(Duration::from_millis(50)).await;
            let message = last_lines(&printed.text());
            return Err(failed(if message.is_empty() {
                format!("{name} stopped before showing a sign-in page.")
            } else {
                message
            }));
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(failed(format!("{name} didn't show a sign-in page.")));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

// Waits for the sign-in command to exit. Failing, the error is what it printed after
// `marker`, so not the page's URL or a prompt.
pub(super) async fn signed_in(
    mut child: Child,
    printed: Printed,
    marker: &str,
) -> Result<(), HarnessError> {
    let failed = HarnessError::Failed;
    let status = match tokio::time::timeout(SIGN_IN_TIMEOUT, child.wait()).await {
        Ok(Ok(status)) => status,
        Ok(Err(error)) => return Err(failed(error.to_string())),
        Err(_) => return Err(failed("The sign-in timed out.".into())),
    };
    // Lets the readers take in the last of what it printed.
    tokio::time::sleep(Duration::from_millis(50)).await;
    if status.success() {
        return Ok(());
    }
    let message = printed.last_lines_after(marker);
    Err(failed(if message.is_empty() {
        "The sign-in failed. Try again.".into()
    } else {
        message
    }))
}

// Only a URL followed by whitespace, so one still arriving isn't taken half-written.
fn sign_in_url(output: &str) -> Option<String> {
    let text = strip_ansi(output);
    let start = text.find("https://")?;
    let rest = &text[start..];
    let end = rest.find(char::is_whitespace)?;
    Some(rest[..end].to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_whole_sign_in_url() {
        let printed = "If the browser didn't open, visit: \u{1b}[1mhttps://claude.com/oauth?x=1";
        assert_eq!(sign_in_url(printed), None);
        let printed = format!("{printed}\u{1b}[0m\nPaste code here if prompted > ");
        assert_eq!(
            sign_in_url(&printed).as_deref(),
            Some("https://claude.com/oauth?x=1")
        );
        let codex = "Starting local login server on http://localhost:1455.\nIf your browser did \
            not open, navigate to this URL to authenticate:\n\nhttps://auth.openai.com/oauth?a=b\n";
        assert_eq!(
            sign_in_url(codex).as_deref(),
            Some("https://auth.openai.com/oauth?a=b")
        );
    }

    #[test]
    fn finds_a_cli_outside_the_path() {
        let dir = tempfile::tempdir().unwrap();
        let name = "kune-test-cli";
        assert_eq!(find_in(name, vec![dir.path().to_owned()]), None);
        let file = dir.path().join(match cfg!(windows) {
            true => format!("{name}.exe"),
            false => name.to_owned(),
        });
        std::fs::write(&file, "").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let missing = dir.path().join("missing");
        let found = find_in(name, vec![missing, dir.path().to_owned()]).unwrap();
        assert!(found.starts_with(dir.path()), "{found:?}");
    }

    #[test]
    fn reads_versions() {
        assert_eq!(
            parse_version("2.1.347 (Claude Code)").as_deref(),
            Some("2.1.347")
        );
        assert_eq!(parse_version("2.1.347\n").as_deref(), Some("2.1.347"));
        assert_eq!(parse_version("claude v1.0.3").as_deref(), Some("1.0.3"));
        assert_eq!(
            parse_version("codex-cli 0.177.4").as_deref(),
            Some("0.177.4")
        );
        assert_eq!(parse_version("<html>"), None);
    }

    #[test]
    fn keeps_the_last_lines() {
        let text = "\u{1b}[31mone\u{1b}[0m\n\ntwo\nthree\nfour\n  five  \n";
        assert_eq!(last_lines(text), "two three four five");
        assert_eq!(strip_ansi("\u{1b}]0;title\u{7}ok"), "ok");
    }
}
