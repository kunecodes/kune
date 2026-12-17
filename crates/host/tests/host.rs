mod common;

use std::path::Path;

use common::*;
use identity::Identity;
use protocol::{
    ClientMessage, Command, DEFAULT_THREAD_TITLE, DeviceId, ErrorCode, FileRoot, HarnessId,
    HostEvent, HostMessage, HostState, ProjectIcon, ProjectId, ProtocolVersion, Reply, RequestId,
    Stream, ThreadId, ThreadState, ThreadStatus,
};

#[tokio::test]
async fn handshake_welcomes_with_host_identity() {
    let (dir, host) = start();
    let identity = Identity::load_or_create_in(dir.path()).unwrap();
    let mut client = Client::raw(&host);
    client.send(hello(ProtocolVersion::CURRENT)).await;
    match client.next().await {
        HostMessage::Welcome {
            version,
            host_id,
            host_name,
            ..
        } => {
            assert_eq!(version, ProtocolVersion::CURRENT);
            assert_eq!(host_id, identity.id());
            assert_eq!(host_name, identity.name());
        }
        other => panic!("expected welcome, got {other:?}"),
    }
    host.shutdown().await;
}

#[tokio::test]
async fn rejects_incompatible_version() {
    let (_dir, host) = start();
    let mut client = Client::raw(&host);
    let version = ProtocolVersion {
        major: ProtocolVersion::CURRENT.major + 1,
        minor: 0,
    };
    client.send(hello(version)).await;
    match client.next().await {
        HostMessage::Rejected { error } => assert_eq!(error.code, ErrorCode::VersionMismatch),
        other => panic!("expected rejected, got {other:?}"),
    }
    assert!(client.recv().await.is_none());
    host.shutdown().await;
}

#[tokio::test]
async fn rejects_messages_before_hello() {
    let (_dir, host) = start();
    let mut client = Client::raw(&host);
    client.send(ClientMessage::Ping).await;
    match client.next().await {
        HostMessage::Rejected { error } => assert_eq!(error.code, ErrorCode::InvalidRequest),
        other => panic!("expected rejected, got {other:?}"),
    }
    assert!(client.recv().await.is_none());
    host.shutdown().await;
}

#[tokio::test]
async fn answers_pings_and_refuses_unknown_requests() {
    let (_dir, host) = start();
    let mut client = Client::connect(&host).await;

    client.send(ClientMessage::Ping).await;
    assert_eq!(client.next().await, HostMessage::Pong);

    let error = client.request(Command::Unknown).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::Unsupported);
    host.shutdown().await;
}

#[tokio::test]
async fn host_stream_starts_with_an_empty_snapshot() {
    let (_dir, host) = start();
    let mut client = Client::connect(&host).await;
    assert_eq!(client.subscribe().await, HostState::default());
    host.shutdown().await;
}

#[tokio::test]
async fn create_project_uses_the_repo_root_and_reaches_every_subscriber() {
    let (_dir, host) = start();
    let repo = git_repo();
    let sub = repo.path().join("crates").join("app");
    std::fs::create_dir_all(&sub).unwrap();
    let mut a = Client::connect(&host).await;
    let mut b = Client::connect(&host).await;
    a.subscribe().await;
    b.subscribe().await;

    let project = a.create_project(&sub).await.unwrap();
    assert!(same_dir(project.root.as_path(), repo.path()));
    let dir_name = repo.path().file_name().unwrap().to_string_lossy();
    assert_eq!(project.name, dir_name);

    let added = HostEvent::ProjectAdded(project.clone());
    assert_eq!(a.event().await, added);
    assert_eq!(b.event().await, added);

    let mut late = Client::connect(&host).await;
    assert_eq!(late.subscribe().await.projects, [project]);
    host.shutdown().await;
}

#[tokio::test]
async fn create_project_takes_a_trimmed_name() {
    let (_dir, host) = start();
    let repo = git_repo();
    let mut client = Client::connect(&host).await;
    let command = Command::CreateProject {
        root: repo.path().into(),
        name: Some("  My app ".into()),
    };
    match client.request(command).await.unwrap() {
        Reply::Project { project } => assert_eq!(project.name, "My app"),
        other => panic!("expected a project, got {other:?}"),
    }
    host.shutdown().await;
}

#[tokio::test]
async fn a_folder_outside_a_repo_is_its_own_root() {
    let (_dir, host) = start();
    let mut client = Client::connect(&host).await;
    let plain = tempfile::tempdir().unwrap();
    let nested = plain.path().join("nested");
    std::fs::create_dir(&nested).unwrap();

    let outer = client.create_project(plain.path()).await.unwrap();
    assert!(same_dir(outer.root.as_path(), plain.path()));
    let inner = client.create_project(&nested).await.unwrap();
    assert!(same_dir(inner.root.as_path(), &nested));
    assert_eq!(inner.name, "nested");

    let error = client.create_project(plain.path()).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidState);
    host.shutdown().await;
}

