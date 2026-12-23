mod common;

use std::path::Path;

use common::*;
use identity::Identity;
use protocol::{
    ClientMessage, Command, DEFAULT_THREAD_TITLE, DirEntry, ErrorCode, FileMatch, FileRoot,
    GitChange, GitStatus, GitTips, GitUpstream, HarnessId, Hidden, HostEvent, HostMessage,
    HostPath, HostState, Project, ProjectIcon, ProjectId, ProtocolVersion, Reply, Stream, ThreadId,
    ThreadState, ThreadStatus, Timestamp,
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
        thread_id: None,
        worktree_options: None,
    };
    let error = client.thread_request(worktree).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidState, "not a repository");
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
async fn mark_mute_and_hide_a_thread() {
    let (_dir, host) = start();
    let mut client = Client::connect(&host).await;
    let (_root, project) = project_in_plain_dir(&mut client).await;
    let thread = client.create_thread(project.id, None).await.unwrap();
    let thread_id = thread.id;
    assert!(!thread.unread && !thread.muted && thread.hidden.is_none());

    let hidden = Some(Hidden::Until { at: Timestamp(5) });
    let commands = [
        Command::MarkThread {
            thread_id,
            unread: true,
        },
        Command::MuteThread {
            thread_id,
            muted: true,
        },
        Command::HideThread { thread_id, hidden },
    ];
    let mut changed = thread.clone();
    for command in commands {
        changed = client.thread_request(command).await.unwrap();
    }
    assert!(changed.unread && changed.muted);
    assert_eq!(changed.hidden, hidden);
    assert!(changed.is_hidden(Timestamp(4)) && !changed.is_hidden(Timestamp(5)));
    assert_eq!(changed.updated_at, thread.updated_at);

    let unknown = Command::HideThread {
        thread_id,
        hidden: Some(Hidden::Unknown),
    };
    let error = client.thread_request(unknown).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::Unsupported);
    let show = Command::HideThread {
        thread_id,
        hidden: None,
    };
    assert_eq!(client.thread_request(show).await.unwrap().hidden, None);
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
async fn a_hidden_project_comes_back_with_its_threads() {
    let dir = tempfile::tempdir().unwrap();
    let host = start_in(dir.path());
    let mut client = Client::connect(&host).await;
    let (root, project) = project_in_plain_dir(&mut client).await;
    let thread = client.create_thread(project.id, None).await.unwrap();
    let hide = |project_id| Command::HideProject { project_id };

    client.subscribe().await;
    client.ok(hide(project.id)).await.unwrap();
    let project_id = project.id;
    assert_eq!(
        client.event().await,
        HostEvent::ProjectRemoved { project_id }
    );
    let error = client.ok(hide(project.id)).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::NotFound);
    let error = client.rename_thread(thread.id, "x").await.unwrap_err();
    assert_eq!(error.code, ErrorCode::NotFound);
    host.shutdown().await;
    drop(host);

    let host = start_in(dir.path());
    let mut client = Client::connect(&host).await;
    let state = client.subscribe().await;
    assert!(state.projects.is_empty() && state.threads.is_empty());
    let back = client.create_project(root.path()).await.unwrap();
    assert_eq!(back, project);
    assert_eq!(client.event().await, HostEvent::ProjectAdded(back));
    assert_eq!(client.event().await, HostEvent::ThreadCreated(thread));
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
async fn a_chosen_project_icon_replaces_the_found_one() {
    let dir = tempfile::tempdir().unwrap();
    let host = start_in(dir.path());
    let mut client = Client::connect(&host).await;
    let (root, project) = project_in_plain_dir(&mut client).await;
    std::fs::write(root.path().join("favicon.svg"), "<svg/>").unwrap();
    client.subscribe().await;
    let project_id = project.id;
    let get = Command::GetProjectIcon { project_id };
    let set = |icon| Command::SetProjectIcon { project_id, icon };
    let png = ProjectIcon {
        media_type: "image/png".into(),
        data: "iVBORw0KGgo=".into(),
    };

    let changed = Project {
        custom_icon: true,
        ..project.clone()
    };
    // The second time too, or clients would keep showing the first icon.
    for _ in 0..2 {
        assert_eq!(
            client.request(set(Some(png.clone()))).await,
            Ok(Reply::Project {
                project: changed.clone()
            })
        );
        assert_eq!(
            client.event().await,
            HostEvent::ProjectUpdated(changed.clone())
        );
    }
    for (media_type, data) in [("image/svg+xml", "PHN2Zy8+"), ("image/png", "PHN2Zy8+")] {
        let broken = ProjectIcon {
            media_type: media_type.into(),
            data: data.into(),
        };
        let error = client.request(set(Some(broken))).await.unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidRequest);
    }
    host.shutdown().await;
    drop(host);

    let host = start_in(dir.path());
    let mut client = Client::connect(&host).await;
    assert_eq!(client.subscribe().await.projects, [changed]);
    assert_eq!(
        client.request(get.clone()).await,
        Ok(Reply::ProjectIcon { icon: Some(png) })
    );
    assert_eq!(
        client.request(set(None)).await,
        Ok(Reply::Project { project })
    );
    match client.request(get).await {
        Ok(Reply::ProjectIcon { icon: Some(icon) }) => assert_eq!(icon.data, "PHN2Zy8+"),
        other => panic!("expected the found icon, got {other:?}"),
    }
    host.shutdown().await;
}

