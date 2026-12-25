//! A failing golden test means the wire format changed: bump `ProtocolVersion` (major if
//! old peers can't read it) or undo the change.

mod common;

use common::*;
use protocol::{
    LineRange,
    relay::{
        ChannelId, DenyReason, DirectoryDevice, GateReply, GateRequest, RelayControl, RevokedKey,
        UndeliverableReason,
    },
    *,
};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

const ID_1: &str = "00000000-0000-0000-0000-000000000001";
const ID_2: &str = "00000000-0000-0000-0000-000000000002";
const ID_3: &str = "00000000-0000-0000-0000-000000000003";
const ID_4: &str = "00000000-0000-0000-0000-000000000004";

fn golden<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(value: T, json: Value) {
    assert_eq!(serde_json::to_value(&value).unwrap(), json);
    assert_eq!(serde_json::from_value::<T>(json).unwrap(), value);
}

fn round_trip<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(value: &T) {
    let decoded: T = decode(&encode(value).unwrap()).unwrap();
    assert_eq!(&decoded, value);
}

fn thread() -> Thread {
    Thread {
        id: THREAD,
        project_id: PROJECT,
        title: "Fix tests".into(),
        harness: HarnessId::CLAUDE_CODE,
        worktree: Some(Worktree {
            path: "/Users/me/.kune/worktrees/fix-tests".into(),
            branch: "kune/fix-tests".into(),
        }),
        status: ThreadStatus::AwaitingApproval,
        archived: false,
        pinned_at: None,
        parent: None,
        forked_from: None,
        unread: false,
        muted: false,
        hidden: None,
        config: RunConfig {
            model: Some("claude-opus-5-5".into()),
            effort: Some(Effort::XHigh),
            fast_mode: true,
            access: Some(Access::AcceptEdits),
        },
        created_at: Timestamp(1),
        updated_at: Timestamp(2),
    }
}

fn project() -> Project {
    Project {
        id: PROJECT,
        name: "kune".into(),
        root: "C:\\code\\kune".into(),
        created_at: Timestamp(1),
        custom_icon: false,
        secrets: Vec::new(),
    }
}

#[test]
fn golden_thread_marks() {
    let plain = serde_json::to_value(thread()).unwrap();
    for field in ["unread", "muted", "hidden"] {
        assert!(plain.get(field).is_none(), "{field} is left out");
    }
    let marked = Thread {
        unread: true,
        muted: true,
        hidden: Some(Hidden::Until { at: Timestamp(3) }),
        ..thread()
    };
    round_trip(&marked);
    let json = serde_json::to_value(&marked).unwrap();
    assert_eq!(json["unread"], true);
    assert_eq!(json["muted"], true);
    assert_eq!(json["hidden"], json!({ "type": "until", "at": 3 }));
    assert_eq!(
        serde_json::to_value(Hidden::UntilReply).unwrap(),
        json!({ "type": "until_reply" })
    );
    let newer: Hidden = serde_json::from_value(json!({ "type": "until_friday" })).unwrap();
    assert_eq!(newer, Hidden::Unknown);
}

fn git_commit() -> GitCommit {
    GitCommit {
        id: "1be0242246d71b5ecc98126d9b881b39436080c4".into(),
        parents: vec!["a59e4d2".into()],
        author: "Ada".into(),
        authored_at: Timestamp(1_700_000_000_000),
        refs: vec![GitRef {
            name: "origin/main".into(),
            kind: GitRefKind::Remote,
        }],
        subject: "Fix it".into(),
        unpushed: true,
    }
}

fn git_commit_json() -> serde_json::Value {
    json!({
        "id": "1be0242246d71b5ecc98126d9b881b39436080c4",
        "parents": ["a59e4d2"],
        "author": "Ada",
        "authored_at": 1_700_000_000_000i64,
        "refs": [{ "name": "origin/main", "kind": "remote" }],
        "subject": "Fix it",
        "unpushed": true,
    })
}