#[tokio::test]
async fn create_project_refuses_bad_roots() {
    let (_dir, host) = start();
    let mut client = Client::connect(&host).await;

    let missing = tempfile::tempdir().unwrap().path().join("missing");
    let error = client.create_project(&missing).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidRequest);

    let error = client
        .create_project(Path::new("relative"))
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidRequest);

    let repo = git_repo();
    client.create_project(repo.path()).await.unwrap();
    let nested = repo.path().join("src");
    std::fs::create_dir(&nested).unwrap();
    let error = client.create_project(&nested).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidState);
    host.shutdown().await;
}

#[tokio::test]
async fn remove_project() {
    let (_dir, host) = start();
    let repo = git_repo();
    let mut client = Client::connect(&host).await;
    client.subscribe().await;
    let project = client.create_project(repo.path()).await.unwrap();
    client.event().await;

    let remove = |project_id| Command::RemoveProject { project_id };
    assert_eq!(client.request(remove(project.id)).await, Ok(Reply::Ok));
    assert_eq!(
        client.event().await,
        HostEvent::ProjectRemoved {
            project_id: project.id
        }
    );

    let error = client.request(remove(project.id)).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::NotFound);
    let error = client
        .request(remove(ProjectId::generate()))
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::NotFound);
    assert!(client.subscribe().await.projects.is_empty());
    host.shutdown().await;
}

#[tokio::test]
async fn unsubscribing_stops_host_events() {
    let (_dir, host) = start();
    let repo = git_repo();
    let mut client = Client::connect(&host).await;
    client.subscribe().await;
    client
        .send(ClientMessage::Unsubscribe {
            stream: Stream::Host,
        })
        .await;
    client.create_project(repo.path()).await.unwrap();
    client.send(ClientMessage::Ping).await;
    assert_eq!(client.next().await, HostMessage::Pong);
    host.shutdown().await;
}

#[tokio::test]
async fn projects_and_threads_survive_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let repo = git_repo();
    let host = start_in(dir.path());
    let mut client = Client::connect(&host).await;
    let project = client.create_project(repo.path()).await.unwrap();
    let thread = client.create_thread(project.id, None).await.unwrap();
    let thread = client.archive_thread(thread.id, true).await.unwrap();
    host.shutdown().await;
    drop(host);

    let host = start_in(dir.path());
    let mut client = Client::connect(&host).await;
    let state = client.subscribe().await;
    assert_eq!(state.projects, [project]);
    assert_eq!(state.threads, [thread]);
    host.shutdown().await;
}

#[tokio::test]
async fn create_thread() {
    let (_dir, host) = start();
    let mut client = Client::connect(&host).await;
    let mut other = Client::connect(&host).await;
    let (_root, project) = project_in_plain_dir(&mut client).await;
    client.subscribe().await;
    other.subscribe().await;

    let thread = client.create_thread(project.id, None).await.unwrap();
    assert_eq!(thread.project_id, project.id);
    assert_eq!(thread.title, DEFAULT_THREAD_TITLE);
    assert_eq!(thread.harness, HarnessId::CLAUDE_CODE);
    assert_eq!(thread.worktree, None);
    assert_eq!(thread.status, ThreadStatus::Idle);
    assert!(!thread.archived);
    assert_eq!(thread.created_at, thread.updated_at);
    let created = HostEvent::ThreadCreated(thread.clone());
    assert_eq!(client.event().await, created);
    assert_eq!(other.event().await, created);

    let titled = client
        .create_thread(project.id, Some("  Fix the tests "))
        .await
        .unwrap();
    assert_eq!(titled.title, "Fix the tests");
    let blank = client.create_thread(project.id, Some("   ")).await.unwrap();
    assert_eq!(blank.title, DEFAULT_THREAD_TITLE);

    let mut late = Client::connect(&host).await;
    assert_eq!(late.subscribe().await.threads, [thread, titled, blank]);
    host.shutdown().await;
}

#[tokio::test]
async fn a_thread_stream_starts_with_an_empty_snapshot() {
    let (_dir, host) = start();
    let mut client = Client::connect(&host).await;
    let (_root, project) = project_in_plain_dir(&mut client).await;
    let thread = client.create_thread(project.id, None).await.unwrap();

    for thread_id in [ThreadId::generate(), thread.id] {
        client
            .send(ClientMessage::Subscribe {
                stream: Stream::Thread { thread_id },
                since: None,
            })
            .await;
    }
    assert_eq!(
        client.next().await,
        HostMessage::ThreadSnapshot {
            thread_id: thread.id,
            state: ThreadState::new(thread.id),
        }
    );
    host.shutdown().await;
}

