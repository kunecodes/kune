#[cfg(unix)]
pub(crate) use unix::ShellFolder;
#[cfg(windows)]
pub(crate) use windows::{ShellFolder, report};

#[cfg(unix)]
mod unix {
    use std::path::PathBuf;

    pub(crate) struct ShellFolder(Option<u32>);

    impl ShellFolder {
        pub fn new(shell: Option<u32>) -> Self {
            Self(shell)
        }

        pub fn read(&self, _: &[u8]) {}

        pub fn get(&self) -> Option<PathBuf> {
            of_process(self.0?)
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn of_process(pid: u32) -> Option<PathBuf> {
        std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
    }

    #[cfg(target_os = "macos")]
    fn of_process(pid: u32) -> Option<PathBuf> {
        use std::{ffi::CStr, mem, os::unix::ffi::OsStrExt};

        let size = mem::size_of::<libc::proc_vnodepathinfo>() as libc::c_int;
        // SAFETY: all zeros is a valid value, and the call writes no more than `size` into it.
        let info = unsafe {
            let mut info: libc::proc_vnodepathinfo = mem::zeroed();
            let written = libc::proc_pidinfo(
                pid as libc::c_int,
                libc::PROC_PIDVNODEPATHINFO,
                0,
                (&raw mut info).cast(),
                size,
            );
            (written == size).then_some(info)?
        };
        let path = info.pvi_cdir.vip_path.as_flattened();
        let path: Vec<u8> = path.iter().map(|byte| *byte as u8).collect();
        let path = CStr::from_bytes_until_nul(&path).ok()?;
        (!path.is_empty()).then(|| std::ffi::OsStr::from_bytes(path.to_bytes()).into())
    }
}

// PowerShell and Git Bash keep their folder to themselves, so shells are made to print it with
// their prompt, the way Windows Terminal has them do it: `ESC ] 9 ; 9 ; <folder> BEL`.
#[cfg(windows)]
mod windows {
    use std::{
        mem,
        path::PathBuf,
        sync::{Mutex, PoisonError},
    };

    use portable_pty::CommandBuilder;

    const START: &[u8] = b"\x1b]9;9;";
    const MAX_PATH: usize = 32 * 1024;

    // Runs after the user's profile, and leaves `$?` as it was for their prompt.
    const POWERSHELL: &str = "$global:__kunePrompt = $function:prompt; \
        function global:prompt { \
            & $global:__kunePrompt; \
            $Host.UI.Write([char]27 + ']9;9;' + \
                $ExecutionContext.SessionState.Path.CurrentFileSystemLocation.ProviderPath + \
                [char]7) \
        }";

    // Only `pwd -W` knows where `/tmp` and the like are, but it takes a process.
    const BASH: &str = r#"case $PWD in
        /[a-zA-Z]|/[a-zA-Z]/*) printf '\033]9;9;%s\007' "$PWD";;
        *) printf '\033]9;9;%s\007' "$(pwd -W 2>/dev/null)";;
    esac"#;

    pub(crate) fn report(shell: &str, command: &mut CommandBuilder) {
        match shell {
            "pwsh" | "powershell" => command.args(["-NoExit", "-Command", POWERSHELL]),
            "bash" if command.get_env("PROMPT_COMMAND").is_none() => {
                command.env("PROMPT_COMMAND", BASH);
            }
            "cmd" => {
                let prompt = command.get_env("PROMPT").and_then(|prompt| prompt.to_str());
                let prompt = format!("$e]9;9;$P$e\\{}", prompt.unwrap_or("$P$G"));
                command.env("PROMPT", prompt);
            }
            _ => {}
        }
    }

    pub(crate) struct ShellFolder(Mutex<Scan>);

    #[derive(Default)]
    struct Scan {
        // How much of `START` was just read.
        matched: usize,
        path: Option<Vec<u8>>,
        folder: Option<PathBuf>,
    }

    impl ShellFolder {
        pub fn new(_: Option<u32>) -> Self {
            Self(Mutex::default())
        }

        pub fn read(&self, output: &[u8]) {
            let mut scan = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            for byte in output {
                scan.next(*byte);
            }
        }

        pub fn get(&self) -> Option<PathBuf> {
            let scan = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            scan.folder.clone()
        }
    }

    impl Scan {
        fn next(&mut self, byte: u8) {
            if let Some(path) = &mut self.path {
                match byte {
                    0x07 | 0x1b => {
                        if let Some(folder) = parse(&mem::take(path)) {
                            self.folder = Some(folder);
                        }
                        self.path = None;
                    }
                    0x20.. if path.len() < MAX_PATH => {
                        path.push(byte);
                        return;
                    }
                    _ => self.path = None,
                }
            }
            if START[self.matched] != byte {
                self.matched = 0;
            }
            if START[self.matched] == byte {
                self.matched += 1;
            }
            if self.matched == START.len() {
                self.matched = 0;
                self.path = Some(Vec::new());
            }
        }
    }

    fn parse(path: &[u8]) -> Option<PathBuf> {
        let path = std::str::from_utf8(path).ok()?.trim_matches('"');
        // Git Bash's `/c/code`.
        let path = match path.as_bytes() {
            [b'/', drive, rest @ ..]
                if drive.is_ascii_alphabetic() && matches!(rest, [] | [b'/', ..]) =>
            {
                let drive = drive.to_ascii_uppercase() as char;
                format!("{drive}:/{}", path[2..].trim_start_matches('/'))
            }
            _ => path.to_owned(),
        };
        let path = PathBuf::from(path.replace('/', "\\"));
        path.is_absolute().then_some(path)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn finds_the_folder_in_the_output() {
            let folder = ShellFolder::new(None);
            let expect = |output: &str, expected: &str| {
                // In pieces, as the output can be cut anywhere.
                for byte in output.as_bytes() {
                    folder.read(&[*byte]);
                }
                assert_eq!(folder.get(), Some(expected.into()), "{output:?}");
            };
            expect("PS> \x1b]9;9;C:\\code\x07", r"C:\code");
            expect("\x1b\x1b]9;9;\"C:\\a b;ä\"\x1b\\$ ", r"C:\a b;ä");
            expect("\x1b]9;9;/d/code/kune\x07", r"D:\code\kune");
            expect(
                "\x1b]9;9;/usr/bin\x07\x1b]9;9;\x07\x1b]9;4;1\x07",
                r"D:\code\kune",
            );
            expect("\x1b]9;9;E:\\cut\n\x1b]0;title\x07", r"D:\code\kune");
            expect("\x1b]9;9;C:\\\x1b]9;9;/c\x07", r"C:\");
        }
    }
}
