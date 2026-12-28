mod common;

use std::{path::Path, time::Duration};

use common::*;
use host::FakeHarness;
use protocol::{
    ClientMessage, Command, ErrorCode, FileRoot, HostMessage, HostPath, ProjectId, RunConfig, Seq,
    Stream, TerminalData, TerminalId, TerminalSize,
};

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

struct Shell {
    client: Client,
    id: TerminalId,
    output: Vec<u8>,
    seq: Seq,
    folder: Option<HostPath>,
}

impl Shell {
    async fn open(client: Client, root: Option<FileRoot>) -> Self {
        Self::open_in(client, root, None).await
    }

    async fn open_in(mut client: Client, root: Option<FileRoot>, folder: Option<HostPath>) -> Self {
        let id = TerminalId::generate();
        let open = Command::OpenTerminal {
            terminal_id: id,
            root,
            folder,
            size: SIZE,
        };
        client.ok(open.clone()).await.unwrap();
        // A retry finds it there.
        client.ok(open).await.unwrap();
        Self::watch(client, id, None).await
    }

    async fn watch(client: Client, id: TerminalId, since: Option<Seq>) -> Self {
        let stream = Stream::Terminal { terminal_id: id };
        client
            .send(ClientMessage::Subscribe { stream, since })
            .await;
        Self {
            client,
            id,
            output: Vec::new(),
            seq: since.unwrap_or_default(),
            folder: None,
        }
    }

    async fn input(&self, text: &str) {
        let input = ClientMessage::TerminalInput {
            terminal_id: self.id,
            data: TerminalData(text.into()),
        };
        self.client.send(input).await;
    }

    async fn message(&mut self) -> Option<u32> {
        match self.client.next().await {
            HostMessage::TerminalOutput {
                terminal_id,
                seq,
                data,
                replay,
                ..
            } => {
                assert_eq!(terminal_id, self.id);
                // ConPTY starts nothing until it's told where the cursor is.
                if !replay && data.0.windows(4).any(|bytes| bytes == b"\x1b[6n") {
                    self.input("\x1b[1;1R").await;
                }
                self.output.extend(data.0);
                self.seq = seq;
                None
            }
            HostMessage::TerminalFolder { path, .. } => {
                self.folder = Some(path);
                None
            }
            HostMessage::TerminalExited { code, .. } => Some(code.expect("an exit code")),
            other => panic!("expected output, got {other:?}"),
        }
    }

    async fn until(&mut self, text: &str) {
        tokio::time::timeout(Duration::from_secs(60), async {
            while !String::from_utf8_lossy(&self.output).contains(text) {
                assert_eq!(self.message().await, None, "ended without {text:?}");
            }
        })
        .await
        .unwrap_or_else(|_| {
            panic!("no {text:?} in {:?}", String::from_utf8_lossy(&self.output));
        });
    }

    async fn until_in(&mut self, folder: &Path) {
        let wanted = folder.canonicalize().unwrap();
        tokio::time::timeout(Duration::from_secs(60), async {
            loop {
                let now = (self.folder.as_ref()).and_then(|now| now.as_path().canonicalize().ok());
                if now.as_ref() == Some(&wanted) {
                    return;
                }
                assert_eq!(self.message().await, None, "ended before {folder:?}");
            }
        })
        .await
        .unwrap_or_else(|_| panic!("in {:?}, not {folder:?}", self.folder));
    }
}

#[tokio::test]
async fn a_shell_runs_in_the_project_and_survives_a_reconnect() {
    let (_dir, host) = start();
    let mut client = Client::connect(&host).await;
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("marker.txt"), "").unwrap();
    let project = client.create_project(folder.path()).await.unwrap();
    let root = FileRoot {
        project_id: project.id,
        thread_id: None,
    };
    let mut shell = Shell::open(client, Some(root)).await;
    // The sum shows the shell ran it, rather than echoed what was typed.
    shell.input("ls; echo \"sum $(40+2)\"\r").await;
    #[cfg(not(windows))]
    shell.input("echo \"sum $((40+2))\"\r").await;
    shell.until("marker.txt").await;
    shell.until("sum 42").await;

    let Shell {
        client, id, seq, ..
    } = shell;
    drop(client);
    let mut shell = Shell::watch(Client::connect(&host).await, id, Some(seq)).await;
    shell.input("exit 3\r").await;
    let code = loop {
        if let Some(code) = shell.message().await {
            break code;
        }
    };
    assert_eq!(code, 3);
    let output = String::from_utf8_lossy(&shell.output).into_owned();
    assert!(!output.contains("marker.txt"), "sent again: {output:?}");

    let Shell { mut client, .. } = shell;
    client
        .ok(Command::CloseTerminal { terminal_id: id })
        .await
        .unwrap();
    let stream = Stream::Terminal { terminal_id: id };
    let since = None;
    client
        .send(ClientMessage::Subscribe { stream, since })
        .await;
    let gone = HostMessage::TerminalExited {
        terminal_id: id,
        code: None,
    };
    assert_eq!(client.next().await, gone);
    host.shutdown().await;
}