#[tokio::test]
async fn create_thread_refusals() {
    let (_dir, host) = start();
    let mut client = Client::connect(&host).await;
    let (_root, project) = project_in_plain_dir(&mut client).await;

    let error = client
        .create_thread(ProjectId::generate(), None)
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::NotFound);

    let worktree = Command::CreateThread {
        project_id: project.id,
        harness: HarnessId::CLAUDE_CODE,
        title: None,
        worktree: true,
        config: Default::default(),
    };
    let error = client.thread_request(worktree).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::Unsupported);
    assert!(client.subscribe().await.threads.is_empty());
    host.shutdown().await;
}

#[tokio::test]
async fn rename_thread() {
    let (_dir, host) = start();
    let mut client = Client::connect(&host).await;
    let (_root, project) = project_in_plain_dir(&mut client).await;
    let thread = client.create_thread(project.id, None).await.unwrap();
    client.subscribe().await;

    let renamed = client.rename_thread(thread.id, "  Better ").await.unwrap();
    assert_eq!(renamed.title, "Better");
    assert_eq!(renamed.created_at, thread.created_at);
    assert!(renamed.updated_at >= thread.updated_at);
    assert_eq!(
        client.event().await,
        HostEvent::ThreadUpdated(renamed.clone())
    );

    let same = client.rename_thread(thread.id, "Better").await.unwrap();
    assert_eq!(same, renamed);
    let error = client.rename_thread(thread.id, "  ").await.unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidRequest);
    let error = client
        .rename_thread(ThreadId::generate(), "x")
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::NotFound);

    // Neither the no-op nor the refusals sent anything: the next event is this one.
    let last = client.rename_thread(thread.id, "Last").await.unwrap();
    assert_eq!(client.event().await, HostEvent::ThreadUpdated(last));
    host.shutdown().await;
}

#[tokio::test]
async fn archive_thread() {
    let (_dir, host) = start();
    let mut client = Client::connect(&host).await;
    let (_root, project) = project_in_plain_dir(&mut client).await;
    let thread = client.create_thread(project.id, None).await.unwrap();
    client.subscribe().await;

    let archived = client.archive_thread(thread.id, true).await.unwrap();
    assert!(archived.archived);
    assert_eq!(
        client.event().await,
        HostEvent::ThreadUpdated(archived.clone())
    );
    assert_eq!(client.archive_thread(thread.id, true).await, Ok(archived));
    let error = client
        .archive_thread(ThreadId::generate(), true)
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::NotFound);

    let restored = client.archive_thread(thread.id, false).await.unwrap();
    assert!(!restored.archived);
    assert_eq!(client.event().await, HostEvent::ThreadUpdated(restored));
    host.shutdown().await;
}

#[tokio::test]
async fn pin_thread() {
    let (_dir, host) = start();
    let mut client = Client::connect(&host).await;
    let (_root, project) = project_in_plain_dir(&mut client).await;
    let thread = client.create_thread(project.id, None).await.unwrap();
    client.subscribe().await;

    let pinned = client.pin_thread(thread.id, true).await.unwrap();
    assert!(pinned.pinned_at.is_some());
    assert_eq!(pinned.updated_at, thread.updated_at);
    assert_eq!(
        client.event().await,
        HostEvent::ThreadUpdated(pinned.clone())
    );
    assert_eq!(client.pin_thread(thread.id, true).await, Ok(pinned));

    let unpinned = client.pin_thread(thread.id, false).await.unwrap();
    assert_eq!(unpinned.pinned_at, None);
    assert_eq!(client.event().await, HostEvent::ThreadUpdated(unpinned));
    host.shutdown().await;
}

#[tokio::test]
async fn removing_a_project_removes_its_threads() {
    let dir = tempfile::tempdir().unwrap();
    let host = start_in(dir.path());
    let mut client = Client::connect(&host).await;
    let (_a_root, a) = project_in_plain_dir(&mut client).await;
    let (_b_root, b) = project_in_plain_dir(&mut client).await;
    let gone = client.create_thread(a.id, None).await.unwrap();
    let kept = client.create_thread(b.id, None).await.unwrap();

    let remove = Command::RemoveProject { project_id: a.id };
    assert_eq!(client.request(remove).await, Ok(Reply::Ok));
    assert_eq!(
        client.subscribe().await.threads,
        std::slice::from_ref(&kept)
    );
    let error = client.rename_thread(gone.id, "x").await.unwrap_err();
    assert_eq!(error.code, ErrorCode::NotFound);
    host.shutdown().await;
    drop(host);

    let host = start_in(dir.path());
    let mut client = Client::connect(&host).await;
    assert_eq!(client.subscribe().await.threads, [kept]);
    host.shutdown().await;
}

