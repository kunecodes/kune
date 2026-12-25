mod common;

use common::*;
use protocol::*;

#[test]
fn playing_the_session_gives_the_expected_state() {
    let state = play(&fake_session_messages());

    assert_eq!(state.seq, Seq(16));
    assert_eq!(state.items.len(), 6);
    assert!(state.pending_approvals.is_empty());
    assert_eq!(state.active_turn, None);
    assert_eq!(state.usage.input_tokens, 1200);
    assert_eq!(state.usage.cost_usd, Some(0.5));

    let session = &state.sessions[0];
    assert_eq!(session.ended_at, Some(at(7)));
    assert!(matches!(
        session.end_reason,
        Some(EndReason::Crashed {
            code: Some(137),
            ..
        })
    ));

    let statuses: Vec<_> = state.items.iter().map(|item| item.status).collect();
    use ItemStatus::*;
    assert_eq!(
        statuses,
        [
            Completed,
            Completed,
            Completed,
            Completed,
            Completed,
            Interrupted
        ]
    );

    let last = state.items.last().unwrap();
    assert_eq!(
        last.kind,
        ItemKind::AssistantMessage {
            text: "Working on it".into()
        }
    );
}

#[test]
fn snapshot_at_any_point_then_the_rest_matches_playing_everything() {
    let messages = fake_session_messages();
    let full = play(&messages);

    for split in 0..=messages.len() {
        let (before, after) = messages.split_at(split);
        let snapshot = HostMessage::ThreadSnapshot {
            thread_id: THREAD,
            state: play(before),
        };
        let HostMessage::ThreadSnapshot { mut state, .. } =
            decode(&encode(&snapshot).unwrap()).unwrap()
        else {
            panic!("expected a snapshot");
        };
        for message in after {
            apply(&mut state, message);
        }
        assert_eq!(state, full, "split at {split}");
    }
}

#[test]
fn encoded_session_decodes_and_applies_to_the_same_state() {
    let messages = fake_session_messages();
    let decoded: Vec<HostMessage> = messages
        .iter()
        .map(|message| decode(&encode(message).unwrap()).unwrap())
        .collect();
    assert_eq!(decoded, messages);
    assert_eq!(play(&decoded), play(&messages));
}

#[test]
fn duplicates_are_ignored_and_gaps_are_reported() {
    let messages = fake_session_messages();
    let events: Vec<_> = messages
        .iter()
        .filter_map(|message| match message {
            HostMessage::ThreadEvent { seq, event, .. } => Some((*seq, event.clone())),
            _ => None,
        })
        .collect();

    let mut state = ThreadState::new(THREAD);
    for (seq, event) in &events[..5] {
        state.apply(*seq, event).unwrap();
    }
    let before = state.clone();

    let (seq, event) = &events[2];
    assert_eq!(state.apply(*seq, event), Ok(()));
    assert_eq!(state, before);

    let (seq, event) = &events[6];
    assert_eq!(
        state.apply(*seq, event),
        Err(Gap {
            expected: Seq(6),
            got: Seq(7),
        })
    );
    assert_eq!(state, before);
}

#[test]
fn deltas_accumulate_only_on_matching_in_progress_items() {
    let mut state = ThreadState::new(THREAD);
    let message = item(
        1,
        TURN_1,
        ItemStatus::InProgress,
        ItemKind::AssistantMessage { text: "".into() },
    );
    state
        .apply(Seq(1), &ThreadEvent::ItemStarted(message.clone()))
        .unwrap();

    let text = |n, text: &str| ThreadDelta::Text {
        item_id: item_id(n),
        text: text.into(),
    };
    assert!(state.apply_delta(&text(1, "Hel")));
    assert!(state.apply_delta(&text(1, "lo")));
    assert!(!state.apply_delta(&text(2, "unknown item")));
    assert!(!state.apply_delta(&ThreadDelta::ToolOutput {
        item_id: item_id(1),
        chunk: "wrong kind".into(),
    }));
    assert!(!state.apply_delta(&ThreadDelta::Unknown));
    assert_eq!(
        state.items[0].kind,
        ItemKind::AssistantMessage {
            text: "Hello".into()
        }
    );

    let completed = Item {
        status: ItemStatus::Completed,
        kind: ItemKind::AssistantMessage {
            text: "Hello!".into(),
        },
        ..message
    };
    state
        .apply(Seq(2), &ThreadEvent::ItemCompleted(completed.clone()))
        .unwrap();
    assert!(!state.apply_delta(&text(1, " late")));
    assert_eq!(state.items, [completed]);
}