#[test]
fn golden_client_messages() {
    golden(
        Command::BrowseFolders {
            path: Some("/home/me".into()),
        },
        json!({ "type": "browse_folders", "path": "/home/me" }),
    );
    golden(
        Command::BrowseFolders { path: None },
        json!({ "type": "browse_folders" }),
    );
    golden(
        Command::RenameProject {
            project_id: PROJECT,
            name: "Kune".into(),
        },
        json!({ "type": "rename_project", "project_id": ID_2, "name": "Kune" }),
    );
    golden(
        Command::SetProjectIcon {
            project_id: PROJECT,
            icon: Some(ProjectIcon {
                media_type: "image/png".into(),
                data: "AA==".into(),
            }),
        },
        json!({
            "type": "set_project_icon",
            "project_id": ID_2,
            "icon": { "media_type": "image/png", "data": "AA==" },
        }),
    );
    golden(
        Project {
            custom_icon: true,
            ..project()
        },
        json!({
            "id": ID_2,
            "name": "kune",
            "root": "C:\\code\\kune",
            "created_at": 1,
            "custom_icon": true,
        }),
    );
    golden(
        Project {
            secrets: vec!["STRIPE_API_KEY".into()],
            ..project()
        },
        json!({
            "id": ID_2,
            "name": "kune",
            "root": "C:\\code\\kune",
            "created_at": 1,
            "secrets": ["STRIPE_API_KEY"],
        }),
    );
    golden(
        Command::SaveSecret {
            project_id: PROJECT,
            name: "STRIPE_API_KEY".into(),
            secret: Secret("sk_test_1".into()),
            replace: false,
        },
        json!({
            "type": "save_secret",
            "project_id": ID_2,
            "name": "STRIPE_API_KEY",
            "secret": "sk_test_1",
        }),
    );
    golden(
        Command::RemoveSecret {
            project_id: PROJECT,
            name: "STRIPE_API_KEY".into(),
        },
        json!({ "type": "remove_secret", "project_id": ID_2, "name": "STRIPE_API_KEY" }),
    );
    golden(
        Command::ProvideSavedSecret {
            thread_id: THREAD,
            approval_id: ApprovalId::from_uuid(uuid(2)),
            name: "STRIPE_API_KEY".into(),
        },
        json!({
            "type": "provide_saved_secret",
            "thread_id": ID_1,
            "approval_id": ID_2,
            "name": "STRIPE_API_KEY",
        }),
    );
    golden(
        ContentBlock::Secret {
            name: "STRIPE_API_KEY".into(),
            path: None,
        },
        json!({ "type": "secret", "name": "STRIPE_API_KEY" }),
    );
    golden(
        ContentBlock::Secret {
            name: "STRIPE_API_KEY".into(),
            path: Some("/data/secret".into()),
        },
        json!({ "type": "secret", "name": "STRIPE_API_KEY", "path": "/data/secret" }),
    );
    golden(
        Command::ListRecentFolders,
        json!({ "type": "list_recent_folders" }),
    );
    golden(
        ClientMessage::Hello {
            version: ProtocolVersion::CURRENT,
            device_id: DeviceId::from_uuid(uuid(1)),
            client_name: "MacBook".into(),
            client_version: "0.1.0".into(),
        },
        json!({
            "type": "hello",
            "version": { "major": 0, "minor": 54 },
            "device_id": ID_1,
            "client_name": "MacBook",
            "client_version": "0.1.0",
        }),
    );
    golden(
        ClientMessage::Request {
            id: RequestId::from_uuid(uuid(4)),
            command: Command::SendMessage {
                thread_id: THREAD,
                content: vec![
                    ContentBlock::Text {
                        text: "Look".into(),
                    },
                    ContentBlock::Image {
                        media_type: "image/png".into(),
                        data: "iVBORw0K".into(),
                    },
                    ContentBlock::FileRef {
                        path: "src/main.rs".into(),
                        lines: None,
                    },
                    ContentBlock::FileRef {
                        path: "a.rs".into(),
                        lines: Some(LineRange { start: 40, end: 52 }),
                    },
                    ContentBlock::Attachment(Attachment {
                        kind: AttachmentKind::Image,
                        name: "shot.png".into(),
                        path: "/a/1/shot.png".into(),
                        media_type: "image/png".into(),
                        size: 42,
                    }),
                ],
                message_id: Some(item_id(1)),
                steer: true,
                suggest: true,
            },
        },
        json!({
            "type": "request",
            "id": ID_4,
            "command": {
                "type": "send_message",
                "thread_id": ID_1,
                "content": [
                    { "type": "text", "text": "Look" },
                    { "type": "image", "media_type": "image/png", "data": "iVBORw0K" },
                    { "type": "file_ref", "path": "src/main.rs" },
                    {
                        "type": "file_ref",
                        "path": "a.rs",
                        "lines": { "start": 40, "end": 52 },
                    },
                    {
                        "type": "attachment",
                        "kind": "image",
                        "name": "shot.png",
                        "path": "/a/1/shot.png",
                        "media_type": "image/png",
                        "size": 42,
                    },
                ],
                "message_id": "00000000-0000-0000-0000-000000000065",
                "steer": true,
                "suggest": true,
            },
        }),
    );
    golden(
        ClientMessage::Request {
            id: RequestId::from_uuid(uuid(4)),
            command: Command::UploadAttachment {
                name: "notes.md".into(),
                data: "IyBoaQ==".into(),
            },
        },
        json!({
            "type": "request",
            "id": ID_4,
            "command": { "type": "upload_attachment", "name": "notes.md", "data": "IyBoaQ==" },
        }),
    );
    golden(
        ClientMessage::Request {
            id: RequestId::from_uuid(uuid(4)),
            command: Command::GetAttachment {
                path: "/a/1/shot.png".into(),
            },
        },
        json!({
            "type": "request",
            "id": ID_4,
            "command": { "type": "get_attachment", "path": "/a/1/shot.png" },
        }),
    );
    golden(
        ClientMessage::Request {
            id: RequestId::from_uuid(uuid(4)),
            command: Command::ResolveApproval {
                thread_id: THREAD,
                approval_id: ApprovalId::from_uuid(uuid(2)),
                decision: ApprovalDecision::AllowForSession,
                answers: Vec::new(),
            },
        },
        json!({
            "type": "request",
            "id": ID_4,
            "command": {
                "type": "resolve_approval",
                "thread_id": ID_1,
                "approval_id": ID_2,
                "decision": "allow_for_session",
            },
        }),
    );
    golden(
        Command::ProvideSecret {
            thread_id: THREAD,
            approval_id: ApprovalId::from_uuid(uuid(2)),
            secret: Secret("sk_test_1".into()),
        },
        json!({
            "type": "provide_secret",
            "thread_id": ID_1,
            "approval_id": ID_2,
            "secret": "sk_test_1",
        }),
    );
    golden(
        ClientMessage::Subscribe {
            stream: Stream::Thread { thread_id: THREAD },
            since: Some(Seq(41)),
        },
        json!({
            "type": "subscribe",
            "stream": { "type": "thread", "thread_id": ID_1 },
            "since": 41,
        }),
    );
    golden(
        ClientMessage::Subscribe {
            stream: Stream::Host,
            since: None,
        },
        json!({ "type": "subscribe", "stream": { "type": "host" }, "since": null }),
    );
    golden(
        Command::ListDirectory {
            root: FileRoot {
                project_id: PROJECT,
                thread_id: None,
            },
            path: "src".into(),
        },
        json!({
            "type": "list_directory",
            "root": { "project_id": ID_2 },
            "path": "src",
        }),
    );
    golden(
        Command::ReadFile {
            root: FileRoot {
                project_id: PROJECT,
                thread_id: None,
            },
            path: "src/lib.rs".into(),
        },
        json!({
            "type": "read_file",
            "root": { "project_id": ID_2 },
            "path": "src/lib.rs",
        }),
    );
    golden(
        Command::ReadCommitted {
            root: FileRoot {
                project_id: PROJECT,
                thread_id: None,
            },
            path: "src/lib.rs".into(),
        },
        json!({
            "type": "read_committed",
            "root": { "project_id": ID_2 },
            "path": "src/lib.rs",
        }),
    );
    golden(
        Reply::Committed {
            text: Some("fn a() {}\n".into()),
        },
        json!({ "type": "committed", "text": "fn a() {}\n" }),
    );
    golden(
        Reply::Committed { text: None },
        json!({ "type": "committed" }),
    );
    golden(
        Command::ListChanges {
            root: FileRoot {
                project_id: PROJECT,
                thread_id: None,
            },
        },
        json!({ "type": "list_changes", "root": { "project_id": ID_2 } }),
    );
    golden(
        Reply::Changes {
            changes: vec![
                GitChange {
                    path: "src/lib.rs".into(),
                    status: GitStatus::Modified,
                },
                GitChange {
                    path: "new.rs".into(),
                    status: GitStatus::New,
                },
                GitChange {
                    path: "old.rs".into(),
                    status: GitStatus::Deleted,
                },
            ],
        },
        json!({
            "type": "changes",
            "changes": [
                { "path": "src/lib.rs", "status": "modified" },
                { "path": "new.rs", "status": "new" },
                { "path": "old.rs", "status": "deleted" },
            ],
        }),
    );
    golden(
        Command::GetRepository {
            root: FileRoot {
                project_id: PROJECT,
                thread_id: None,
            },
        },
        json!({ "type": "get_repository", "root": { "project_id": ID_2 } }),
    );
    golden(
        Command::ListCommits {
            root: FileRoot {
                project_id: PROJECT,
                thread_id: None,
            },
            tips: GitTips::Branch {
                name: "origin/main".into(),
            },
            query: Some("fix".into()),
            skip: 100,
            limit: 50,
        },
        json!({
            "type": "list_commits",
            "root": { "project_id": ID_2 },
            "tips": { "type": "branch", "name": "origin/main" },
            "query": "fix",
            "skip": 100,
            "limit": 50,
        }),
    );
    golden(
        Command::GetCommit {
            root: FileRoot {
                project_id: PROJECT,
                thread_id: None,
            },
            id: "1be0242".into(),
        },
        json!({ "type": "get_commit", "root": { "project_id": ID_2 }, "id": "1be0242" }),
    );
    golden(
        Command::ReadCommitFile {
            root: FileRoot {
                project_id: PROJECT,
                thread_id: None,
            },
            id: "1be0242".into(),
            path: "new.rs".into(),
            from: Some("old.rs".into()),
        },
        json!({
            "type": "read_commit_file",
            "root": { "project_id": ID_2 },
            "id": "1be0242",
            "path": "new.rs",
            "from": "old.rs",
        }),
    );
    golden(
        Reply::Repository { repository: None },
        json!({ "type": "repository" }),
    );
    golden(
        Reply::Repository {
            repository: Some(Box::new(GitRepository {
                head: GitHead {
                    branch: Some("main".into()),
                    commit: Some("1be0242".into()),
                },
                prefix: "app/".into(),
                url: Some("https://github.com/a/b".into()),
                upstream: Some(GitUpstream {
                    ahead: 2,
                    behind: 1,
                }),
                last_commit: Some(git_commit()),
                weeks: vec![0, 3],
            })),
        },
        json!({
            "type": "repository",
            "repository": {
                "head": { "branch": "main", "commit": "1be0242" },
                "prefix": "app/",
                "url": "https://github.com/a/b",
                "upstream": { "ahead": 2, "behind": 1 },
                "last_commit": git_commit_json(),
                "weeks": [0, 3],
            },
        }),
    );
    golden(
        Reply::Commits {
            commits: vec![git_commit()],
            more: true,
        },
        json!({ "type": "commits", "commits": [git_commit_json()], "more": true }),
    );
    golden(
        Reply::Commit {
            message: "Fix it\n\nFor good".into(),
            files: vec![
                GitCommitFile {
                    path: "new.rs".into(),
                    from: Some("old.rs".into()),
                    status: GitStatus::Modified,
                    lines: Some(GitLines {
                        added: 3,
                        removed: 1,
                    }),
                },
                GitCommitFile {
                    path: "a.png".into(),
                    from: None,
                    status: GitStatus::New,
                    lines: None,
                },
            ],
            more: false,
        },
        json!({
            "type": "commit",
            "message": "Fix it\n\nFor good",
            "files": [
                {
                    "path": "new.rs",
                    "from": "old.rs",
                    "status": "modified",
                    "lines": { "added": 3, "removed": 1 },
                },
                { "path": "a.png", "status": "new" },
            ],
            "more": false,
        }),
    );
    golden(
        Reply::CommitFile {
            old: None,
            new: Some("text".into()),
        },
        json!({ "type": "commit_file", "new": "text" }),
    );
    golden(
        Command::GetTurnChanges {
            thread_id: THREAD,
            turn_id: TurnId::from_uuid(uuid(2)),
        },
        json!({ "type": "get_turn_changes", "thread_id": ID_1, "turn_id": ID_2 }),
    );
    golden(
        Command::ReadTurnFile {
            thread_id: THREAD,
            turn_id: TurnId::from_uuid(uuid(2)),
            path: "new.rs".into(),
            from: Some("old.rs".into()),
        },
        json!({
            "type": "read_turn_file",
            "thread_id": ID_1,
            "turn_id": ID_2,
            "path": "new.rs",
            "from": "old.rs",
        }),
    );
    golden(
        Reply::TurnChanges {
            prefix: "app/".into(),
            files: vec![GitCommitFile {
                path: "app/a.png".into(),
                from: None,
                status: GitStatus::New,
                lines: None,
            }],
            more: false,
        },
        json!({
            "type": "turn_changes",
            "prefix": "app/",
            "files": [{ "path": "app/a.png", "status": "new" }],
            "more": false,
        }),
    );
    let root = FileRoot {
        project_id: PROJECT,
        thread_id: None,
    };
    golden(
        Command::GetChangedFiles {
            root,
            scope: ChangesScope::Turns {
                thread_id: THREAD,
                first: TurnId::from_uuid(uuid(2)),
                last: TurnId::from_uuid(uuid(3)),
            },
        },
        json!({
            "type": "get_changed_files",
            "root": { "project_id": ID_2 },
            "scope": { "type": "turns", "thread_id": ID_1, "first": ID_2, "last": ID_3 },
        }),
    );
    golden(
        Command::ReadChangedFile {
            root,
            scope: ChangesScope::Uncommitted,
            path: "new.rs".into(),
            from: Some("old.rs".into()),
        },
        json!({
            "type": "read_changed_file",
            "root": { "project_id": ID_2 },
            "scope": { "type": "uncommitted" },
            "path": "new.rs",
            "from": "old.rs",
        }),
    );
    golden(
        Reply::ChangedFiles {
            prefix: "app/".into(),
            files: Vec::new(),
            more: false,
            base: Some("origin/main".into()),
        },
        json!({
            "type": "changed_files",
            "prefix": "app/",
            "files": [],
            "more": false,
            "base": "origin/main",
        }),
    );
    golden(
        Command::FindFiles {
            root: FileRoot {
                project_id: PROJECT,
                thread_id: None,
            },
            paths: vec!["lib.rs".into()],
        },
        json!({
            "type": "find_files",
            "root": { "project_id": ID_2 },
            "paths": ["lib.rs"],
        }),
    );
    golden(
        Reply::FilesFound {
            paths: vec![Some("src/lib.rs".into()), None],
        },
        json!({ "type": "files_found", "paths": ["src/lib.rs", null] }),
    );
    golden(
        Reply::File {
            size: 3,
            text: Some("hi\n".into()),
            version: Some("v1".into()),
        },
        json!({ "type": "file", "size": 3, "text": "hi\n", "version": "v1" }),
    );
    golden(
        Reply::File {
            size: 9,
            text: None,
            version: None,
        },
        json!({ "type": "file", "size": 9 }),
    );
    golden(
        Command::WriteFile {
            root: FileRoot {
                project_id: PROJECT,
                thread_id: None,
            },
            path: "src/lib.rs".into(),
            text: "hi\n".into(),
            version: Some("v1".into()),
        },
        json!({
            "type": "write_file",
            "root": { "project_id": ID_2 },
            "path": "src/lib.rs",
            "text": "hi\n",
            "version": "v1",
        }),
    );
    golden(
        Reply::Written {
            version: Some("v2".into()),
        },
        json!({ "type": "written", "version": "v2" }),
    );
    golden(
        Reply::Written { version: None },
        json!({ "type": "written" }),
    );
    golden(
        Command::GetImage {
            root: FileRoot {
                project_id: PROJECT,
                thread_id: None,
            },
            link: "assets/logo.svg".into(),
        },
        json!({
            "type": "get_image",
            "root": { "project_id": ID_2 },
            "link": "assets/logo.svg",
        }),
    );
    let root = FileRoot {
        project_id: PROJECT,
        thread_id: None,
    };
    golden(
        Command::ListBranches { root },
        json!({ "type": "list_branches", "root": { "project_id": ID_2 } }),
    );
    golden(
        Command::SwitchBranch {
            root,
            name: "origin/main".into(),
            remote: true,
        },
        json!({
            "type": "switch_branch",
            "root": { "project_id": ID_2 },
            "name": "origin/main",
            "remote": true,
        }),
    );
    golden(
        Command::CreateBranch {
            root,
            name: "topic".into(),
        },
        json!({ "type": "create_branch", "root": { "project_id": ID_2 }, "name": "topic" }),
    );
    golden(
        Stream::Git { root },
        json!({ "type": "git", "root": { "project_id": ID_2 } }),
    );
    let terminal_id = TerminalId::from_uuid(uuid(4));
    let size = TerminalSize { cols: 80, rows: 24 };
    golden(
        Command::OpenTerminal {
            terminal_id,
            root: Some(root),
            size,
        },
        json!({
            "type": "open_terminal",
            "terminal_id": ID_4,
            "root": { "project_id": ID_2 },
            "size": { "cols": 80, "rows": 24 },
        }),
    );
    golden(
        Command::CloseTerminal { terminal_id },
        json!({ "type": "close_terminal", "terminal_id": ID_4 }),
    );
    golden(
        ClientMessage::TerminalInput {
            terminal_id,
            data: TerminalData(b"ls\r".to_vec()),
        },
        json!({ "type": "terminal_input", "terminal_id": ID_4, "data": "bHMN" }),
    );
    golden(
        ClientMessage::ResizeTerminal { terminal_id, size },
        json!({
            "type": "resize_terminal",
            "terminal_id": ID_4,
            "size": { "cols": 80, "rows": 24 },
        }),
    );
    golden(
        Stream::Terminal { terminal_id },
        json!({ "type": "terminal", "terminal_id": ID_4 }),
    );
    golden(
        ClientMessage::Subscribe {
            stream: Stream::Files {
                root: FileRoot {
                    project_id: PROJECT,
                    thread_id: Some(THREAD),
                },
            },
            since: None,
        },
        json!({
            "type": "subscribe",
            "stream": { "type": "files", "root": { "project_id": ID_2, "thread_id": ID_1 } },
            "since": null,
        }),
    );
    golden(ClientMessage::Ping, json!({ "type": "ping" }));
}