#[tokio::test]
async fn renaming_a_project() {
    let (_dir, host) = start();
    let mut client = Client::connect(&host).await;
    let (_root, project) = project_in_plain_dir(&mut client).await;
    client.subscribe().await;
    let rename = |project_id, name: &str| Command::RenameProject {
        project_id,
        name: name.into(),
    };

    let renamed = Project {
        name: "My app".into(),
        ..project.clone()
    };
    for (name, expected) in [("  My app ", renamed), (" ", project.clone())] {
        assert_eq!(
            client.request(rename(project.id, name)).await,
            Ok(Reply::Project {
                project: expected.clone()
            })
        );
        assert_eq!(client.event().await, HostEvent::ProjectUpdated(expected));
    }
    let error = (client.request(rename(ProjectId::generate(), "x")).await).unwrap_err();
    assert_eq!(error.code, ErrorCode::NotFound);
    host.shutdown().await;
}

#[tokio::test]
async fn browsing_folders_lists_visible_ones_sorted() {
    let (_dir, host) = start();
    let mut client = Client::connect(&host).await;
    let root = tempfile::tempdir().unwrap();
    for name in ["beta", "Alpha", ".hidden"] {
        std::fs::create_dir(root.path().join(name)).unwrap();
    }
    std::fs::write(root.path().join("file.txt"), "").unwrap();
    let browse = |path: &Path| Command::BrowseFolders {
        path: Some(HostPath::from(path)),
    };

    assert_eq!(
        client.request(browse(root.path())).await,
        Ok(Reply::Folders {
            path: HostPath::from(root.path()),
            parent: root.path().parent().map(HostPath::from),
            folders: vec!["Alpha".into(), "beta".into()],
            roots: if cfg!(windows) {
                (b'A'..=b'Z')
                    .map(|letter| format!("{}:\\", letter as char))
                    .filter(|root| Path::new(root).exists())
                    .map(HostPath::from)
                    .collect()
            } else {
                vec![HostPath::from("/".to_owned())]
            },
        })
    );
    let missing = client
        .request(browse(&root.path().join("missing")))
        .await
        .unwrap_err();
    assert_eq!(missing.code, ErrorCode::NotFound);
    let relative = client
        .request(browse(Path::new("relative")))
        .await
        .unwrap_err();
    assert_eq!(relative.code, ErrorCode::InvalidRequest);
    let home = client.request(Command::BrowseFolders { path: None }).await;
    assert!(matches!(home, Ok(Reply::Folders { .. })), "{home:?}");
    host.shutdown().await;
}

