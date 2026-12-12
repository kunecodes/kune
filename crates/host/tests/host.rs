use host::HostConfig;
use protocol::{Command, ErrorCode, HarnessId, Reply};

fn config(dir: &tempfile::TempDir) -> HostConfig {
    HostConfig {
        db_file: dir.path().join("host.db"),
        worktrees_dir: dir.path().join("worktrees"),
        claude_path: Some("/nonexistent/claude".into()),
    }
}

#[tokio::test]
async fn lists_harnesses() {
    let dir = tempfile::tempdir().unwrap();
    let host = host::start(config(&dir)).unwrap();

    let reply = host.request(Command::ListHarnesses).await.unwrap();
    let Reply::Harnesses { harnesses } = reply else {
        panic!("unexpected reply: {reply:?}");
    };
    assert_eq!(harnesses.len(), 1);
    assert_eq!(harnesses[0].id, HarnessId::CLAUDE_CODE);
    assert!(!harnesses[0].available);

    host.shutdown();
    assert!(dir.path().join("host.db").exists());
}

#[tokio::test]
async fn unknown_command_is_unsupported() {
    let dir = tempfile::tempdir().unwrap();
    let host = host::start(config(&dir)).unwrap();

    let err = host.request(Command::Unknown).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::Unsupported);

    host.shutdown();
}