#[test]
fn secret_names_are_upper_case_words() {
    for (text, name) in [
        ("Stripe API key", Some("STRIPE_API_KEY")),
        (" db-password (staging) ", Some("DB_PASSWORD_STAGING")),
        ("STRIPE_API_KEY", Some("STRIPE_API_KEY")),
        ("../..", None),
        ("", None),
    ] {
        assert_eq!(protocol::secret_name(text).as_deref(), name, "{text:?}");
    }
    let long = protocol::secret_name(&format!("{} b", "a".repeat(63))).unwrap();
    assert_eq!(long, "A".repeat(63));
}

#[test]
fn secrets_stay_out_of_debug_output() {
    let message = ClientMessage::Request {
        id: RequestId::from_uuid(uuid(4)),
        command: Command::ProvideSecret {
            thread_id: THREAD,
            approval_id: ApprovalId::from_uuid(uuid(2)),
            secret: Secret("sk_test_1".into()),
        },
    };
    let debug = format!("{message:?} {message:#?}");
    assert!(debug.contains("ProvideSecret"), "{debug}");
    assert!(!debug.contains("sk_test_1"), "{debug}");
}

#[test]
fn golden_host_messages() {
    golden(
        HostMessage::Welcome {
            version: ProtocolVersion::CURRENT,
            host_id: DeviceId::from_uuid(uuid(2)),
            host_name: "Studio".into(),
            host_version: "0.1.0".into(),
        },
        json!({
            "type": "welcome",
            "version": { "major": 0, "minor": 54 },
            "host_id": ID_2,
            "host_name": "Studio",
            "host_version": "0.1.0",
        }),
    );
    golden(
        HostMessage::Rejected {
            error: ProtocolError::new(ErrorCode::VersionMismatch, "too old"),
        },
        json!({
            "type": "rejected",
            "error": { "code": "version_mismatch", "message": "too old" },
        }),
    );
    golden(
        HostMessage::Response {
            id: RequestId::from_uuid(uuid(4)),
            result: Ok(Reply::Thread { thread: thread() }),
        },
        json!({
            "type": "response",
            "id": ID_4,
            "result": {
                "ok": {
                    "type": "thread",
                    "thread": {
                        "id": ID_1,
                        "project_id": ID_2,
                        "title": "Fix tests",
                        "harness": "claude_code",
                        "worktree": {
                            "path": "/Users/me/.kune/worktrees/fix-tests",
                            "branch": "kune/fix-tests",
                        },
                        "status": "awaiting_approval",
                        "archived": false,
                        "config": {
                            "model": "claude-opus-5-5",
                            "effort": "xhigh",
                            "fast_mode": true,
                            "access": "accept_edits",
                        },
                        "created_at": 1,
                        "updated_at": 2,
                    },
                },
            },
        }),
    );
    golden(
        HostMessage::Response {
            id: RequestId::from_uuid(uuid(4)),
            result: Err(ProtocolError::new(ErrorCode::NotFound, "no such thread")),
        },
        json!({
            "type": "response",
            "id": ID_4,
            "result": { "error": { "code": "not_found", "message": "no such thread" } },
        }),
    );
    golden(
        HostMessage::HostEvent {
            event: HostEvent::ProjectAdded(project()),
        },
        json!({
            "type": "host_event",
            "event": {
                "type": "project_added",
                "id": ID_2,
                "name": "kune",
                "root": "C:\\code\\kune",
                "created_at": 1,
            },
        }),
    );
    golden(
        HostMessage::ThreadEvent {
            thread_id: THREAD,
            seq: Seq(3),
            event: ThreadEvent::ItemStarted(Item {
                id: ItemId::from_uuid(uuid(4)),
                session_id: SessionId::from_uuid(uuid(3)),
                turn_id: Some(TurnId::from_uuid(uuid(2))),
                status: ItemStatus::InProgress,
                created_at: Timestamp(5),
                completed_at: None,
                kind: ItemKind::ToolCall(ToolCall {
                    name: "Bash".into(),
                    title: "cargo test".into(),
                    tool: ToolKind::Shell,
                    input: json!({ "command": "cargo test" }),
                    output: None,
                }),
            }),
        },
        json!({
            "type": "thread_event",
            "thread_id": ID_1,
            "seq": 3,
            "event": {
                "type": "item_started",
                "id": ID_4,
                "session_id": ID_3,
                "turn_id": ID_2,
                "status": "in_progress",
                "created_at": 5,
                "kind": {
                    "type": "tool_call",
                    "name": "Bash",
                    "title": "cargo test",
                    "tool": "shell",
                    "input": { "command": "cargo test" },
                    "output": null,
                },
            },
        }),
    );
    golden(
        HostMessage::ThreadEvent {
            thread_id: THREAD,
            seq: Seq(9),
            event: ThreadEvent::SessionEnded {
                session_id: SessionId::from_uuid(uuid(3)),
                reason: EndReason::Crashed {
                    code: Some(1),
                    message: None,
                },
                at: Timestamp(8),
            },
        },
        json!({
            "type": "thread_event",
            "thread_id": ID_1,
            "seq": 9,
            "event": {
                "type": "session_ended",
                "session_id": ID_3,
                "reason": { "type": "crashed", "code": 1, "message": null },
                "at": 8,
            },
        }),
    );
    golden(
        HostMessage::ThreadEvent {
            thread_id: THREAD,
            seq: Seq(10),
            event: ThreadEvent::TurnCompleted {
                turn_id: TurnId::from_uuid(uuid(2)),
                outcome: TurnOutcome::Interrupted,
                usage: Usage {
                    input_tokens: 10,
                    output_tokens: 2,
                    cache_read_tokens: 0,
                    cache_write_tokens: 0,
                    cost_usd: None,
                },
                at: Timestamp(9),
            },
        },
        json!({
            "type": "thread_event",
            "thread_id": ID_1,
            "seq": 10,
            "event": {
                "type": "turn_completed",
                "turn_id": ID_2,
                "outcome": "interrupted",
                "usage": {
                    "input_tokens": 10,
                    "output_tokens": 2,
                    "cache_read_tokens": 0,
                    "cache_write_tokens": 0,
                    "cost_usd": null,
                },
                "at": 9,
            },
        }),
    );
    golden(
        HostMessage::ThreadEvent {
            thread_id: THREAD,
            seq: Seq(11),
            event: ThreadEvent::ContextUpdated {
                session_id: SessionId::from_uuid(uuid(3)),
                context: ContextUsage {
                    used_tokens: 42_000,
                    window_tokens: Some(200_000),
                    cached_until: Some(Timestamp(7)),
                },
            },
        },
        json!({
            "type": "thread_event",
            "thread_id": ID_1,
            "seq": 11,
            "event": {
                "type": "context_updated",
                "session_id": ID_3,
                "context": {
                    "used_tokens": 42000,
                    "window_tokens": 200000,
                    "cached_until": 7,
                },
            },
        }),
    );
    golden(
        HostMessage::ThreadEvent {
            thread_id: THREAD,
            seq: Seq(12),
            event: ThreadEvent::PromptSuggested {
                turn_id: TurnId::from_uuid(uuid(3)),
                text: "Run the tests".into(),
            },
        },
        json!({
            "type": "thread_event",
            "thread_id": ID_1,
            "seq": 12,
            "event": {
                "type": "prompt_suggested",
                "turn_id": ID_3,
                "text": "Run the tests",
            },
        }),
    );
    golden(
        HostMessage::ThreadEvent {
            thread_id: THREAD,
            seq: Seq(12),
            event: ThreadEvent::TurnWithdrawn {
                turn_id: TurnId::from_uuid(uuid(4)),
            },
        },
        json!({
            "type": "thread_event",
            "thread_id": ID_1,
            "seq": 12,
            "event": { "type": "turn_withdrawn", "turn_id": ID_4 },
        }),
    );
    golden(
        HostMessage::ThreadEvent {
            thread_id: THREAD,
            seq: Seq(13),
            event: ThreadEvent::SubagentUpdated(Subagent {
                call: ItemId::from_uuid(uuid(2)),
                session_id: SessionId::from_uuid(uuid(3)),
                turn_id: TurnId::from_uuid(uuid(4)),
                status: ItemStatus::Completed,
                started_at: Timestamp(5),
                completed_at: Some(Timestamp(9)),
            }),
        },
        json!({
            "type": "thread_event",
            "thread_id": ID_1,
            "seq": 13,
            "event": {
                "type": "subagent_updated",
                "call": ID_2,
                "session_id": ID_3,
                "turn_id": ID_4,
                "status": "completed",
                "started_at": 5,
                "completed_at": 9,
            },
        }),
    );
    golden(
        ThreadEvent::BackgroundStarted(BackgroundTask {
            call: ItemId::from_uuid(uuid(2)),
            session_id: SessionId::from_uuid(uuid(3)),
            label: "Run the server".into(),
            tool: ToolKind::Shell,
            started_at: Timestamp(5),
        }),
        json!({
            "type": "background_started",
            "call": ID_2,
            "session_id": ID_3,
            "label": "Run the server",
            "tool": "shell",
            "started_at": 5,
        }),
    );
    golden(
        ThreadEvent::BackgroundFinished {
            call: ItemId::from_uuid(uuid(2)),
        },
        json!({ "type": "background_finished", "call": ID_2 }),
    );
    golden(
        HostMessage::ThreadEvent {
            thread_id: THREAD,
            seq: Seq(14),
            event: ThreadEvent::SubagentItem {
                call: ItemId::from_uuid(uuid(2)),
                item: Item {
                    id: ItemId::from_uuid(uuid(1)),
                    session_id: SessionId::from_uuid(uuid(3)),
                    turn_id: Some(TurnId::from_uuid(uuid(4))),
                    status: ItemStatus::Completed,
                    created_at: Timestamp(6),
                    completed_at: None,
                    kind: ItemKind::AssistantMessage { text: "Hi".into() },
                },
            },
        },
        json!({
            "type": "thread_event",
            "thread_id": ID_1,
            "seq": 14,
            "event": {
                "type": "subagent_item",
                "call": ID_2,
                "item": {
                    "id": ID_1,
                    "session_id": ID_3,
                    "turn_id": ID_4,
                    "status": "completed",
                    "created_at": 6,
                    "kind": { "type": "assistant_message", "text": "Hi" },
                },
            },
        }),
    );
    golden(
        HostMessage::ThreadDelta {
            thread_id: THREAD,
            delta: ThreadDelta::Text {
                item_id: ItemId::from_uuid(uuid(4)),
                text: "Hel".into(),
            },
        },
        json!({
            "type": "thread_delta",
            "thread_id": ID_1,
            "delta": { "type": "text", "item_id": ID_4, "text": "Hel" },
        }),
    );
    golden(
        HostMessage::FilesChanged {
            root: FileRoot {
                project_id: PROJECT,
                thread_id: None,
            },
            paths: vec!["src/lib.rs".into()],
            rescan: false,
        },
        json!({
            "type": "files_changed",
            "root": { "project_id": ID_2 },
            "paths": ["src/lib.rs"],
        }),
    );
    let root = FileRoot {
        project_id: PROJECT,
        thread_id: None,
    };
    golden(
        HostMessage::GitHead {
            root,
            head: Some(GitHead {
                branch: Some("main".into()),
                commit: Some("de79b5d".into()),
            }),
        },
        json!({
            "type": "git_head",
            "root": { "project_id": ID_2 },
            "head": { "branch": "main", "commit": "de79b5d" },
        }),
    );
    let terminal_id = TerminalId::from_uuid(uuid(4));
    golden(
        HostMessage::TerminalOutput {
            terminal_id,
            seq: Seq(3),
            data: TerminalData(vec![0xff, 0x1b, b'[']),
            reset: false,
            replay: true,
        },
        json!({
            "type": "terminal_output",
            "terminal_id": ID_4,
            "seq": 3,
            "data": "/xtb",
            "replay": true,
        }),
    );
    golden(
        HostMessage::TerminalExited {
            terminal_id,
            code: Some(1),
        },
        json!({ "type": "terminal_exited", "terminal_id": ID_4, "code": 1 }),
    );
    golden(
        HostMessage::GitHead { root, head: None },
        json!({ "type": "git_head", "root": { "project_id": ID_2 } }),
    );
    golden(
        Reply::Branches {
            head: Some(GitHead {
                branch: Some("main".into()),
                commit: None,
            }),
            branches: vec![
                GitBranch {
                    name: "main".into(),
                    remote: false,
                    updated_at: Timestamp(1000),
                    elsewhere: true,
                },
                GitBranch {
                    name: "origin/topic".into(),
                    remote: true,
                    updated_at: Timestamp(0),
                    elsewhere: false,
                },
            ],
            default: Some("main".into()),
        },
        json!({
            "type": "branches",
            "head": { "branch": "main" },
            "branches": [
                { "name": "main", "updated_at": 1000, "elsewhere": true },
                { "name": "origin/topic", "remote": true, "updated_at": 0 },
            ],
            "default": "main",
        }),
    );
    golden(HostMessage::Pong, json!({ "type": "pong" }));
}

