use kune_harness::{Claude, Harness, Input, RunEvent, Session, StartRequest};
use kune_proto::AgentEvent;

#[tokio::test]
#[ignore = "runs the real claude CLI"]
async fn claude_answers_and_reports_its_session() {
    let Session { mut events, input } = Claude
        .start(StartRequest {
            cwd: std::env::temp_dir(),
            resume: None,
            choice: Default::default(),
            permission_mode: Default::default(),
        })
        .unwrap();
    input
        .send(Input::Prompt {
            text: "Reply with exactly: pong".into(),
            attachments: Vec::new(),
        })
        .unwrap();

    let mut session = None;
    let mut text = String::new();
    while let Some(event) = events.recv().await {
        match event {
            RunEvent::Session(id) => session = Some(id),
            RunEvent::Agent(AgentEvent::TextDelta { text: part }) => text.push_str(&part),
            RunEvent::Agent(AgentEvent::Error { message }) => panic!("{message}"),
            RunEvent::Agent(AgentEvent::Done { .. }) => break,
            RunEvent::Agent(_) => {}
        }
    }

    assert!(session.is_some());
    assert!(text.to_lowercase().contains("pong"), "got: {text}");
}

#[tokio::test]
#[ignore = "runs the real claude CLI"]
async fn claude_lists_its_models_with_one_default() {
    let models = Claude.models().await.unwrap();

    assert_eq!(models.iter().filter(|model| model.default).count(), 1);
}

#[tokio::test]
#[ignore = "runs the real claude CLI and asks the npm registry"]
async fn claude_reports_its_version_and_the_latest_release() {
    let info = Claude.info().await;

    assert!(info.path.is_some());
    assert!(info.version.is_some(), "{info:?}");
    assert!(info.latest.is_some(), "{info:?}");
}
