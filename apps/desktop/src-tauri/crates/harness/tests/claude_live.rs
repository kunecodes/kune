use kune_harness::{Claude, Harness, RunEvent, RunRequest};
use kune_proto::AgentEvent;

#[tokio::test]
#[ignore = "runs the real claude CLI"]
async fn claude_answers_and_reports_its_session() {
    let mut events = Claude
        .run(RunRequest {
            cwd: std::env::temp_dir(),
            prompt: "Reply with exactly: pong".into(),
            resume: None,
        })
        .unwrap();

    let mut session = None;
    let mut text = String::new();
    while let Some(event) = events.recv().await {
        match event {
            RunEvent::Session(id) => session = Some(id),
            RunEvent::Agent(AgentEvent::Text { text: part }) => text.push_str(&part),
            RunEvent::Agent(AgentEvent::Error { message }) => panic!("{message}"),
            RunEvent::Agent(AgentEvent::Done) => break,
            RunEvent::Agent(_) => {}
        }
    }

    assert!(session.is_some());
    assert!(text.to_lowercase().contains("pong"), "got: {text}");
}