#[tokio::test]
async fn file_commands_work_inside_the_project_only() {
    let (_dir, host) = start();
    let mut client = Client::connect(&host).await;
    let folder = tempfile::tempdir().unwrap();
    let project = client.create_project(folder.path()).await.unwrap();
    let root = FileRoot {
        project_id: project.id,
        thread_id: None,
    };
    let create = |path: &str, directory| Command::CreateEntry {
        root,
        path: path.into(),
        directory,
    };
    let list = |path: &str| Command::ListDirectory {
        root,
        path: path.into(),
    };
    let rename = |path: &str, name: &str| Command::RenameEntry {
        root,
        path: path.into(),
        name: name.into(),
    };
    let entry = |name: &str, directory, hidden| DirEntry {
        name: name.into(),
        directory,
        hidden,
    };

    client.ok(create("src/lib.rs", false)).await.unwrap();
    client.ok(create("src/other.rs", false)).await.unwrap();
    client.ok(create(".env", false)).await.unwrap();
    client.ok(create("docs", true)).await.unwrap();
    std::fs::create_dir(folder.path().join(".git")).unwrap();
    let exists = client.ok(create("src/lib.rs", false)).await.unwrap_err();
    assert_eq!(exists.code, ErrorCode::InvalidState);
    assert_eq!(
        client.request(list("")).await,
        Ok(Reply::Entries {
            entries: vec![
                entry("docs", true, false),
                entry("src", true, false),
                entry(".env", false, true),
            ]
        })
    );

    client.ok(rename("src/lib.rs", "main.rs")).await.unwrap();
    let taken = client
        .ok(rename("src/main.rs", "other.rs"))
        .await
        .unwrap_err();
    assert_eq!(taken.code, ErrorCode::InvalidState);
    client.ok(rename("src/other.rs", "Other.rs")).await.unwrap();
    assert_eq!(
        client.request(list("src")).await,
        Ok(Reply::Entries {
            entries: vec![
                entry("main.rs", false, false),
                entry("Other.rs", false, false),
            ]
        })
    );
    assert_eq!(
        client
            .request(Command::SearchFiles {
                root,
                query: "MAIN".into(),
                show_hidden: false,
            })
            .await,
        Ok(Reply::FileMatches {
            matches: vec![FileMatch {
                path: "src/main.rs".into(),
                hidden: false,
            }],
            truncated: false,
            incomplete: false,
        })
    );

    for command in [
        list(".."),
        list("src/../.."),
        create("../outside", false),
        rename("src/main.rs", "../main.rs"),
        rename("", "renamed"),
        Command::TrashEntry {
            root,
            path: String::new(),
        },
    ] {
        let error = client.request(command.clone()).await.unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidRequest, "{command:?}");
    }
    let missing = client
        .ok(Command::TrashEntry {
            root,
            path: "missing".into(),
        })
        .await
        .unwrap_err();
    assert_eq!(missing.code, ErrorCode::NotFound);
    let elsewhere = FileRoot {
        project_id: ProjectId::generate(),
        thread_id: None,
    };
    let unknown = client
        .request(Command::ListDirectory {
            root: elsewhere,
            path: String::new(),
        })
        .await
        .unwrap_err();
    assert_eq!(unknown.code, ErrorCode::NotFound);
    host.shutdown().await;
}

