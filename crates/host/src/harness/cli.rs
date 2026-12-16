use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard},
};

// Without this, a GUI app spawning a console program flashes a window.
#[cfg(windows)]
pub(super) const CREATE_NO_WINDOW: u32 = 0x0800_0000;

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
            found: Arc::new(RwLock::new(find(command, path))),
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
        let found = find(self.command, path.as_deref());
        *write(&self.path) = path;
        *write(&self.found) = found;
        *write(&self.version) = None;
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

fn find(command: &str, path: Option<&Path>) -> Option<PathBuf> {
    which::which(path.unwrap_or(Path::new(command))).ok()
}

fn read<T>(lock: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(|e| e.into_inner())
}

fn write<T>(lock: &RwLock<T>) -> RwLockWriteGuard<'_, T> {
    lock.write().unwrap_or_else(|e| e.into_inner())
}

// Blocking: `<binary> --version`, for a harness's first `info()`.
fn read_version(binary: &Path) -> Option<String> {
    let mut command = std::process::Command::new(binary);
    command
        .arg("--version")
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, CREATE_NO_WINDOW);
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

#[cfg(test)]
mod tests {
    use super::*;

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