#[tokio::test]
async fn project_icons() {
    let (_dir, host) = start();
    let mut client = Client::connect(&host).await;
    let (root, project) = project_in_plain_dir(&mut client).await;
    let get = |project_id| Command::GetProjectIcon { project_id };
    assert_eq!(
        client.request(get(project.id)).await,
        Ok(Reply::ProjectIcon { icon: None })
    );

    std::fs::create_dir(root.path().join("public")).unwrap();
    std::fs::write(root.path().join("public/favicon.svg"), "<svg/>").unwrap();
    assert_eq!(
        client.request(get(project.id)).await,
        Ok(Reply::ProjectIcon {
            icon: Some(ProjectIcon {
                media_type: "image/svg+xml".into(),
                data: "PHN2Zy8+".into(),
            }),
        })
    );

    let error = client
        .request(get(ProjectId::generate()))
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::NotFound);
    host.shutdown().await;
}

#[tokio::test]
async fn shutdown_closes_connections() {
    let (_dir, host) = start();
    let mut client = Client::connect(&host).await;
    host.shutdown().await;
    assert!(client.recv().await.is_none());
    assert!(Client::raw(&host).recv().await.is_none());
}

#[tokio::test]
async fn searches_and_lists_a_projects_files() {
    let (_dir, host) = start();
    let mut client = Client::connect(&host).await;
    let (root, project) = project_in_plain_dir(&mut client).await;
    std::fs::create_dir(root.path().join("src")).unwrap();
    std::fs::write(root.path().join("src/main.rs"), "").unwrap();
    std::fs::write(root.path().join(".env"), "").unwrap();
    std::fs::write(root.path().join("README.md"), "").unwrap();
    let files = FileRoot::Project {
        project_id: project.id,
    };

    let search = |query: &str, include_hidden| Command::SearchFiles {
        root: files,
        query: query.into(),
        include_hidden,
    };
    match client.request(search("main", false)).await.unwrap() {
        Reply::Files { files } => assert_eq!(files.paths, ["src/main.rs"]),
        other => panic!("expected files, got {other:?}"),
    }
    match client.request(search("", true)).await.unwrap() {
        Reply::Files { files } => assert_eq!(files.paths.len(), 3),
        other => panic!("expected files, got {other:?}"),
    }

    let list = |path: &str| Command::ListDirectory {
        root: files,
        path: path.into(),
    };
    match client.request(list("")).await.unwrap() {
        Reply::Directory { entries } => {
            let names: Vec<_> = entries
                .iter()
                .map(|e| (e.name.as_str(), e.directory))
                .collect();
            assert_eq!(
                names,
                [("src", true), (".env", false), ("README.md", false)]
            );
            assert!(entries[1].hidden);
        }
        other => panic!("expected a directory, got {other:?}"),
    }
    match client.request(list("src")).await.unwrap() {
        Reply::Directory { entries } => assert_eq!(entries[0].name, "main.rs"),
        other => panic!("expected a directory, got {other:?}"),
    }
    let error = client.request(list("../..")).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidRequest);
    let error = client.request(list("missing")).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::NotFound);
    let missing = FileRoot::Project {
        project_id: ProjectId::generate(),
    };
    let error = (client.request(Command::ListDirectory {
        root: missing,
        path: String::new(),
    }))
    .await
    .unwrap_err();
    assert_eq!(error.code, ErrorCode::NotFound);
    host.shutdown().await;
}

#[tokio::test]
async fn a_request_sent_again_runs_once() {
    let (_dir, host) = start();
    let mut client = Client::connect(&host).await;
    let (_root, project) = project_in_plain_dir(&mut client).await;
    let id = RequestId::generate();
    let command = Command::CreateThread {
        project_id: project.id,
        harness: HarnessId::new("fake"),
        title: Some("Once".into()),
        worktree: false,
        config: Default::default(),
    };
    let device_id = DeviceId::generate();
    let mut replies = Vec::new();
    // The second copy goes on a new connection from the same device, as after a reconnect.
    for _ in 0..2 {
        let mut client = Client::raw(&host);
        client
            .send(ClientMessage::Hello {
                version: ProtocolVersion::CURRENT,
                device_id,
                client_name: "test".into(),
                client_version: "0.0.0".into(),
            })
            .await;
        assert!(matches!(client.next().await, HostMessage::Welcome { .. }));
        client
            .send(ClientMessage::Request {
                id,
                command: command.clone(),
            })
            .await;
        loop {
            if let HostMessage::Response { id: got, result } = client.next().await
                && got == id
            {
                replies.push(result);
                break;
            }
        }
    }
    assert_eq!(replies[0], replies[1]);
    let state = client.subscribe().await;
    assert_eq!(state.threads.len(), 1);
    host.shutdown().await;
}
