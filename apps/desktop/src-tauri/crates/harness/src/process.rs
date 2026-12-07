use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use tokio::process::Command;

pub fn find_on_path(name: &str) -> Option<PathBuf> {
    let extensions: &[&str] = if cfg!(windows) {
        &["exe", "cmd"]
    } else {
        &[""]
    };
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).find_map(|dir| {
        extensions
            .iter()
            .map(|ext| dir.join(name).with_extension(ext))
            .find(|candidate| candidate.is_file())
    })
}

// npm installs a `.cmd` shim, which only runs through `cmd /C`.
pub fn command(exe: &Path) -> Command {
    let batch = exe
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd"));
    let mut cmd = if batch {
        let mut cmd = Command::new("cmd");
        cmd.arg("/C").arg(exe);
        cmd
    } else {
        Command::new(exe)
    };
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

// Runs a one-shot command and returns its trimmed output, stdout then stderr.
pub async fn output(exe: &Path, args: &[&str], timeout: Duration) -> Result<String, String> {
    let child = command(exe)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| e.to_string())?;
    let out = tokio::time::timeout(timeout, child.wait_with_output())
        .await
        .map_err(|_| "it didn't finish in time".to_owned())?
        .map_err(|e| e.to_string())?;
    let text = [&out.stdout, &out.stderr]
        .iter()
        .map(|bytes| String::from_utf8_lossy(bytes).trim().to_owned())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    if out.status.success() {
        Ok(text)
    } else if text.is_empty() {
        Err(format!("it exited with {}", out.status))
    } else {
        Err(text)
    }
}

// The first word that starts with a digit, e.g. `2.1.3` from `2.1.3 (Claude Code)`.
pub fn version(text: &str) -> Option<String> {
    text.split_whitespace()
        .find(|word| word.starts_with(|c: char| c.is_ascii_digit()))
        .map(str::to_owned)
}

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[cfg(test)]
mod tests {
    use super::version;

    #[test]
    fn version_is_the_first_numeric_word() {
        assert_eq!(version("2.1.3 (Claude Code)").as_deref(), Some("2.1.3"));
        assert_eq!(version("codex-cli 0.40.0").as_deref(), Some("0.40.0"));
        assert_eq!(version("no version here"), None);
    }
}