#[test]
fn threads_from_before_configs_get_the_default() {
    let mut json = serde_json::to_value(thread()).unwrap();
    json.as_object_mut().unwrap().remove("config");
    let thread: Thread = serde_json::from_value(json).unwrap();
    assert_eq!(thread.config, RunConfig::default());
}

#[test]
fn a_thread_names_its_parent_only_when_an_agent_started_it() {
    let json = serde_json::to_value(thread()).unwrap();
    assert!(json.get("parent").is_none());
    let started = Thread {
        parent: Some(THREAD),
        ..thread()
    };
    let json = serde_json::to_value(&started).unwrap();
    assert_eq!(json["parent"], ID_1);
    assert_eq!(serde_json::from_value::<Thread>(json).unwrap(), started);
}

#[test]
fn golden_handoffs() {
    let from = ForkedFrom {
        thread_id: THREAD,
        turn_id: TurnId::from_uuid(uuid(3)),
    };
    let json = serde_json::to_value(thread()).unwrap();
    assert!(json.get("forked_from").is_none());
    let forked = Thread {
        forked_from: Some(from),
        ..thread()
    };
    let json = serde_json::to_value(&forked).unwrap();
    assert_eq!(
        json["forked_from"],
        json!({ "thread_id": ID_1, "turn_id": ID_3 })
    );
    assert_eq!(serde_json::from_value::<Thread>(json).unwrap(), forked);

    golden(
        Command::SetThreadHarness {
            thread_id: THREAD,
            harness: HarnessId::CODEX,
            config: RunConfig::default(),
        },
        json!({
            "type": "set_thread_harness",
            "thread_id": ID_1,
            "harness": "codex",
            "config": { "model": null, "effort": null, "fast_mode": false, "access": null },
        }),
    );
    golden(
        Command::ForkThread {
            thread_id: ThreadId::from_uuid(uuid(4)),
            from,
            harness: HarnessId::CODEX,
            title: None,
            config: RunConfig::default(),
            worktree: false,
            worktree_options: None,
        },
        json!({
            "type": "fork_thread",
            "thread_id": ID_4,
            "from": { "thread_id": ID_1, "turn_id": ID_3 },
            "harness": "codex",
            "title": null,
            "config": { "model": null, "effort": null, "fast_mode": false, "access": null },
        }),
    );
    let handoff = |reason, models: Option<(&str, &str)>, native, omitted| {
        ItemKind::Handoff(Handoff {
            reason,
            from: HarnessId::CLAUDE_CODE,
            from_model: models.map(|(from, _)| from.into()),
            to: HarnessId::CODEX,
            to_model: models.map(|(_, to)| to.into()),
            native,
            omitted,
        })
    };
    golden(
        handoff(
            HandoffReason::Switched,
            Some(("claude-opus-5-5", "gpt-6")),
            false,
            0,
        ),
        json!({
            "type": "handoff",
            "reason": "switched",
            "from": "claude_code",
            "from_model": "claude-opus-5-5",
            "to": "codex",
            "to_model": "gpt-6",
        }),
    );
    golden(
        handoff(HandoffReason::Forked, None, true, 4),
        json!({
            "type": "handoff",
            "reason": "forked",
            "from": "claude_code",
            "to": "codex",
            "native": true,
            "omitted": 4,
        }),
    );
    golden(
        ItemKind::BackgroundEnded(BackgroundEnded {
            label: "Run the tests".into(),
            tool: ToolKind::Shell,
            exit_code: Some(3),
            duration_ms: Some(12_144),
        }),
        json!({
            "type": "background_ended",
            "label": "Run the tests",
            "tool": "shell",
            "exit_code": 3,
            "duration_ms": 12144,
        }),
    );
    golden(
        ItemKind::BackgroundEnded(BackgroundEnded {
            label: "Find the bug".into(),
            tool: ToolKind::Task,
            exit_code: None,
            duration_ms: None,
        }),
        json!({ "type": "background_ended", "label": "Find the bug", "tool": "task" }),
    );
    let newer: HandoffReason = serde_json::from_value(json!("merged")).unwrap();
    assert_eq!(newer, HandoffReason::Unknown);
}

