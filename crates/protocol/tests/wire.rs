//! A failing golden test means the wire format changed: bump `ProtocolVersion` (major if
//! old peers can't read it) or undo the change.

mod common;

use common::*;
use protocol::*;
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
        repo: None,
    }
}

#[test]
fn golden_client_messages() {
    golden(
        ClientMessage::Hello {
            version: ProtocolVersion::CURRENT,
            device_id: DeviceId::from_uuid(uuid(1)),
            client_name: "MacBook".into(),
            client_version: "0.1.0".into(),
        },
        json!({
            "type": "hello",
            "version": { "major": 0, "minor": 18 },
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
                    },
                    ContentBlock::Attachment(Attachment {
                        kind: AttachmentKind::Image,
                        name: "shot.png".into(),
                        path: "/a/1/shot.png".into(),
                        media_type: "image/png".into(),
                        size: 42,
                    }),
                ],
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
                        "type": "attachment",
                        "kind": "image",
                        "name": "shot.png",
                        "path": "/a/1/shot.png",
                        "media_type": "image/png",
                        "size": 42,
                    },
                ],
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
            command: Command::SearchFiles {
                root: FileRoot::Thread { thread_id: THREAD },
                query: "main".into(),
                include_hidden: false,
            },
        },
        json!({
            "type": "request",
            "id": ID_4,
            "command": {
                "type": "search_files",
                "root": { "type": "thread", "thread_id": ID_1 },
                "query": "main",
                "include_hidden": false,
            },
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
    golden(ClientMessage::Ping, json!({ "type": "ping" }));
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
            "version": { "major": 0, "minor": 18 },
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
                "context": { "used_tokens": 42000, "window_tokens": 200000 },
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
        }
    );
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
fn every_message_round_trips() {
    let request = |command| ClientMessage::Request {
        id: RequestId::from_uuid(uuid(9)),
        command,
    };
    let client = [
        request(Command::CreateProject {
            root: "/code/kune".into(),
            name: None,
        }),
        request(Command::RemoveProject {
            project_id: PROJECT,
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
        }),
        request(Command::SetThreadConfig {
            thread_id: THREAD,
            config: thread().config,
        }),
        request(Command::RenameThread {
            thread_id: THREAD,
            title: "Renamed".into(),
        }),
        request(Command::ArchiveThread {
            thread_id: THREAD,
            archived: true,
        }),
        request(Command::PinThread {
            thread_id: THREAD,
            pinned: true,
        }),
        request(Command::Interrupt { thread_id: THREAD }),
        request(Command::StopThread { thread_id: THREAD }),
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
        request(Command::SendMessage {
            thread_id: THREAD,
            content: vec![
                ContentBlock::Skill {
                    name: "deploy".into(),
                },
                ContentBlock::Text {
                    text: " to staging".into(),
                },
            ],
        }),
        request(Command::ListDirectory {
            root: FileRoot::Project {
                project_id: PROJECT,
            },
            path: "src/bin".into(),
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
        response(Reply::Text {
            text: "Fix the build".into(),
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
        response(Reply::Files {
            files: FileMatches {
                paths: vec!["src/main.rs".into(), ".env.example".into()],
                hidden: vec![false, true],
                truncated: true,
                incomplete: false,
            },
        }),
        response(Reply::Directory {
            entries: vec![
                DirEntry {
                    name: "src".into(),
                    directory: true,
                    hidden: false,
                },
                DirEntry {
                    name: ".gitignore".into(),
                    directory: false,
                    hidden: true,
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
        serde_json::from_value(json!({ "type": "terminal_output", "bytes": "AAEC" })).unwrap();
    assert_eq!(message, HostMessage::Unknown);

    let delta: ThreadDelta =
        serde_json::from_value(json!({ "type": "image_progress", "item_id": ID_1 })).unwrap();
    assert_eq!(delta, ThreadDelta::Unknown);

    let kind: ItemKind = serde_json::from_value(json!({ "type": "plan", "steps": ["a"] })).unwrap();
    assert_eq!(kind, ItemKind::Unknown);

    let tool: ToolKind = serde_json::from_value(json!("browser")).unwrap();
    assert_eq!(tool, ToolKind::Other);

    let command: ClientMessage = serde_json::from_value(json!({
        "type": "request",
        "id": ID_4,
        "command": { "type": "fork_thread", "thread_id": ID_1 },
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
    let reason: EndReason = serde_json::from_value(json!({ "type": "timed_out" })).unwrap();
    assert_eq!(reason, EndReason::Unknown);
    let code: ErrorCode = serde_json::from_value(json!("rate_limited")).unwrap();
    assert_eq!(code, ErrorCode::Unknown);
    let decision: ApprovalDecision = serde_json::from_value(json!("allow_always")).unwrap();
    assert_eq!(decision, ApprovalDecision::Unknown);
    let outcome: TurnOutcome = serde_json::from_value(json!("refused")).unwrap();
    assert_eq!(outcome, TurnOutcome::Unknown);
    let stream: Stream = serde_json::from_value(json!({ "type": "terminal" })).unwrap();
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