#[tokio::test]
async fn a_new_shell_starts_where_the_last_one_was() {
    let (_dir, host) = start();
    let mut client = Client::connect(&host).await;
    let project = tempfile::tempdir().unwrap();
    let inside = project.path().join("a b ä");
    std::fs::create_dir(&inside).unwrap();
    let root = FileRoot {
        project_id: client.create_project(project.path()).await.unwrap().id,
        thread_id: None,
    };
    let mut shell = Shell::open(client, Some(root)).await;
    shell.until_in(project.path()).await;
    shell.input("cd 'a b ä'\r").await;
    shell.until_in(&inside).await;

    let folder = shell.folder.clone();
    let mut again = Shell::open_in(Client::connect(&host).await, Some(root), folder).await;
    again.until_in(&inside).await;

    let gone = HostPath::from(&*project.path().join("gone"));
    let mut fallback = Shell::open_in(Client::connect(&host).await, Some(root), Some(gone)).await;
    fallback.until_in(project.path()).await;
    host.shutdown().await;
}

// The usual one, PowerShell, is in the test above.
#[cfg(windows)]
#[tokio::test]
async fn other_shells_tell_their_folder_too() {
    let git_bash = Path::new(r"C:\Program Files\Git\bin\bash.exe");
    let shells = [
        (Path::new(r"C:\Windows\System32\cmd.exe"), "cd \"a b\"\r"),
        (git_bash, "cd 'a b'\r"),
    ];
    for (path, input) in shells {
        if !path.exists() {
            continue;
        }
        let (_dir, host) =
            start_with(|config| config.shell(Some(host::Shell::Program(path.to_owned()))));
        let mut client = Client::connect(&host).await;
        let project = tempfile::tempdir().unwrap();
        let inside = project.path().join("a b");
        std::fs::create_dir(&inside).unwrap();
        let root = FileRoot {
            project_id: client.create_project(project.path()).await.unwrap().id,
            thread_id: None,
        };
        let mut shell = Shell::open(client, Some(root)).await;
        shell.until_in(project.path()).await;
        shell.input(input).await;
        shell.until_in(&inside).await;
        host.shutdown().await;
    }
}

// On Windows a folder can't be deleted while a program runs in it.
#[tokio::test]
async fn a_shell_doesnt_keep_a_worktree_from_being_removed() {
    let (_dir, host) = start_with(|config| config.harness(FakeHarness::new()));
    let mut client = Client::connect(&host).await;
    let repo = tempfile::tempdir().unwrap();
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["commit", "-q", "--allow-empty", "-m", "one"],
    ] {
        let status = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .current_dir(repo.path())
            .status()
            .unwrap();
        assert!(status.success());
    }
    let project = client.create_project(repo.path()).await.unwrap();
    let create = Command::CreateThread {
        project_id: project.id,
        harness: FakeHarness::id(),
        title: None,
        worktree: true,
        config: RunConfig::default(),
        thread_id: None,
        worktree_options: None,
    };
    let thread = client.thread_request(create).await.unwrap();
    let folder = thread.worktree.unwrap().path;
    let root = FileRoot {
        project_id: project.id,
        thread_id: Some(thread.id),
    };

    let mut shell = Shell::open(Client::connect(&host).await, Some(root)).await;
    shell.input("echo \"sum $(40+2)\"\r").await;
    #[cfg(not(windows))]
    shell.input("echo \"sum $((40+2))\"\r").await;
    shell.until("sum 42").await;
    assert!(folder.as_path().exists());

    let archive = Command::ArchiveThread {
        thread_id: thread.id,
        archived: true,
        remove_worktree: true,
    };
    client.thread_request(archive).await.unwrap();
    assert!(!folder.as_path().exists());
    while shell.message().await.is_none() {}
    host.shutdown().await;
}

#[tokio::test]
async fn closing_ends_the_shell_and_unknown_folders_are_refused() {
    let (_dir, host) = start();
    let mut client = Client::connect(&host).await;
    let refused = client
        .ok(Command::OpenTerminal {
            terminal_id: TerminalId::generate(),
            root: Some(FileRoot {
                project_id: ProjectId::generate(),
                thread_id: None,
            }),
            folder: None,
            size: SIZE,
        })
        .await
        .unwrap_err();
    assert_eq!(refused.code, ErrorCode::NotFound);

    let mut shell = Shell::open(client, None).await;
    let close = Command::CloseTerminal {
        terminal_id: shell.id,
    };
    shell
        .client
        .send(ClientMessage::Request {
            id: protocol::RequestId::generate(),
            command: close,
        })
        .await;
    loop {
        match shell.client.next().await {
            HostMessage::TerminalExited { .. } => break,
            HostMessage::Response { .. }
            | HostMessage::TerminalOutput { .. }
            | HostMessage::TerminalFolder { .. } => {}
            other => panic!("unexpected {other:?}"),
        }
    }
    host.shutdown().await;
}