#[tokio::test]
async fn files_are_read_as_text() {
    let (_dir, host) = start();
    let mut client = Client::connect(&host).await;
    let folder = tempfile::tempdir().unwrap();
    let project = client.create_project(folder.path()).await.unwrap();
    let root = FileRoot {
        project_id: project.id,
        thread_id: None,
    };
    let read = |path: &str| Command::ReadFile {
        root,
        path: path.into(),
    };
    std::fs::create_dir(folder.path().join("src")).unwrap();
    std::fs::write(folder.path().join("src/lib.rs"), "fn a() {}\n").unwrap();
    std::fs::write(folder.path().join("data.bin"), [0, 1, 2]).unwrap();
    let large = protocol::MAX_FILE_TEXT + 1;
    let file = std::fs::File::create(folder.path().join("large.txt")).unwrap();
    file.set_len(large).unwrap();
    for (path, size, text) in [
        ("src/lib.rs", 10, Some("fn a() {}\n")),
        ("data.bin", 3, None),
        ("large.txt", large, None),
    ] {
        let text = text.map(str::to_owned);
        let reply = client.request(read(path)).await;
        let Ok(Reply::File { version, .. }) = &reply else {
            panic!("{reply:?}");
        };
        assert_eq!(version.is_some(), text.is_some());
        assert_eq!(
            reply,
            Ok(Reply::File {
                size,
                // The one part that isn't in the table.
                version: version.clone(),
                text
            }),
            "{path}"
        );
    }
    for (path, code) in [
        ("src", ErrorCode::InvalidRequest),
        ("../secret", ErrorCode::InvalidRequest),
        ("missing.rs", ErrorCode::NotFound),
    ] {
        let error = client.request(read(path)).await.unwrap_err();
        assert_eq!(error.code, code, "{path}");
    }
    host.shutdown().await;
}

#[tokio::test]
async fn files_are_written_over_the_version_they_were_read_with() {
    let (_dir, host) = start();
    let mut client = Client::connect(&host).await;
    let folder = tempfile::tempdir().unwrap();
    let project = client.create_project(folder.path()).await.unwrap();
    let root = FileRoot {
        project_id: project.id,
        thread_id: None,
    };
    let write = |path: &str, text: &str, version: Option<&String>| Command::WriteFile {
        root,
        path: path.into(),
        text: text.into(),
        version: version.cloned(),
    };
    let written = |reply| match reply {
        Ok(Reply::Written { version }) => version,
        reply => panic!("{reply:?}"),
    };
    let on_disk = || std::fs::read_to_string(folder.path().join("new/a.rs")).unwrap();

    let first = written(client.request(write("new/a.rs", "1\n", None)).await).unwrap();
    assert_eq!(on_disk(), "1\n");
    // It's there by now.
    assert_eq!(
        written(client.request(write("new/a.rs", "2", None)).await),
        None
    );
    let second = write("new/a.rs", "22\n", Some(&first));
    let second = written(client.request(second).await).unwrap();
    assert_eq!(on_disk(), "22\n");
    // Someone else's change stays.
    let old = write("new/a.rs", "3\n", Some(&first));
    assert_eq!(written(client.request(old).await), None);
    assert_eq!(on_disk(), "22\n");
    let third = write("new/a.rs", "", Some(&second));
    assert!(written(client.request(third).await).is_some());
    assert_eq!(on_disk(), "");

    let large = "x".repeat(protocol::MAX_FILE_TEXT as usize + 1);
    for (path, text, version, code) in [
        ("new/a.rs", large.as_str(), Some(&second), None),
        ("../out.rs", "", None, Some(ErrorCode::InvalidRequest)),
        ("gone.rs", "", Some(&first), Some(ErrorCode::NotFound)),
    ] {
        let reply = client.request(write(path, text, version)).await;
        match code {
            Some(code) => assert_eq!(reply.unwrap_err().code, code, "{path}"),
            None => assert_eq!(written(reply), None),
        }
    }
    let large = client.request(write("large.txt", &large, None)).await;
    assert_eq!(large.unwrap_err().code, ErrorCode::InvalidRequest);
    assert!(!folder.path().join("large.txt").exists());
    host.shutdown().await;
}