#[test]
fn create_thread_worktree_defaults_to_false() {
    let command: Command = serde_json::from_value(json!({
        "type": "create_thread",
        "project_id": PROJECT,
        "harness": "claude_code",
        "title": null,
    }))
    .unwrap();
    assert_eq!(
        command,
        Command::CreateThread {
            project_id: PROJECT,
            harness: HarnessId::CLAUDE_CODE,
            title: None,
            worktree: false,
            config: RunConfig::default(),
            thread_id: None,
            worktree_options: None,
        }
    );
}

#[test]
fn worktree_options() {
    golden(
        Command::CreateThread {
            project_id: PROJECT,
            harness: HarnessId::CLAUDE_CODE,
            title: None,
            worktree: true,
            config: RunConfig::default(),
            thread_id: None,
            worktree_options: Some(WorktreeOptions {
                prefix: "kune/".into(),
                name: Some("Fix the build".into()),
                base: WorktreeBase::Branch {
                    name: "origin/main".into(),
                },
                copy: vec![".env*".into()],
            }),
        },
        json!({
            "type": "create_thread",
            "project_id": PROJECT,
            "harness": "claude_code",
            "title": null,
            "worktree": true,
            "config": { "model": null, "effort": null, "fast_mode": false, "access": null },
            "worktree_options": {
                "prefix": "kune/",
                "name": "Fix the build",
                "base": { "type": "branch", "name": "origin/main" },
                "copy": [".env*"],
            },
        }),
    );
    let options: WorktreeOptions =
        serde_json::from_value(json!({ "base": { "type": "someday" } })).unwrap();
    assert_eq!(options.base, WorktreeBase::Unknown);
    golden(
        Command::ArchiveThread {
            thread_id: THREAD,
            archived: true,
            remove_worktree: true,
        },
        json!({
            "type": "archive_thread",
            "thread_id": THREAD,
            "archived": true,
            "remove_worktree": true,
        }),
    );
    golden(
        Command::RenameWorktreeBranch {
            thread_id: THREAD,
            prefix: "kune/".into(),
            name: "Fix the build".into(),
        },
        json!({
            "type": "rename_worktree_branch",
            "thread_id": THREAD,
            "prefix": "kune/",
            "name": "Fix the build",
        }),
    );
}

#[test]
fn client_chosen_ids_are_optional() {
    golden(
        Command::CreateThread {
            project_id: PROJECT,
            harness: HarnessId::CLAUDE_CODE,
            title: None,
            worktree: false,
            config: RunConfig::default(),
            thread_id: Some(THREAD),
            worktree_options: None,
        },
        json!({
            "type": "create_thread",
            "project_id": PROJECT,
            "harness": "claude_code",
            "title": null,
            "worktree": false,
            "config": { "model": null, "effort": null, "fast_mode": false, "access": null },
            "thread_id": ID_1,
        }),
    );
    // From a client before 0.17, and what a client without an ID sends.
    golden(
        Command::SendMessage {
            thread_id: THREAD,
            content: vec![],
            message_id: None,
            steer: false,
            suggest: false,
        },
        json!({ "type": "send_message", "thread_id": ID_1, "content": [] }),
    );
    golden(
        Command::PrepareSession {
            thread_id: THREAD,
            new: None,
            suggest: false,
        },
        json!({ "type": "prepare_session", "thread_id": ID_1 }),
    );
}

#[test]
fn golden_gate_messages() {
    golden(
        GateRequest::Open {
            name: "MacBook".into(),
            platform: "macos".into(),
            app_version: "0.1.0".into(),
            protocol: ProtocolVersion {
                major: 0,
                minor: 17,
            },
        },
        json!({
            "type": "open",
            "name": "MacBook",
            "platform": "macos",
            "app_version": "0.1.0",
            "protocol": { "major": 0, "minor": 17 },
        }),
    );
    golden(
        GateRequest::PairingRequest,
        json!({ "type": "pairing_request" }),
    );
    golden(GateReply::Admitted, json!({ "type": "admitted" }));
    golden(
        GateReply::PairingRequired,
        json!({ "type": "pairing_required" }),
    );
    golden(GateReply::Paired, json!({ "type": "paired" }));
    golden(
        GateReply::Denied {
            reason: DenyReason::IncomingDisabled,
        },
        json!({ "type": "denied", "reason": "incoming_disabled" }),
    );
    for (reason, text) in [
        (DenyReason::Revoked, "revoked"),
        (DenyReason::IdentityChanged, "identity_changed"),
        (DenyReason::RateLimited, "rate_limited"),
        (DenyReason::Incompatible, "incompatible"),
        (DenyReason::Declined, "declined"),
        (DenyReason::Expired, "expired"),
    ] {
        golden(reason, json!(text));
    }

    let unknown: GateReply = serde_json::from_value(json!({ "type": "queued" })).unwrap();
    assert_eq!(unknown, GateReply::Unknown);
    let unknown: GateRequest = serde_json::from_value(json!({ "type": "resume" })).unwrap();
    assert_eq!(unknown, GateRequest::Unknown);
    let reason: DenyReason = serde_json::from_value(json!("banned")).unwrap();
    assert_eq!(reason, DenyReason::Unknown);
}

