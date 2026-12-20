mod common;

use common::*;
use host::{FakeHarness, Host};
use protocol::{
    Access, ApprovalDecision, ApprovalId, Command, ErrorCode, ItemKind, ItemStatus, RunConfig,
    ThreadEvent, ThreadId, ThreadState, ThreadStatus, TurnOutcome,
};
use tempfile::TempDir;

fn asking() -> (TempDir, Host) {
    start_with(|config| config.harness(FakeHarness::new().asking()))
}

fn resolve(thread_id: ThreadId, approval_id: ApprovalId, decision: ApprovalDecision) -> Command {
    Command::ResolveApproval {
        thread_id,
        approval_id,
        decision,
        answers: Vec::new(),
    }
}

fn settled(state: &ThreadState, items: usize) -> bool {
    state.active_turn.is_none()
        && state.items.len() == items
        && (state.items.iter()).all(|item| item.status != ItemStatus::InProgress)
}

fn tool_statuses(state: &ThreadState) -> Vec<ItemStatus> {
    (state.items.iter())
        .filter(|item| matches!(item.kind, ItemKind::ToolCall(_)))
        .map(|item| item.status)
        .collect()
}

fn resolutions(events: &[ThreadEvent]) -> Vec<ApprovalDecision> {
    (events.iter())
        .filter_map(|event| match event {
            ThreadEvent::ApprovalResolved { decision, .. } => Some(*decision),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn an_approval_waits_for_its_answer_and_is_answered_once() {
    let (_dir, host) = asking();
    let mut client = Client::connect(&host).await;
    let mut watcher = Client::connect(&host).await;
    let (_root, thread) = fake_thread(&mut client).await;
    watcher.subscribe().await;
    client.subscribe_thread(thread.id, None).await;
    let mut state = client.thread_snapshot().await;

    client.send_message(thread.id, "hi").await.unwrap();
    client
        .follow(&mut state, |s| !s.pending_approvals.is_empty())
        .await;
    assert_eq!(
        statuses_until(&mut watcher, thread.id, ThreadStatus::AwaitingApproval).await,
        [ThreadStatus::Running, ThreadStatus::AwaitingApproval]
    );
    let approval = state.pending_approvals[0].clone();
    assert_eq!(approval.title, format!("Bash: {}", FakeHarness::COMMAND));
    assert_eq!(approval.item_id, Some(state.items[1].id));
    assert!(matches!(state.items[1].kind, ItemKind::ToolCall(_)));

    let mut other = Client::connect(&host).await;
    let allow = resolve(thread.id, approval.id, ApprovalDecision::Allow);
    let (first, second) = tokio::join!(client.ok(allow.clone()), other.ok(allow.clone()));
    let refused = match (first, second) {
        (Ok(()), Err(error)) | (Err(error), Ok(())) => error,
        other => panic!("expected exactly one answer to go through, got {other:?}"),
    };
    assert!(
        matches!(refused.code, ErrorCode::InvalidState | ErrorCode::NotFound),
        "{refused:?}"
    );

    let events = client.follow(&mut state, |s| settled(s, 3)).await;
    assert_eq!(resolutions(&events), [ApprovalDecision::Allow]);
    assert_eq!(tool_statuses(&state), [ItemStatus::Completed]);
    assert!(state.pending_approvals.is_empty());
    assert_eq!(
        statuses_until(&mut watcher, thread.id, ThreadStatus::Idle).await,
        [ThreadStatus::Running, ThreadStatus::Idle]
    );

    let error = client
        .ok(resolve(thread.id, approval.id, ApprovalDecision::Allow))
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::NotFound);
    host.shutdown().await;
}

#[tokio::test]
async fn denying_fails_the_tool_and_allowing_for_the_session_stops_asking() {
    let (_dir, host) = asking();
    let mut client = Client::connect(&host).await;
    let (_root, thread) = fake_thread(&mut client).await;
    client.subscribe_thread(thread.id, None).await;
    let mut state = client.thread_snapshot().await;

    let mut decisions = Vec::new();
    for (decision, items) in [
        (ApprovalDecision::Deny, 3),
        (ApprovalDecision::AllowForSession, 6),
    ] {
        client.send_message(thread.id, "go").await.unwrap();
        client
            .follow(&mut state, |s| !s.pending_approvals.is_empty())
            .await;
        let approval_id = state.pending_approvals[0].id;
        client
            .ok(resolve(thread.id, approval_id, decision))
            .await
            .unwrap();
        let events = client.follow(&mut state, |s| settled(s, items)).await;
        decisions.extend(resolutions(&events));
    }
    assert_eq!(
        decisions,
        [ApprovalDecision::Deny, ApprovalDecision::AllowForSession]
    );
    assert_eq!(
        tool_statuses(&state),
        [ItemStatus::Failed, ItemStatus::Completed]
    );

    client.send_message(thread.id, "again").await.unwrap();
    let events = client.follow(&mut state, |s| settled(s, 8)).await;
    assert!(
        !(events.iter()).any(|e| matches!(e, ThreadEvent::ApprovalRequested(_))),
        "allowed for the session"
    );
    host.shutdown().await;
}

#[tokio::test]
async fn access_changes_apply_to_the_running_session() {
    let (_dir, host) = asking();
    let mut client = Client::connect(&host).await;
    let (_root, thread) = fake_thread(&mut client).await;
    client.subscribe_thread(thread.id, None).await;
    let mut state = client.thread_snapshot().await;
    let set_access = |access| Command::SetThreadConfig {
        thread_id: thread.id,
        config: RunConfig {
            access: Some(access),
            ..RunConfig::default()
        },
    };
    let asked = |events: &[ThreadEvent]| {
        (events.iter()).any(|e| matches!(e, ThreadEvent::ApprovalRequested(_)))
    };

    client.send_message(thread.id, "hi").await.unwrap();
    client
        .follow(&mut state, |s| !s.pending_approvals.is_empty())
        .await;
    let approval_id = state.pending_approvals[0].id;
    (client
        .ok(resolve(thread.id, approval_id, ApprovalDecision::Deny))
        .await)
        .unwrap();
    client.follow(&mut state, |s| settled(s, 3)).await;

    client
        .request(set_access(Access::FullAccess))
        .await
        .unwrap();
    client.send_message(thread.id, "go").await.unwrap();
    let events = client.follow(&mut state, |s| settled(s, 5)).await;
    assert!(!asked(&events), "full access doesn't ask");

    client
        .request(set_access(Access::Supervised))
        .await
        .unwrap();
    client.send_message(thread.id, "again").await.unwrap();
    let events = client
        .follow(&mut state, |s| !s.pending_approvals.is_empty())
        .await;
    assert!(asked(&events));
    assert_eq!(state.sessions.len(), 1, "no restart for access");
    host.shutdown().await;
}

#[tokio::test]
async fn interrupting_or_stopping_clears_a_pending_approval() {
    let (_dir, host) = asking();
    let mut client = Client::connect(&host).await;
    let mut watcher = Client::connect(&host).await;
    let (_root, thread) = fake_thread(&mut client).await;
    watcher.subscribe().await;
    client.subscribe_thread(thread.id, None).await;
    let mut state = client.thread_snapshot().await;

    client.send_message(thread.id, "hi").await.unwrap();
    client
        .follow(&mut state, |s| !s.pending_approvals.is_empty())
        .await;
    client
        .ok(Command::Interrupt {
            thread_id: thread.id,
            take_back: false,
        })
        .await
        .unwrap();
    let events = client.follow(&mut state, |s| settled(s, 2)).await;
    assert_eq!(resolutions(&events), [ApprovalDecision::Deny]);
    assert!(events.iter().any(|e| matches!(
        e,
        ThreadEvent::TurnCompleted {
            outcome: TurnOutcome::Interrupted,
            ..
        }
    )));
    assert_eq!(tool_statuses(&state), [ItemStatus::Interrupted]);
    statuses_until(&mut watcher, thread.id, ThreadStatus::Idle).await;

    client.send_message(thread.id, "again").await.unwrap();
    client
        .follow(&mut state, |s| !s.pending_approvals.is_empty())
        .await;
    let approval_id = state.pending_approvals[0].id;
    statuses_until(&mut watcher, thread.id, ThreadStatus::AwaitingApproval).await;
    client
        .ok(Command::StopThread {
            thread_id: thread.id,
        })
        .await
        .unwrap();
    client
        .follow(&mut state, |s| s.sessions[0].ended_at.is_some())
        .await;
    assert!(state.pending_approvals.is_empty());
    assert_eq!(state.active_turn, None);
    assert_eq!(
        tool_statuses(&state),
        [ItemStatus::Interrupted, ItemStatus::Interrupted]
    );
    statuses_until(&mut watcher, thread.id, ThreadStatus::Idle).await;
    let error = client
        .ok(resolve(thread.id, approval_id, ApprovalDecision::Allow))
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::NotFound);
    host.shutdown().await;
}