#[tokio::test]
async fn paths_in_a_text_lead_to_files_that_are_there() {
    let (_dir, host) = start();
    let mut client = Client::connect(&host).await;
    let folder = tempfile::tempdir().unwrap();
    let project = client.create_project(folder.path()).await.unwrap();
    for path in [
        "Cargo.toml",
        "a/Cargo.toml",
        "a/src/view.rs",
        "a/src/lib.rs",
        "b/src/lib.rs",
    ] {
        let path = folder.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "").unwrap();
    }
    let asked = [
        ("a/src/view.rs", Some("a/src/view.rs")),
        // The one from the root wins, others need to be the only one.
        ("Cargo.toml", Some("Cargo.toml")),
        ("view.rs", Some("a/src/view.rs")),
        ("src/view.rs", Some("a/src/view.rs")),
        ("lib.rs", None),
        ("src/lib.rs", None),
        ("a/src", None),
        ("gone.rs", None),
        ("../view.rs", None),
        ("", None),
    ];
    let find = Command::FindFiles {
        root: FileRoot {
            project_id: project.id,
            thread_id: None,
        },
        paths: asked.iter().map(|(path, _)| (*path).to_owned()).collect(),
    };
    let paths = asked
        .iter()
        .map(|(_, found)| found.map(str::to_owned))
        .collect();
    assert_eq!(client.request(find).await, Ok(Reply::FilesFound { paths }));
    host.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn file_commands_refuse_links_that_lead_outside() {
    let (_dir, host) = start();
    let mut client = Client::connect(&host).await;
    let folder = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), folder.path().join("out")).unwrap();
    let project = client.create_project(folder.path()).await.unwrap();
    let root = FileRoot {
        project_id: project.id,
        thread_id: None,
    };
    let listed = client
        .request(Command::ListDirectory {
            root,
            path: "out".into(),
        })
        .await
        .unwrap_err();
    assert_eq!(listed.code, ErrorCode::Forbidden);
    let created = client
        .ok(Command::CreateEntry {
            root,
            path: "out/file".into(),
            directory: false,
        })
        .await
        .unwrap_err();
    assert_eq!(created.code, ErrorCode::Forbidden);
    assert!(!outside.path().join("file").exists());
    host.shutdown().await;
}

#[tokio::test]
async fn watching_files_reports_changes() {
    let (_dir, host) = start();
    let mut client = Client::connect(&host).await;
    let folder = tempfile::tempdir().unwrap();
    let project = client.create_project(folder.path()).await.unwrap();
    let root = FileRoot {
        project_id: project.id,
        thread_id: None,
    };
    client
        .send(ClientMessage::Subscribe {
            stream: Stream::Files { root },
            since: None,
        })
        .await;
    // Handled after the subscription, so the watch is on by the time it answers.
    client
        .request(Command::ListDirectory {
            root,
            path: String::new(),
        })
        .await
        .unwrap();
    std::fs::write(folder.path().join("new.txt"), "").unwrap();
    loop {
        if let HostMessage::FilesChanged {
            root: got, paths, ..
        } = client.next().await
            && got == root
            && paths.iter().any(|path| path == "new.txt")
        {
            break;
        }
    }
    // Reading a file is enough to hear when only what's in it changes.
    std::fs::create_dir(folder.path().join("src")).unwrap();
    std::fs::write(folder.path().join("src/lib.rs"), "1").unwrap();
    client
        .request(Command::ReadFile {
            root,
            path: "src/lib.rs".into(),
        })
        .await
        .unwrap();
    // Past the reports about it being made.
    let quiet = std::time::Duration::from_millis(500);
    while tokio::time::timeout(quiet, client.next()).await.is_ok() {}
    std::fs::write(folder.path().join("src/lib.rs"), "2").unwrap();
    loop {
        if let HostMessage::FilesChanged { paths, .. } = client.next().await
            && paths.iter().any(|path| path == "src/lib.rs")
        {
            break;
        }
    }
    host.shutdown().await;
}