#[test]
fn golden_relay_control() {
    const KEY: &str = "0101010101010101010101010101010101010101010101010101010101010101";
    let device = DirectoryDevice {
        id: DeviceId::from_uuid(uuid(2)),
        name: "Gaming PC".into(),
        platform: "windows".into(),
        version: "0.1.0".into(),
        public_key: PublicKey::from_bytes([1; 32]),
        created_at: Timestamp(1),
        last_seen_at: Timestamp(2),
        accepts_remote: true,
        online: false,
    };
    let device_json = json!({
        "id": ID_2,
        "name": "Gaming PC",
        "platform": "windows",
        "version": "0.1.0",
        "public_key": KEY,
        "created_at": 1,
        "last_seen_at": 2,
        "accepts_remote": true,
        "online": false,
    });
    let revoked = RevokedKey {
        device_id: DeviceId::from_uuid(uuid(3)),
        public_key: PublicKey::from_bytes([1; 32]),
        revoked_at: Timestamp(3),
    };
    let channel = ChannelId::from_u64(0x00ff_0000_0000_0001);

    golden(
        RelayControl::Ready {
            device_id: DeviceId::from_uuid(uuid(1)),
            epoch: 7,
            devices: vec![device.clone()],
            revoked_keys: vec![revoked],
        },
        json!({
            "type": "ready",
            "device_id": ID_1,
            "epoch": 7,
            "devices": [device_json.clone()],
            "revoked_keys": [{ "device_id": ID_3, "public_key": KEY, "revoked_at": 3 }],
        }),
    );
    golden(
        RelayControl::Presence {
            device_id: DeviceId::from_uuid(uuid(2)),
            online: true,
            epoch: 8,
            accepts_remote: false,
        },
        json!({
            "type": "presence",
            "device_id": ID_2,
            "online": true,
            "epoch": 8,
            "accepts_remote": false,
        }),
    );
    let mut updated = device_json.clone();
    updated["type"] = json!("device_updated");
    golden(RelayControl::DeviceUpdated(device), updated);
    golden(
        RelayControl::DeviceRevoked(revoked),
        json!({ "type": "device_revoked", "device_id": ID_3, "public_key": KEY, "revoked_at": 3 }),
    );
    golden(
        RelayControl::Undeliverable {
            peer: DeviceId::from_uuid(uuid(2)),
            channel,
            reason: UndeliverableReason::UnknownDevice,
        },
        json!({
            "type": "undeliverable",
            "peer": ID_2,
            "channel": "00ff000000000001",
            "reason": "unknown_device",
        }),
    );
    golden(
        RelayControl::ChannelReset {
            peer: DeviceId::from_uuid(uuid(2)),
            channel,
        },
        json!({ "type": "channel_reset", "peer": ID_2, "channel": "00ff000000000001" }),
    );
    golden(
        RelayControl::GoingAway {
            retry_after_ms: 2500,
        },
        json!({ "type": "going_away", "retry_after_ms": 2500 }),
    );
    golden(UndeliverableReason::Offline, json!("offline"));
    golden(UndeliverableReason::Busy, json!("busy"));

    let unknown: RelayControl =
        serde_json::from_value(json!({ "type": "maintenance", "at": 5 })).unwrap();
    assert_eq!(unknown, RelayControl::Unknown);
    let reason: UndeliverableReason = serde_json::from_value(json!("muted")).unwrap();
    assert_eq!(reason, UndeliverableReason::Unknown);
}

#[test]
fn snapshots_preserve_interrupted_turns_and_accept_older_snapshots() {
    let mut state = ThreadState::new(ThreadId::generate());
    let mut snapshot = serde_json::to_value(&state).unwrap();
    assert!(snapshot.get("interrupted_turns").is_none());
    assert_eq!(
        serde_json::from_value::<ThreadState>(snapshot.clone()).unwrap(),
        state
    );
    let turn = TurnId::generate();
    state.interrupted_turns.insert(turn);
    snapshot["interrupted_turns"] = json!([turn]);
    golden(state, snapshot);
}

#[test]
fn a_turns_changes_are_kept_by_its_id() {
    let changes = TurnChanges {
        files: 3,
        added: 10,
        removed: 2,
    };
    let turn_id = TurnId::from_uuid(uuid(2));
    let counts = json!({ "files": 3, "added": 10, "removed": 2 });
    golden(
        ThreadEvent::TurnChanged { turn_id, changes },
        json!({ "type": "turn_changed", "turn_id": ID_2, "changes": counts }),
    );
    let mut state = ThreadState::new(THREAD);
    let mut snapshot = serde_json::to_value(&state).unwrap();
    assert!(snapshot.get("changes").is_none());
    let changed = ThreadEvent::TurnChanged { turn_id, changes };
    state.apply(Seq(1), &changed).unwrap();
    assert_eq!(state.changes[&turn_id], changes);
    snapshot["seq"] = json!(1);
    snapshot["changes"] = json!({ ID_2: counts });
    golden(state, snapshot);
}

#[test]
fn a_goal_is_updated_checked_and_cleared() {
    let session_id = SessionId::from_uuid(uuid(3));
    golden(
        ThreadEvent::GoalUpdated {
            session_id,
            goal: Some(Goal {
                condition: "The tests pass".into(),
                started_at: Timestamp(5),
                checks: 2,
                reason: Some("One fails".into()),
            }),
        },
        json!({
            "type": "goal_updated",
            "session_id": ID_3,
            "goal": {
                "condition": "The tests pass",
                "started_at": 5,
                "checks": 2,
                "reason": "One fails",
            },
        }),
    );
    golden(
        ThreadEvent::GoalUpdated {
            session_id,
            goal: None,
        },
        json!({ "type": "goal_updated", "session_id": ID_3 }),
    );
    golden(
        ItemKind::GoalChecked(GoalCheck {
            verdict: GoalVerdict::Met,
            reason: Some("All pass".into()),
            duration_ms: Some(13_411),
            checks: Some(3),
        }),
        json!({
            "type": "goal_checked",
            "verdict": "met",
            "reason": "All pass",
            "duration_ms": 13411,
            "checks": 3,
        }),
    );
    golden(
        ItemKind::GoalChecked(GoalCheck {
            verdict: GoalVerdict::NotMet,
            reason: None,
            duration_ms: None,
            checks: None,
        }),
        json!({ "type": "goal_checked", "verdict": "not_met" }),
    );
    assert_eq!(json!(GoalVerdict::Blocked), json!("blocked"));
    let newer: GoalVerdict = serde_json::from_value(json!("postponed")).unwrap();
    assert_eq!(newer, GoalVerdict::Unknown);
    golden(
        Command::ClearGoal { thread_id: THREAD },
        json!({ "type": "clear_goal", "thread_id": ID_1 }),
    );
}

#[test]
fn a_background_task_is_stopped_by_its_call() {
    golden(
        Command::StopBackground {
            thread_id: THREAD,
            call: ItemId::from_uuid(uuid(2)),
        },
        json!({ "type": "stop_background", "thread_id": ID_1, "call": ID_2 }),
    );
}

#[test]
fn an_interrupt_only_says_when_it_takes_the_message_back() {
    let interrupt = |take_back| Command::Interrupt {
        thread_id: THREAD,
        take_back,
    };
    let plain = serde_json::to_value(interrupt(false)).unwrap();
    assert!(plain.get("take_back").is_none());
    golden(interrupt(false), plain.clone());
    let mut taking_back = plain;
    taking_back["take_back"] = json!(true);
    golden(interrupt(true), taking_back);
}

#[test]
fn golden_harness_status() {
    golden(
        HostEvent::HarnessUpdated(HarnessInfo {
            id: HarnessId::CLAUDE_CODE,
            name: "Claude Code".into(),
            available: true,
            version: Some("2.1.345".into()),
            models: vec![],
            default_model: None,
            access: vec![],
            skills: false,
            status: HarnessStatus {
                checked: true,
                path: Some("/bin/claude".into()),
                latest_version: Some("2.1.347".into()),
                account: Some(HarnessAccount {
                    signed_in: true,
                    email: Some("a@example.com".into()),
                    method: None,
                    plan: Some("Max 5×".into()),
                    organization: None,
                }),
                activity: Some(HarnessActivity::Updating),
                error: None,
                usage: Some(HarnessUsage {
                    checked_at: Timestamp(5),
                    limits: vec![
                        UsageLimit {
                            id: "session".into(),
                            used: 393,
                            window_minutes: Some(300),
                            scope: None,
                            resets_at: Some(Timestamp(9)),
                            forecast: Some(UsageForecast::RunsOut { at: Timestamp(7) }),
                        },
                        UsageLimit {
                            id: "weekly_scoped:Fable".into(),
                            used: 0,
                            window_minutes: None,
                            scope: Some("Fable".into()),
                            resets_at: None,
                            forecast: Some(UsageForecast::Lasts { used: 560 }),
                        },
                    ],
                }),
            },
        }),
        json!({
            "type": "harness_updated",
            "id": "claude_code",
            "name": "Claude Code",
            "available": true,
            "version": "2.1.345",
            "models": [],
            "default_model": null,
            "access": [],
            "status": {
                "checked": true,
                "path": "/bin/claude",
                "latest_version": "2.1.347",
                "account": { "signed_in": true, "email": "a@example.com", "plan": "Max 5×" },
                "activity": { "type": "updating" },
                "usage": {
                    "checked_at": 5,
                    "limits": [
                        {
                            "id": "session",
                            "used": 393,
                            "window_minutes": 300,
                            "resets_at": 9,
                            "forecast": { "type": "runs_out", "at": 7 },
                        },
                        {
                            "id": "weekly_scoped:Fable",
                            "used": 0,
                            "scope": "Fable",
                            "forecast": { "type": "lasts", "used": 560 },
                        },
                    ],
                },
            },
        }),
    );

    // From a host before 0.11.
    let info: HarnessInfo = serde_json::from_value(json!({
        "id": "claude_code",
        "name": "Claude Code",
        "available": true,
        "version": null,
    }))
    .unwrap();
    assert_eq!(info.status, HarnessStatus::default());
}

