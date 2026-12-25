// The `PATH` of the user's login shell. An app opened from the Finder or the Dock has only the
// system's folders, so it can't see a CLI that npm, Bun or a Node version manager installed, and
// one that's a script can't find its `node`.

use std::{
    ffi::OsString,
    sync::{Mutex, MutexGuard},
};

// Outer `None`: not read yet. Inner: the shell couldn't say.
static READ: Mutex<Option<Option<OsString>>> = Mutex::new(None);

// Blocking the first time, while the shell starts.
pub(super) fn get() -> Option<OsString> {
    let mut read = lock();
    read.get_or_insert_with(ask).clone()
}

// Blocking: asks the shell again, as an installer may have changed its profile since.
pub(super) fn refresh() -> Option<OsString> {
    let mut read = lock();
    if let Some(path) = ask() {
        *read = Some(Some(path));
    }
    read.get_or_insert(None).clone()
}

fn lock() -> MutexGuard<'static, Option<Option<OsString>>> {
    READ.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(windows)]
fn ask() -> Option<OsString> {
    None
}

#[cfg(unix)]
fn ask() -> Option<OsString> {
    let shell = portable_pty::CommandBuilder::new_default_prog().get_shell();
    match unix::ask(std::path::Path::new(&shell), unix::TIMEOUT) {
        Ok(path) => Some(unix::merge(
            &path,
            &std::env::var_os("PATH").unwrap_or_default(),
        )),
        Err(error) => {
            tracing::warn!(%error, shell, "couldn't read the login shell's PATH");
            None
        }
    }
}

#[cfg(unix)]
mod unix {
    use std::{
        ffi::{OsStr, OsString},
        io::{self, Read, Seek},
        os::unix::{ffi::OsStrExt, process::CommandExt},
        path::{Path, PathBuf},
        process::{Command, Stdio},
        thread,
        time::{Duration, Instant},
    };

    pub(super) const TIMEOUT: Duration = Duration::from_secs(10);
    const POLL: Duration = Duration::from_millis(10);
    // Profiles print things too.
    const MARK: &str = "kune-shell-path:";

    pub(super) fn ask(shell: &Path, timeout: Duration) -> io::Result<OsString> {
        // A file, since what a profile leaves running would keep a pipe open.
        let mut printed = tempfile::tempfile()?;
        let mut command = Command::new(shell);
        // Interactive, as many put their `PATH` in `.zshrc` or `.bashrc`. `printenv` because fish
        // and nu keep a list in the variable.
        command
            .args(["-l", "-i", "-c"])
            .arg(format!("echo {MARK}; /usr/bin/printenv PATH"))
            .stdin(Stdio::null())
            .stdout(printed.try_clone()?)
            .stderr(Stdio::null());
        // In a session of its own: an interactive shell would take over the terminal Kune was
        // started from.
        unsafe {
            command.pre_exec(|| match libc::setsid() {
                -1 => Err(io::Error::last_os_error()),
                _ => Ok(()),
            });
        }
        let mut child = command.spawn()?;
        let started = Instant::now();
        while child.try_wait()?.is_none() {
            if started.elapsed() > timeout {
                unsafe { libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL) };
                let _ = child.wait();
                return Err(io::ErrorKind::TimedOut.into());
            }
            thread::sleep(POLL);
        }
        let mut output = Vec::new();
        printed.rewind()?;
        printed.read_to_end(&mut output)?;
        parse(&output).ok_or_else(|| io::Error::other("it didn't print one"))
    }

    pub(super) fn parse(output: &[u8]) -> Option<OsString> {
        let mut lines = output.split(|byte| *byte == b'\n');
        lines.find(|line| line.ends_with(MARK.as_bytes()))?;
        let path = lines.next().filter(|line| !line.is_empty())?;
        Some(OsStr::from_bytes(path).to_owned())
    }

    // The shell's order, then what only Kune has. Kune's own if that has it all: it was started
    // from a shell, perhaps one set up for a project.
    pub(super) fn merge(shell: &OsStr, own: &OsStr) -> OsString {
        let mut dirs: Vec<PathBuf> = std::env::split_paths(shell).collect();
        let own_dirs: Vec<PathBuf> = std::env::split_paths(own).collect();
        if dirs.iter().all(|dir| own_dirs.contains(dir)) {
            return own.to_owned();
        }
        for dir in own_dirs {
            if !dir.as_os_str().is_empty() && !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
        std::env::join_paths(dirs).unwrap_or_else(|_| shell.to_owned())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::{
        ffi::OsStr,
        os::unix::fs::PermissionsExt,
        path::PathBuf,
        time::{Duration, Instant},
    };

    use super::unix::*;

    fn shell(dir: &tempfile::TempDir, profile: &str) -> PathBuf {
        let file = dir.path().join("shell");
        // Run with `-l -i -c <command>`.
        let script = format!("#!/bin/sh\n{profile}\neval \"$4\"\n");
        std::fs::write(&file, script).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        file
    }

    #[test]
    fn reads_the_path_a_profile_sets() {
        let dir = tempfile::tempdir().unwrap();
        // What it leaves running mustn't be waited for.
        let shell = shell(
            &dir,
            "echo Welcome; sleep 30 & export PATH='/a b/bin:/usr/bin'",
        );
        let started = Instant::now();
        assert_eq!(ask(&shell, TIMEOUT).unwrap(), "/a b/bin:/usr/bin");
        assert!(started.elapsed() < Duration::from_secs(20));
    }

    #[test]
    fn gives_up_on_a_shell_that_hangs() {
        let dir = tempfile::tempdir().unwrap();
        let shell = shell(&dir, "sleep 30");
        let error = ask(&shell, Duration::from_millis(200)).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
    }

    #[test]
    fn parses_only_what_follows_the_mark() {
        let parsed = parse(b"/not/this\n\x1b]0;title\x07kune-shell-path:\n/a:/b\nbye\n");
        assert_eq!(parsed.as_deref(), Some(OsStr::new("/a:/b")));
        assert_eq!(parse(b"/a:/b\n"), None);
        assert_eq!(parse(b"kune-shell-path:\n\n"), None);
    }

    #[test]
    fn puts_the_shells_folders_first() {
        let merged = |shell: &str, own: &str| merge(shell.as_ref(), own.as_ref());
        assert_eq!(
            merged("/brew:/usr/bin", "/usr/bin:/own"),
            "/brew:/usr/bin:/own"
        );
        assert_eq!(
            merged("/brew:/usr/bin", "/nix:/usr/bin:/brew"),
            "/nix:/usr/bin:/brew"
        );
        assert_eq!(merged("/brew", ""), "/brew");
    }
}