fn git(dir: &std::path::Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(args)
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(status.success(), "{args:?}");
}

#[tokio::test]
async fn a_commit_changes_what_files_are_compared_with() {
    let (_dir, host) = start();
    let mut client = Client::connect(&host).await;
    let folder = tempfile::tempdir().unwrap();
    git(folder.path(), &["init", "-q", "-b", "main"]);
    git(folder.path(), &["config", "core.autocrlf", "false"]);
    let nested = folder.path().join("nested");
    std::fs::create_dir(&nested).unwrap();
    git(&nested, &["init", "-q", "-b", "main"]);
    std::fs::write(nested.join("b.txt"), "b").unwrap();
    git(&nested, &["add", "."]);
    git(&nested, &["commit", "-q", "-m", "b"]);
    std::fs::write(folder.path().join("a.txt"), "one\n").unwrap();
    std::fs::write(folder.path().join("a.bin"), [0, 1]).unwrap();
    git(folder.path(), &["add", "a.txt", "a.bin"]);
    git(folder.path(), &["commit", "-q", "-m", "one"]);
    let project = client.create_project(folder.path()).await.unwrap();
    let root = FileRoot {
        project_id: project.id,
        thread_id: None,
    };
    let read = |path: &str| Command::ReadCommitted {
        root,
        path: path.into(),
    };
    client
        .send(ClientMessage::Subscribe {
            stream: Stream::Git { root },
            since: None,
        })
        .await;
    assert_eq!(
        next_branch(&mut client, root).await.as_deref(),
        Some("main")
    );
    std::fs::write(folder.path().join("a.txt"), "two\n").unwrap();
    std::fs::write(folder.path().join("new.txt"), "new\n").unwrap();
    for (path, text) in [
        ("a.txt", Some("one\n")),
        ("nested/b.txt", Some("b")),
        ("new.txt", None),
        ("a.bin", None),
    ] {
        let text = text.map(str::to_owned);
        let reply = client.request(read(path)).await;
        assert_eq!(reply, Ok(Reply::Committed { text }), "{path}");
    }
    let outside = client.request(read("../a.txt")).await.unwrap_err();
    assert_eq!(outside.code, ErrorCode::InvalidRequest);

    // The branch is the same, and so is the file that says so.
    git(folder.path(), &["commit", "-q", "-a", "-m", "two"]);
    let within = std::time::Duration::from_secs(10);
    let told = tokio::time::timeout(within, next_branch(&mut client, root)).await;
    assert_eq!(told.unwrap().as_deref(), Some("main"));
    let text = Some("two\n".to_owned());
    let reply = client.request(read("a.txt")).await;
    assert_eq!(reply, Ok(Reply::Committed { text }));
    host.shutdown().await;
}

#[tokio::test]
async fn changes_are_listed_from_the_roots_folder() {
    let (_dir, host) = start();
    let mut client = Client::connect(&host).await;
    let repository = tempfile::tempdir().unwrap();
    let folder = repository.path().join("app");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("a.txt"), "one").unwrap();
    std::fs::write(folder.join("b.txt"), "one").unwrap();
    let project = client.create_project(&folder).await.unwrap();
    let root = FileRoot {
        project_id: project.id,
        thread_id: None,
    };
    let list = Command::ListChanges { root };
    let nothing = Ok(Reply::Changes {
        changes: Vec::new(),
    });
    assert_eq!(client.request(list.clone()).await, nothing);

    git(repository.path(), &["init", "-q", "-b", "main"]);
    git(repository.path(), &["add", "."]);
    git(repository.path(), &["commit", "-q", "-m", "one"]);
    assert_eq!(client.request(list.clone()).await, nothing);
    std::fs::write(folder.join("a.txt"), "two!").unwrap();
    std::fs::remove_file(folder.join("b.txt")).unwrap();
    std::fs::create_dir(folder.join("src")).unwrap();
    std::fs::write(folder.join("src/c.txt"), "new").unwrap();
    std::fs::write(repository.path().join("outside.txt"), "new").unwrap();
    let changes = [
        ("a.txt", GitStatus::Modified),
        ("b.txt", GitStatus::Deleted),
        ("src/c.txt", GitStatus::New),
    ]
    .map(|(path, status)| GitChange {
        path: path.into(),
        status,
    })
    .into();
    assert_eq!(client.request(list).await, Ok(Reply::Changes { changes }));
    host.shutdown().await;
}