#[test]
fn golden_action_request() {
    golden(
        ActionRequest {
            label: "Drop table".into(),
            details: vec![
                ActionDetail {
                    label: "Rows".into(),
                    value: "12,408".into(),
                    code: false,
                },
                ActionDetail {
                    label: "Command".into(),
                    value: "bun migrate.ts".into(),
                    code: true,
                },
            ],
            warning: Some("It can't be recovered.".into()),
        },
        json!({
            "label": "Drop table",
            "details": [
                { "label": "Rows", "value": "12,408" },
                { "label": "Command", "value": "bun migrate.ts", "code": true },
            ],
            "warning": "It can't be recovered.",
        }),
    );
    golden(
        ActionRequest {
            label: "Deploy".into(),
            details: Vec::new(),
            warning: None,
        },
        json!({ "label": "Deploy" }),
    );
}

#[test]
fn golden_approval_reason() {
    let approval = |reason: Option<&str>, once| Approval {
        id: APPROVAL,
        session_id: SESSION,
        item_id: None,
        title: "Bash: rm -f out/*".into(),
        detail: None,
        requested_at: at(1),
        questions: Vec::new(),
        secret: None,
        action: None,
        reason: reason.map(Into::into),
        once,
    };
    let old = json!({
        "id": APPROVAL,
        "session_id": SESSION,
        "item_id": null,
        "title": "Bash: rm -f out/*",
        "detail": null,
        "requested_at": at(1),
    });
    let mut new = old.clone();
    new["reason"] = json!("Dangerous rm operation");
    new["once"] = json!(true);
    golden(approval(None, false), old);
    golden(approval(Some("Dangerous rm operation"), true), new);
}

#[test]
fn every_message_round_trips() {
    let request = |command| ClientMessage::Request {
        id: RequestId::from_uuid(uuid(9)),
        command,
    };
    let terminal_id = TerminalId::from_uuid(uuid(4));
    let client = [
        request(Command::OpenTerminal {
            terminal_id,
            root: None,
            size: TerminalSize { cols: 80, rows: 24 },
        }),
        request(Command::CloseTerminal { terminal_id }),
        ClientMessage::TerminalInput {
            terminal_id,
            data: TerminalData(vec![0, 0xff]),
        },
        ClientMessage::ResizeTerminal {
            terminal_id,
            size: TerminalSize { cols: 80, rows: 24 },
        },
        request(Command::CreateProject {
            root: "/code/kune".into(),
            name: None,
        }),
        request(Command::RemoveProject {
            project_id: PROJECT,
        }),
        request(Command::HideProject {
            project_id: PROJECT,
        }),
        request(Command::RenameProject {
            project_id: PROJECT,
            name: "Kune".into(),
        }),
        request(Command::SaveSecret {
            project_id: PROJECT,
            name: "STRIPE_API_KEY".into(),
            secret: Secret("sk_test_1".into()),
            replace: true,
        }),
        request(Command::SetProjectIcon {
            project_id: PROJECT,
            icon: None,
        }),
        request(Command::GetProjectIcon {
            project_id: PROJECT,
        }),
        request(Command::CreateThread {
            project_id: PROJECT,
            harness: HarnessId::new("someday_agent"),
            title: Some("New".into()),
            worktree: true,
            config: RunConfig::default(),
            thread_id: Some(THREAD),
            worktree_options: None,
        }),
        request(Command::SetThreadConfig {
            thread_id: THREAD,
            config: thread().config,
        }),
        request(Command::SetThreadHarness {
            thread_id: THREAD,
            harness: HarnessId::CODEX,
            config: thread().config,
        }),
        request(Command::ForkThread {
            thread_id: THREAD,
            from: ForkedFrom {
                thread_id: ThreadId::from_uuid(uuid(5)),
                turn_id: TurnId::from_uuid(uuid(6)),
            },
            harness: HarnessId::CODEX,
            title: Some("New".into()),
            config: RunConfig::default(),
            worktree: true,
            worktree_options: Some(WorktreeOptions::default()),
        }),
        request(Command::RenameThread {
            thread_id: THREAD,
            title: "Renamed".into(),
        }),
        request(Command::ArchiveThread {
            thread_id: THREAD,
            archived: true,
            remove_worktree: false,
        }),
        request(Command::PinThread {
            thread_id: THREAD,
            pinned: true,
        }),
        request(Command::MarkThread {
            thread_id: THREAD,
            unread: true,
        }),
        request(Command::MuteThread {
            thread_id: THREAD,
            muted: true,
        }),
        request(Command::HideThread {
            thread_id: THREAD,
            hidden: Some(Hidden::Until { at: Timestamp(3) }),
        }),
        request(Command::HideThread {
            thread_id: THREAD,
            hidden: None,
        }),
        request(Command::Interrupt {
            thread_id: THREAD,
            take_back: false,
        }),
        request(Command::StopThread { thread_id: THREAD }),
        request(Command::StopBackground {
            thread_id: THREAD,
            call: ItemId::from_uuid(uuid(2)),
        }),
        request(Command::ClearGoal { thread_id: THREAD }),
        request(Command::ListHarnesses),
        request(Command::GenerateText {
            harness: HarnessId::CLAUDE_CODE,
            model: None,
            prompt: "Title this".into(),
        }),
        request(Command::RefreshHarnesses { harness: None }),
        request(Command::RefreshHarnesses {
            harness: Some(HarnessId::CLAUDE_CODE),
        }),
        request(Command::SignIn {
            harness: HarnessId::CLAUDE_CODE,
        }),
        request(Command::SubmitSignInCode {
            harness: HarnessId::CLAUDE_CODE,
            code: "abc#def".into(),
        }),
        request(Command::CancelSignIn {
            harness: HarnessId::CLAUDE_CODE,
        }),
        request(Command::SignOut {
            harness: HarnessId::CLAUDE_CODE,
        }),
        request(Command::UpdateHarness {
            harness: HarnessId::CLAUDE_CODE,
        }),
        request(Command::ListSkills {
            harness: HarnessId::CLAUDE_CODE,
            project_id: PROJECT,
        }),
        request(Command::ListRecentFolders),
        request(Command::BrowseFolders {
            path: Some("C:\\code".into()),
        }),
        request(Command::SearchFiles {
            root: FileRoot {
                project_id: PROJECT,
                thread_id: Some(THREAD),
            },
            query: "lib rs".into(),
            show_hidden: true,
        }),
        request(Command::CreateEntry {
            root: FileRoot {
                project_id: PROJECT,
                thread_id: None,
            },
            path: "src/new".into(),
            directory: true,
        }),
        request(Command::RenameEntry {
            root: FileRoot {
                project_id: PROJECT,
                thread_id: None,
            },
            path: "src/new".into(),
            name: "old".into(),
        }),
        request(Command::TrashEntry {
            root: FileRoot {
                project_id: PROJECT,
                thread_id: None,
            },
            path: "src/old".into(),
        }),
        request(Command::PrepareSession {
            thread_id: THREAD,
            new: Some(NewSession {
                project_id: ProjectId::from_uuid(uuid(2)),
                harness: HarnessId::CODEX,
                config: RunConfig::default(),
            }),
            suggest: true,
        }),
        request(Command::SendMessage {
            thread_id: THREAD,
            content: vec![
                ContentBlock::Skill {
                    name: "deploy".into(),
                },
                ContentBlock::Text {
                    text: " to staging with ".into(),
                },
                ContentBlock::Secret {
                    name: "DEPLOY_TOKEN".into(),
                    path: None,
                },
            ],
            message_id: None,
            steer: false,
            suggest: false,
        }),
        ClientMessage::Unsubscribe {
            stream: Stream::Host,
        },
    ];
    for message in &client {
        round_trip(message);
    }

    let response = |reply| HostMessage::Response {
        id: RequestId::from_uuid(uuid(9)),
        result: Ok(reply),
    };
    let harness = HarnessInfo {
        id: HarnessId::CODEX,
        name: "Codex".into(),
        available: false,
        version: None,
        models: vec![ModelInfo {
            id: "gpt-5-codex".into(),
            label: "GPT-5 Codex".into(),
            description: Some("For code".into()),
            efforts: vec![Effort::Low, Effort::High],
            fast_mode: false,
            default_effort: Some(Effort::Low),
        }],
        default_model: Some("gpt-5-codex".into()),
        access: vec![Access::Supervised, Access::FullAccess],
        skills: false,
        status: HarnessStatus::default(),
    };
    let checked = HarnessInfo {
        available: true,
        version: Some("0.170.0".into()),
        skills: true,
        status: HarnessStatus {
            checked: true,
            path: Some("/usr/local/bin/codex".into()),
            latest_version: Some("0.177.4".into()),
            account: Some(HarnessAccount {
                signed_in: true,
                email: Some("a@example.com".into()),
                method: Some("ChatGPT".into()),
                plan: Some("Plus".into()),
                organization: None,
            }),
            activity: Some(HarnessActivity::SigningIn {
                url: Some("https://example.com/sign-in".into()),
                takes_code: true,
            }),
            error: Some("Couldn't read the login status.".into()),
            usage: Some(HarnessUsage {
                checked_at: Timestamp(1),
                limits: vec![
                    UsageLimit {
                        id: "session".into(),
                        used: 420,
                        window_minutes: Some(300),
                        scope: None,
                        resets_at: Some(Timestamp(9)),
                        forecast: Some(UsageForecast::RunsOut { at: Timestamp(5) }),
                    },
                    UsageLimit {
                        id: "weekly:fable".into(),
                        used: 0,
                        window_minutes: None,
                        scope: Some("Fable".into()),
                        resets_at: None,
                        forecast: None,
                    },
                ],
            }),
        },
        ..harness.clone()
    };
    let host = [
        response(Reply::Ok),
        response(Reply::Project { project: project() }),
        response(Reply::Harnesses {
            harnesses: vec![harness.clone()],
        }),
        response(Reply::ProjectIcon {
            icon: Some(ProjectIcon {
                media_type: "image/svg+xml".into(),
                data: "PHN2Zz4=".into(),
            }),
        }),
        response(Reply::ProjectIcon { icon: None }),
        response(Reply::Attachment {
            attachment: Attachment {
                kind: AttachmentKind::File,
                name: "notes.md".into(),
                path: "/a/2/notes.md".into(),
                media_type: "text/markdown".into(),
                size: 4,
            },
        }),
        response(Reply::AttachmentData {
            media_type: "image/png".into(),
            data: "iVBORw0K".into(),
        }),
        response(Reply::Image {
            media_type: "image/png".into(),
            data: "iVBORw0K".into(),
            width: 640,
            height: 480,
        }),
        response(Reply::Text {
            text: "Fix the build".into(),
        }),
        response(Reply::Folders {
            path: "/home/me".into(),
            parent: Some("/home".into()),
            folders: vec!["code".into(), "Documents".into()],
            roots: vec!["/".into()],
        }),
        response(Reply::RecentFolders {
            folders: vec![RecentFolder {
                path: "/home/me/code/kune".into(),
                used_at: Timestamp(1_700_000_000_000),
                harnesses: vec![HarnessId::CLAUDE_CODE, HarnessId::CODEX],
            }],
        }),
        response(Reply::Entries {
            entries: vec![DirEntry {
                name: ".env".into(),
                directory: false,
                hidden: true,
            }],
        }),
        response(Reply::Changes {
            changes: vec![GitChange {
                path: "src/lib.rs".into(),
                status: GitStatus::Modified,
            }],
        }),
        response(Reply::FileMatches {
            matches: vec![FileMatch {
                path: "src/lib.rs".into(),
                hidden: false,
            }],
            truncated: true,
            incomplete: false,
        }),
        response(Reply::Skills {
            skills: vec![
                Skill {
                    name: "deploy".into(),
                    description: Some("Ships it".into()),
                    scope: SkillScope::Project,
                },
                Skill {
                    name: "pdf".into(),
                    description: None,
                    scope: SkillScope::User,
                },
            ],
        }),
        HostMessage::HostSnapshot {
            state: HostState {
                projects: vec![project()],
                threads: vec![thread()],
                harnesses: vec![harness],
            },
        },
        HostMessage::HostEvent {
            event: HostEvent::ThreadUpdated(thread()),
        },
        HostMessage::HostEvent {
            event: HostEvent::ThreadRemoved { thread_id: THREAD },
        },
        HostMessage::HostEvent {
            event: HostEvent::HarnessUpdated(checked),
        },
        HostMessage::TerminalOutput {
            terminal_id,
            seq: Seq(2),
            data: TerminalData(vec![0, 0xff]),
            reset: true,
            replay: false,
        },
        HostMessage::TerminalExited {
            terminal_id,
            code: None,
        },
        HostMessage::FilesChanged {
            root: FileRoot {
                project_id: PROJECT,
                thread_id: Some(THREAD),
            },
            paths: Vec::new(),
            rescan: true,
        },
        HostMessage::ThreadSnapshot {
            thread_id: THREAD,
            state: play(&fake_session_messages()[..15]),
        },
    ];
    for message in host.iter().chain(&fake_session_messages()) {
        round_trip(message);
    }
}