#[test]
fn ending_a_session_drops_its_pending_approvals_and_turn() {
    let mut state = ThreadState::new(THREAD);
    let events = [
        ThreadEvent::SessionStarted(session()),
        ThreadEvent::TurnStarted {
            turn_id: TURN_1,
            session_id: SESSION,
            at: at(1),
        },
        ThreadEvent::ApprovalRequested(Approval {
            id: APPROVAL,
            session_id: SESSION,
            item_id: None,
            title: "Edit main.rs?".into(),
            detail: None,
            requested_at: at(2),
            questions: Vec::new(),
            secret: None,
            action: None,
            reason: None,
            once: false,
        }),
    ];
    for (seq, event) in (1..).map(Seq).zip(&events) {
        state.apply(seq, event).unwrap();
    }
    assert_eq!(state.pending_approvals.len(), 1);
    assert!(state.active_turn.is_some());

    state
        .apply(
            Seq(4),
            &ThreadEvent::SessionEnded {
                session_id: SESSION,
                reason: EndReason::Stopped,
                at: at(3),
            },
        )
        .unwrap();
    assert!(state.pending_approvals.is_empty());
    assert_eq!(state.active_turn, None);
    assert_eq!(state.sessions[0].end_reason, Some(EndReason::Stopped));
}

#[test]
fn a_turn_stopped_for_an_update_is_interrupted() {
    let mut state = ThreadState::new(THREAD);
    let turn_id = TurnId::from_uuid(uuid(2));
    let events = [
        ThreadEvent::SessionStarted(session()),
        ThreadEvent::TurnStarted {
            turn_id,
            session_id: SESSION,
            at: at(1),
        },
        ThreadEvent::SessionEnded {
            session_id: SESSION,
            reason: EndReason::Updated,
            at: at(2),
        },
    ];
    for (seq, event) in (1..).map(Seq).zip(&events) {
        state.apply(seq, event).unwrap();
    }
    assert_eq!(state.active_turn, None);
    assert!(state.interrupted_turns.contains(&turn_id));
}

#[test]
fn another_model_starts_with_an_unknown_context() {
    let mut state = ThreadState::new(THREAD);
    let started = |id, harness, model: &str| {
        ThreadEvent::SessionStarted(Session {
            id: SessionId::from_uuid(uuid(id)),
            harness,
            picked_model: Some(model.into()),
            ..session()
        })
    };
    let context = ContextUsage {
        used_tokens: 100,
        window_tokens: Some(1000),
        cached_until: None,
    };
    let events = [
        started(20, HarnessId::CLAUDE_CODE, "opus"),
        ThreadEvent::ContextUpdated {
            session_id: SESSION,
            context,
        },
        started(21, HarnessId::CLAUDE_CODE, "opus"),
    ];
    for (seq, event) in (1..).map(Seq).zip(&events) {
        state.apply(seq, event).unwrap();
    }
    assert_eq!(state.context, Some(context));
    for other in [
        started(22, HarnessId::CODEX, "opus"),
        started(22, HarnessId::CLAUDE_CODE, "sonnet"),
    ] {
        let mut state = state.clone();
        state.apply(Seq(4), &other).unwrap();
        assert_eq!(state.context, None);
    }
}

#[test]
fn a_sessions_model_is_the_one_picked_else_the_one_reported() {
    let with = |picked: Option<&str>, reported: Option<&str>| Session {
        harness: HarnessId::CLAUDE_CODE,
        picked_model: picked.map(Into::into),
        model: reported.map(Into::into),
        ..session()
    };
    let is_with = |session: Session, model| session.is_with(&HarnessId::CLAUDE_CODE, Some(model));
    assert!(is_with(with(Some("opus"), Some("opus-fallback")), "opus"));
    assert!(is_with(with(None, Some("opus[1m]")), "opus"));
    assert!(!is_with(with(None, Some("opus-5")), "opus"));
    assert!(is_with(with(None, None), "opus"), "unknown");
    assert!(!with(Some("opus"), None).is_with(&HarnessId::CODEX, Some("opus")));
}

#[test]
fn context_updates_keep_the_last_known_window() {
    let mut state = ThreadState::new(THREAD);
    let update = |used_tokens, window_tokens| ThreadEvent::ContextUpdated {
        session_id: SESSION,
        context: ContextUsage {
            used_tokens,
            window_tokens,
            cached_until: None,
        },
    };
    state.apply(Seq(1), &update(100, None)).unwrap();
    assert_eq!(
        state.context,
        Some(ContextUsage {
            used_tokens: 100,
            window_tokens: None,
            cached_until: None,
        })
    );
    state.apply(Seq(2), &update(200, Some(1000))).unwrap();
    state.apply(Seq(3), &update(300, None)).unwrap();
    assert_eq!(
        state.context,
        Some(ContextUsage {
            used_tokens: 300,
            window_tokens: Some(1000),
            cached_until: None,
        })
    );
}