#[tokio::test]
async fn a_repositorys_history_is_read_from_a_folder_in_it() {
    let (_dir, host) = start();
    let mut client = Client::connect(&host).await;
    let repository = tempfile::tempdir().unwrap();
    let folder = repository.path().join("app");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("a.txt"), "one\n").unwrap();
    let project = client.create_project(&folder).await.unwrap();
    let root = FileRoot {
        project_id: project.id,
        thread_id: None,
    };
    let get = Command::GetRepository { root };
    let outside = Reply::Repository { repository: None };
    assert_eq!(client.request(get.clone()).await, Ok(outside));

    git(repository.path(), &["init", "-q", "-b", "main"]);
    git(repository.path(), &["config", "core.autocrlf", "false"]);
    let list = |query: Option<&str>, skip, limit| Command::ListCommits {
        root,
        tips: GitTips::Head,
        query: query.map(str::to_owned),
        skip,
        limit,
    };
    let none = Reply::Commits {
        commits: Vec::new(),
        more: false,
    };
    assert_eq!(client.request(list(None, 0, 9)).await, Ok(none));
    git(repository.path(), &["add", "."]);
    git(repository.path(), &["commit", "-q", "-m", "first"]);
    std::fs::write(folder.join("a.txt"), "two\n").unwrap();
    std::fs::write(folder.join("a.bin"), [0, 1]).unwrap();
    git(repository.path(), &["add", "."]);
    git(
        repository.path(),
        &["commit", "-q", "-m", "second", "-m", "why"],
    );
    let remote = "https://me:secret@github.com/a/b.git";
    git(repository.path(), &["remote", "add", "origin", remote]);
    let at = ["update-ref", "refs/remotes/origin/main", "HEAD~1"];
    git(repository.path(), &at);
    git(repository.path(), &["branch", "-q", "-u", "origin/main"]);

    let Ok(Reply::Repository {
        repository: Some(found),
    }) = client.request(get).await
    else {
        panic!("no repository");
    };
    assert_eq!(found.head.branch.as_deref(), Some("main"));
    assert_eq!(found.prefix, "app/");
    assert_eq!(found.url.as_deref(), Some("https://github.com/a/b"));
    let upstream = GitUpstream {
        ahead: 1,
        behind: 0,
    };
    assert_eq!(found.upstream, Some(upstream));
    let last = found.last_commit.unwrap();
    assert_eq!((last.subject.as_str(), last.unpushed), ("second", true));

    for (command, expected, expected_more) in [
        (list(None, 0, 9), &["second", "first"][..], false),
        (list(None, 0, 1), &["second"], true),
        (list(None, 1, 1), &["first"], false),
        (list(Some(" WHY "), 0, 9), &["second"], false),
    ] {
        let Ok(Reply::Commits { commits, more }) = client.request(command).await else {
            panic!("no commits");
        };
        let subjects: Vec<&str> = commits.iter().map(|c| c.subject.as_str()).collect();
        assert_eq!((&subjects[..], more), (expected, expected_more));
    }

    let id = last.id;
    let get = Command::GetCommit {
        root,
        id: id.clone(),
    };
    let Ok(Reply::Commit { message, files, .. }) = client.request(get).await else {
        panic!("no commit");
    };
    assert_eq!(message, "second\n\nwhy");
    let paths: Vec<&str> = files.iter().map(|file| file.path.as_str()).collect();
    assert_eq!(paths, ["app/a.bin", "app/a.txt"]);
    let mut read = async |path: &str| {
        let command = Command::ReadCommitFile {
            root,
            id: id.clone(),
            path: path.into(),
            from: None,
        };
        client.request(command).await
    };
    let text = Reply::CommitFile {
        old: Some("one\n".into()),
        new: Some("two\n".into()),
    };
    assert_eq!(read("app/a.txt").await, Ok(text));
    let binary = Reply::CommitFile {
        old: None,
        new: None,
    };
    assert_eq!(read("app/a.bin").await, Ok(binary));
    let get = Command::GetCommit {
        root,
        id: "--all".into(),
    };
    let refused = client.request(get).await.unwrap_err();
    assert_eq!(refused.code, ErrorCode::InvalidRequest);
    host.shutdown().await;
}