#[test]
fn unknown_variants_decode_instead_of_failing() {
    let event: HostMessage = serde_json::from_value(json!({
        "type": "thread_event",
        "thread_id": ID_1,
        "seq": 1,
        "event": { "type": "checkpoint_created", "checkpoint": "abc" },
    }))
    .unwrap();
    assert!(matches!(
        event,
        HostMessage::ThreadEvent {
            event: ThreadEvent::Unknown,
            ..
        }
    ));

    let host_event: HostEvent =
        serde_json::from_value(json!({ "type": "host_renamed", "name": "x" })).unwrap();
    assert_eq!(host_event, HostEvent::Unknown);

    let activity: HarnessActivity =
        serde_json::from_value(json!({ "type": "installing" })).unwrap();
    assert_eq!(activity, HarnessActivity::Unknown);

    let message: HostMessage =
        serde_json::from_value(json!({ "type": "screen_frame", "bytes": "AAEC" })).unwrap();
    assert_eq!(message, HostMessage::Unknown);

    let delta: ThreadDelta =
        serde_json::from_value(json!({ "type": "image_progress", "item_id": ID_1 })).unwrap();
    assert_eq!(delta, ThreadDelta::Unknown);

    let kind: ItemKind = serde_json::from_value(json!({ "type": "plan", "steps": ["a"] })).unwrap();
    assert_eq!(kind, ItemKind::Unknown);

    let tool: ToolKind = serde_json::from_value(json!("browser")).unwrap();
    assert_eq!(tool, ToolKind::Other);

    let status: GitStatus = serde_json::from_value(json!("conflicted")).unwrap();
    assert_eq!(status, GitStatus::Unknown);
    let kind: GitRefKind = serde_json::from_value(json!("note")).unwrap();
    assert_eq!(kind, GitRefKind::Unknown);
    let tips: GitTips = serde_json::from_value(json!({ "type": "tag", "name": "v1" })).unwrap();
    assert_eq!(tips, GitTips::Unknown);
    let scope: ChangesScope = serde_json::from_value(json!({ "type": "staged" })).unwrap();
    assert_eq!(scope, ChangesScope::Unknown);

    let command: ClientMessage = serde_json::from_value(json!({
        "type": "request",
        "id": ID_4,
        "command": { "type": "merge_thread", "thread_id": ID_1 },
    }))
    .unwrap();
    assert_eq!(
        command,
        ClientMessage::Request {
            id: RequestId::from_uuid(uuid(4)),
            command: Command::Unknown,
        }
    );

    let reply: Reply =
        serde_json::from_value(json!({ "type": "checkpoints", "list": [] })).unwrap();
    assert_eq!(reply, Reply::Unknown);

    let client: ClientMessage = serde_json::from_value(json!({ "type": "resize" })).unwrap();
    assert_eq!(client, ClientMessage::Unknown);

    let block: ContentBlock =
        serde_json::from_value(json!({ "type": "audio", "data": "" })).unwrap();
    assert_eq!(block, ContentBlock::Unknown);

    let status: ThreadStatus = serde_json::from_value(json!("sleeping")).unwrap();
    assert_eq!(status, ThreadStatus::Unknown);
    let status: ItemStatus = serde_json::from_value(json!("queued")).unwrap();
    assert_eq!(status, ItemStatus::Unknown);
    golden(EndReason::Updated, json!({ "type": "updated" }));
    let reason: EndReason = serde_json::from_value(json!({ "type": "timed_out" })).unwrap();
    assert_eq!(reason, EndReason::Unknown);
    let code: ErrorCode = serde_json::from_value(json!("rate_limited")).unwrap();
    assert_eq!(code, ErrorCode::Unknown);
    let decision: ApprovalDecision = serde_json::from_value(json!("allow_always")).unwrap();
    assert_eq!(decision, ApprovalDecision::Unknown);
    let outcome: TurnOutcome = serde_json::from_value(json!("refused")).unwrap();
    assert_eq!(outcome, TurnOutcome::Unknown);
    let stream: Stream = serde_json::from_value(json!({ "type": "browser" })).unwrap();
    assert_eq!(stream, Stream::Unknown);
}

#[test]
fn unknown_fields_are_ignored() {
    let message: HostMessage = serde_json::from_value(json!({
        "type": "host_event",
        "added_in_0_2": true,
        "event": {
            "type": "project_added",
            "id": ID_2,
            "name": "kune",
            "root": "C:\\code\\kune",
            "created_at": 1,
            "color": "blue",
        },
    }))
    .unwrap();
    assert_eq!(
        message,
        HostMessage::HostEvent {
            event: HostEvent::ProjectAdded(project()),
        }
    );
}