#[test]
fn a_suggestion_lasts_until_the_next_turn() {
    let mut state = ThreadState::new(THREAD);
    let [first, second] = [1, 2].map(|id| TurnId::from_uuid(uuid::Uuid::from_u128(id)));
    let start = |turn_id| ThreadEvent::TurnStarted {
        turn_id,
        session_id: SESSION,
        at: at(0),
    };
    let complete = |turn_id| ThreadEvent::TurnCompleted {
        turn_id,
        outcome: TurnOutcome::Completed,
        usage: Usage::default(),
        at: at(1),
    };
    let suggest = |turn_id| ThreadEvent::PromptSuggested {
        turn_id,
        text: "Run the tests".into(),
    };
    let suggested = |turn_id| {
        Some(Suggestion {
            turn_id,
            text: "Run the tests".into(),
        })
    };

    state.apply(Seq(1), &start(first)).unwrap();
    state.apply(Seq(2), &complete(first)).unwrap();
    state.apply(Seq(3), &suggest(first)).unwrap();
    assert_eq!(state.suggestion, suggested(first));
    let ended = ThreadEvent::SessionEnded {
        session_id: SESSION,
        reason: EndReason::Stopped,
        at: at(2),
    };
    state.apply(Seq(4), &ended).unwrap();
    assert_eq!(state.suggestion, suggested(first));

    state.apply(Seq(5), &start(second)).unwrap();
    assert_eq!(state.suggestion, None);
    state.apply(Seq(6), &suggest(first)).unwrap();
    assert_eq!(state.suggestion, None);
    state.apply(Seq(7), &complete(second)).unwrap();
    state.apply(Seq(8), &suggest(second)).unwrap();
    assert_eq!(state.suggestion, suggested(second));
}

#[test]
fn a_turn_is_unanswered_until_the_agent_shows_something() {
    let mut state = ThreadState::new(THREAD);
    let asked = |n, turn| {
        let kind = ItemKind::UserMessage { content: vec![] };
        item(n, turn, ItemStatus::Completed, kind)
    };
    let answer = |text: &str| {
        let kind = ItemKind::AssistantMessage { text: text.into() };
        item(3, TURN_2, ItemStatus::InProgress, kind)
    };
    assert_eq!(state.unanswered(TURN_1), None);
    state.items = vec![asked(1, TURN_1), asked(2, TURN_2)];
    assert_eq!(state.unanswered(TURN_2), Some(&asked(2, TURN_2)));
    assert_eq!(state.unanswered(TURN_1), None, "not the last turn");

    state.items.push(answer(""));
    assert_eq!(state.unanswered(TURN_2), Some(&asked(2, TURN_2)));
    state.items[2] = answer("Hi");
    assert_eq!(state.unanswered(TURN_2), None);
    state.items[2] = asked(3, TURN_2);
    assert_eq!(state.unanswered(TURN_2), None, "two messages");

    let withdrawn = ThreadEvent::TurnWithdrawn { turn_id: TURN_2 };
    state.apply(Seq(1), &withdrawn).unwrap();
    assert_eq!(state.items, [asked(1, TURN_1)]);
}

#[test]
fn subagents_keep_their_items_apart_until_their_session_ends() {
    let mut state = ThreadState::new(THREAD);
    let mut seq = Seq::ZERO;
    let mut apply = |state: &mut ThreadState, event: ThreadEvent| {
        seq = seq.next();
        state.apply(seq, &event).unwrap();
    };
    let message = |n, status, text: &str| {
        let kind = ItemKind::AssistantMessage { text: text.into() };
        item(n, TURN_2, status, kind)
    };
    let call = item_id(1);
    let subagent = Subagent {
        call,
        session_id: SESSION,
        turn_id: TURN_2,
        status: ItemStatus::InProgress,
        started_at: at(1),
        completed_at: None,
    };
    let of = |call, item| ThreadEvent::SubagentItem { call, item };

    apply(
        &mut state,
        of(call, message(2, ItemStatus::Completed, "early")),
    );
    assert!(state.subagents.is_empty());

    apply(&mut state, ThreadEvent::SubagentUpdated(subagent));
    apply(&mut state, of(call, message(3, ItemStatus::InProgress, "")));
    let delta = ThreadDelta::Text {
        item_id: item_id(3),
        text: "Looking".into(),
    };
    assert!(state.apply_delta(&delta));
    assert!(state.items.is_empty());
    assert_eq!(
        state.subagent(call).unwrap().items,
        [message(3, ItemStatus::InProgress, "Looking")]
    );

    apply(
        &mut state,
        ThreadEvent::SessionEnded {
            session_id: SESSION,
            reason: EndReason::Stopped,
            at: at(9),
        },
    );
    let ended = state.subagent(call).unwrap();
    assert_eq!(ended.subagent.status, ItemStatus::Interrupted);
    assert_eq!(ended.subagent.completed_at, Some(at(9)));
    assert_eq!(ended.items[0].status, ItemStatus::Interrupted);
}