async fn next_branch(client: &mut Client, root: FileRoot) -> Option<String> {
    loop {
        if let HostMessage::GitHead { root: got, head } = client.next().await {
            assert_eq!(got, root);
            return head.and_then(|head| head.branch);
        }
    }
}

#[tokio::test]
async fn branches_are_listed_created_switched_and_followed() {
    let (_dir, host) = start();
    let mut client = Client::connect(&host).await;
    let folder = tempfile::tempdir().unwrap();
    let project = client.create_project(folder.path()).await.unwrap();
    let root = FileRoot {
        project_id: project.id,
        thread_id: None,
    };
    let Ok(Reply::Branches { head, branches, .. }) =
        client.request(Command::ListBranches { root }).await
    else {
        panic!("expected branches");
    };
    assert_eq!((head, branches), (None, Vec::new()));
    client
        .send(ClientMessage::Subscribe {
            stream: Stream::Git { root },
            since: None,
        })
        .await;
    assert_eq!(next_branch(&mut client, root).await, None);

    // Becoming a repository shows without asking again.
    git(folder.path(), &["init", "-q", "-b", "main"]);
    git(
        folder.path(),
        &["commit", "-q", "--allow-empty", "-m", "one"],
    );
    while next_branch(&mut client, root).await.as_deref() != Some("main") {}

    client
        .ok(Command::CreateBranch {
            root,
            name: "topic".into(),
        })
        .await
        .unwrap();
    while next_branch(&mut client, root).await.as_deref() != Some("topic") {}
    let Ok(Reply::Branches { head, branches, .. }) =
        client.request(Command::ListBranches { root }).await
    else {
        panic!("expected branches");
    };
    assert_eq!(head.unwrap().branch.as_deref(), Some("topic"));
    assert_eq!(branches.len(), 2);
    client
        .ok(Command::SwitchBranch {
            root,
            name: "main".into(),
            remote: false,
        })
        .await
        .unwrap();
    while next_branch(&mut client, root).await.as_deref() != Some("main") {}

    // So does a switch made outside Kune.
    git(folder.path(), &["switch", "-q", "topic"]);
    while next_branch(&mut client, root).await.as_deref() != Some("topic") {}

    for (name, code) in [
        ("nope", ErrorCode::InvalidState),
        ("-", ErrorCode::InvalidRequest),
    ] {
        let error = client
            .ok(Command::SwitchBranch {
                root,
                name: name.into(),
                remote: false,
            })
            .await
            .unwrap_err();
        assert_eq!(error.code, code);
    }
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

// The app that asked for it is still running then, and may have to put a copy back.
#[tokio::test]
async fn shutdown_lets_go_of_the_database() {
    let dir = tempfile::tempdir().unwrap();
    let host = start_in(dir.path());
    host.shutdown().await;
    assert!(!dir.path().join("host.db-wal").exists());
    let copy = dir.path().join("copy.db");
    std::fs::copy(dir.path().join("host.db"), &copy).unwrap();
    std::fs::rename(&copy, dir.path().join("host.db")).unwrap();
    drop(host);
}