#[test]
fn background_tasks_run_until_they_finish_or_their_session_ends() {
    let task = |n| BackgroundTask {
        call: item_id(n),
        session_id: SESSION,
        label: "Run the server".into(),
        tool: ToolKind::Shell,
        started_at: at(1),
    };
    let mut state = ThreadState::new(THREAD);
    let finished = |n| ThreadEvent::BackgroundFinished { call: item_id(n) };
    let events = [
        ThreadEvent::BackgroundStarted(task(1)),
        ThreadEvent::BackgroundStarted(task(2)),
        ThreadEvent::BackgroundStarted(task(2)),
        finished(1),
        finished(1),
    ];
    for event in &events {
        state.apply(state.seq.next(), event).unwrap();
    }
    assert_eq!(state.background, [task(2)]);

    let ended = ThreadEvent::SessionEnded {
        session_id: SESSION,
        reason: EndReason::Stopped,
        at: at(9),
    };
    state.apply(state.seq.next(), &ended).unwrap();
    assert!(state.background.is_empty());
}

#[test]
fn a_goal_outlives_its_session_until_the_next_one_says_otherwise() {
    let goal = Goal {
        condition: "The tests pass".into(),
        started_at: at(1),
        checks: 1,
        reason: None,
    };
    let updated = |goal| ThreadEvent::GoalUpdated {
        session_id: SESSION,
        goal,
    };
    let ended = ThreadEvent::SessionEnded {
        session_id: SESSION,
        reason: EndReason::Stopped,
        at: at(9),
    };
    let mut state = ThreadState::new(THREAD);
    let mut apply = |event: &ThreadEvent| {
        state.apply(state.seq.next(), event).unwrap();
        state.goal.clone()
    };
    let started = session();
    apply(&ThreadEvent::SessionStarted(started.clone()));
    assert_eq!(apply(&updated(Some(goal.clone()))), Some(goal.clone()));
    let known = ThreadEvent::SessionStarted(started.clone());
    assert_eq!(apply(&known), Some(goal.clone()), "only more about it");
    assert_eq!(apply(&ended), Some(goal.clone()));
    let next = Session {
        id: SessionId::generate(),
        ..started
    };
    assert_eq!(apply(&ThreadEvent::SessionStarted(next)), None);
    apply(&updated(Some(goal)));
    assert_eq!(apply(&updated(None)), None);
}

#[test]
fn unknown_events_still_advance_the_seq() {
    let mut state = ThreadState::new(THREAD);
    state.apply(Seq(1), &ThreadEvent::Unknown).unwrap();
    assert_eq!(state.seq, Seq(1));
}

#[test]
fn host_state_tracks_projects_and_threads() {
    let project = Project {
        id: PROJECT,
        name: "kune".into(),
        root: "/Users/me/kune".into(),
        created_at: at(0),
        custom_icon: false,
        secrets: Vec::new(),
    };
    let thread = Thread {
        id: THREAD,
        project_id: PROJECT,
        title: "Fix tests".into(),
        harness: HarnessId::CLAUDE_CODE,
        worktree: None,
        status: ThreadStatus::Idle,
        archived: false,
        pinned_at: None,
        parent: None,
        unread: false,
        muted: false,
        forked_from: None,
        hidden: None,
        config: RunConfig::default(),
        created_at: at(1),
        updated_at: at(1),
    };
    let running = Thread {
        status: ThreadStatus::Running,
        updated_at: at(2),
        ..thread.clone()
    };
    let other = Thread {
        id: ThreadId::from_uuid(uuid(9)),
        ..thread.clone()
    };

    let mut state = HostState::default();
    let events = [
        HostEvent::ProjectAdded(project.clone()),
        HostEvent::ThreadCreated(thread.clone()),
        HostEvent::ThreadCreated(other.clone()),
        HostEvent::ThreadUpdated(running.clone()),
    ];
    for event in &events {
        state.apply(event);
    }
    assert_eq!(state.projects, [project]);
    assert_eq!(state.threads, [running, other.clone()]);

    state.apply(&HostEvent::ThreadRemoved { thread_id: THREAD });
    assert_eq!(state.threads, [other]);

    state.apply(&HostEvent::Unknown);
    state.apply(&HostEvent::ProjectRemoved {
        project_id: PROJECT,
    });
    assert!(state.projects.is_empty());
    assert!(state.threads.is_empty());
}
