use std::{
    collections::{HashMap, HashSet},
    ops::Range,
};

use gpui::{Context, EventEmitter};
use protocol::{
    ActiveTurn, Approval, BackgroundTask, ContextUsage, Goal, Item, ItemId, ItemKind, ItemStatus,
    Seq, Session, SubagentState, Suggestion, ThreadDelta, ThreadEvent, ThreadId, ThreadState,
    ToolCall, TurnChanges, TurnId, Usage,
};

/// Views of the same thread share one store; the subscription ends when the last drops it.
pub struct ThreadStore {
    state: ThreadState,
    loaded: bool,
    catching_up: bool,
}

/// Every change also notifies, even ones with no event (approvals, turns, sessions, usage).
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ThreadStoreEvent {
    /// A snapshot replaced everything.
    Reset,
    ItemsInserted {
        range: Range<usize>,
    },
    ItemChanged {
        index: usize,
    },
    // A turn was withdrawn.
    ItemsRemoved {
        range: Range<usize>,
    },
    Subagent {
        call: ItemId,
        change: SubagentChange,
    },
}

// Indexes are into the subagent's own items.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum SubagentChange {
    // It started, finished or started again.
    Status,
    ItemsInserted { range: Range<usize> },
    ItemChanged { index: usize },
}

impl EventEmitter<ThreadStoreEvent> for ThreadStore {}

impl ThreadStore {
    pub(crate) fn new(thread_id: ThreadId) -> Self {
        Self {
            state: ThreadState::new(thread_id),
            loaded: false,
            catching_up: false,
        }
    }

    pub fn thread_id(&self) -> ThreadId {
        self.state.thread_id
    }

    /// True until the first snapshot arrives. A store with nothing yet always subscribes with
    /// `since: None`, so the host sends a snapshot before any event.
    pub fn is_loading(&self) -> bool {
        !self.loaded
    }

    pub fn items(&self) -> &[Item] {
        &self.state.items
    }

    pub fn subagents(&self) -> &[SubagentState] {
        &self.state.subagents
    }

    pub fn background(&self) -> &[BackgroundTask] {
        &self.state.background
    }

    pub fn goal(&self) -> Option<&Goal> {
        self.state.goal.as_ref()
    }

    pub fn subagent(&self, call: ItemId) -> Option<&SubagentState> {
        self.state.subagent(call)
    }

    // The call that started a subagent: the agent's own, or another subagent's.
    pub fn subagent_call(&self, call: ItemId) -> Option<&ToolCall> {
        let item = self.state.all_items().find(|item| item.id == call)?;
        match &item.kind {
            ItemKind::ToolCall(call) => Some(call),
            _ => None,
        }
    }

    pub fn pending_approvals(&self) -> &[Approval] {
        &self.state.pending_approvals
    }

    pub fn active_turn(&self) -> Option<ActiveTurn> {
        self.state.active_turn
    }

    // With something said or done in it; a handoff has a turn of its own.
    pub fn last_finished_turn(&self) -> Option<TurnId> {
        let active = self.active_turn().map(|turn| turn.turn_id);
        (self.items().iter().rev())
            .filter(|item| !matches!(item.kind, ItemKind::Handoff(_)))
            .filter_map(|item| item.turn_id)
            .find(|turn| Some(*turn) != active)
    }

    pub fn interrupted_turns(&self) -> &HashSet<TurnId> {
        &self.state.interrupted_turns
    }

    // Of the finished turns that changed files.
    pub fn changes(&self) -> &HashMap<TurnId, TurnChanges> {
        &self.state.changes
    }

    // The first and the last of those.
    pub fn changed_turns(&self) -> Option<[TurnId; 2]> {
        let changed = |item: &Item| {
            item.turn_id
                .filter(|turn| self.changes().contains_key(turn))
        };
        let first = self.items().iter().find_map(changed)?;
        Some([first, self.items().iter().rev().find_map(changed)?])
    }

    // The turn's message, if it's the last turn and the agent has shown nothing for it yet.
    pub fn unanswered(&self, turn_id: TurnId) -> Option<&Item> {
        self.state.unanswered(turn_id)
    }

    pub fn sessions(&self) -> &[Session] {
        &self.state.sessions
    }

    /// Summed over every completed turn.
    pub fn usage(&self) -> Usage {
        self.state.usage
    }

    pub fn context(&self) -> Option<ContextUsage> {
        self.state.context
    }

    pub fn suggestion(&self) -> Option<&Suggestion> {
        self.state.suggestion.as_ref()
    }

    /// The `since` for a fresh subscription: replay from where this store is, or a snapshot if
    /// it has nothing yet.
    pub(crate) fn subscribe_since(&mut self) -> Option<Seq> {
        self.catching_up = false;
        self.loaded.then_some(self.state.seq)
    }

    pub(crate) fn apply_snapshot(&mut self, state: ThreadState, cx: &mut Context<Self>) {
        self.state = state;
        self.loaded = true;
        self.catching_up = false;
        cx.emit(ThreadStoreEvent::Reset);
        cx.notify();
    }

    /// Returns the `since` to resubscribe with after a gap, once per gap: the events still in
    /// flight from the old subscription would gap too. Ignores events before the first
    /// snapshot, since one is on its way and they're left over from an earlier subscription.
    pub(crate) fn apply_event(
        &mut self,
        seq: Seq,
        event: &ThreadEvent,
        cx: &mut Context<Self>,
    ) -> Option<Seq> {
        if !self.loaded {
            return None;
        }
        let before = self.state.seq;
        let len = self.state.items.len();
        let interrupted: Vec<usize> = match event {
            ThreadEvent::SessionEnded { session_id, .. } => (self.state.items.iter().enumerate())
                .filter(|(_, i)| i.session_id == *session_id && i.status == ItemStatus::InProgress)
                .map(|(index, _)| index)
                .collect(),
            _ => Vec::new(),
        };
        let withdrawn = match event {
            ThreadEvent::TurnWithdrawn { turn_id } => {
                (self.state.items.iter()).position(|item| item.turn_id == Some(*turn_id))
            }
            _ => None,
        };
        let subagent_len = |store: &Self, call| store.subagent(call).map_or(0, |s| s.items.len());
        let subagent_had = match event {
            ThreadEvent::SubagentItem { call, .. } => subagent_len(self, *call),
            _ => 0,
        };
        let cut_short: Vec<ItemId> = match event {
            ThreadEvent::SessionEnded { session_id, .. } => (self.state.subagents.iter())
                .map(|state| state.subagent)
                .filter(|subagent| subagent.session_id == *session_id && subagent.is_running())
                .map(|subagent| subagent.call)
                .collect(),
            _ => Vec::new(),
        };
        if let Err(gap) = self.state.apply(seq, event) {
            if self.catching_up {
                return None;
            }
            tracing::debug!(thread_id = ?self.state.thread_id, %gap, "thread stream gap, resubscribing");
            self.catching_up = true;
            return Some(self.state.seq);
        }
        if self.state.seq == before {
            return None;
        }
        self.catching_up = false;
        match event {
            ThreadEvent::ItemStarted(item) | ThreadEvent::ItemCompleted(item) => {
                if self.state.items.len() > len {
                    let range = len..self.state.items.len();
                    cx.emit(ThreadStoreEvent::ItemsInserted { range });
                } else {
                    self.emit_changed(item.id, cx);
                }
            }
            ThreadEvent::TurnWithdrawn { .. } => {
                if let Some(start) = withdrawn {
                    let range = start..start + len - self.state.items.len();
                    cx.emit(ThreadStoreEvent::ItemsRemoved { range });
                }
            }
            ThreadEvent::SessionEnded { .. } => {
                for index in interrupted {
                    cx.emit(ThreadStoreEvent::ItemChanged { index });
                }
                for call in cut_short {
                    for index in 0..subagent_len(self, call) {
                        let change = SubagentChange::ItemChanged { index };
                        cx.emit(ThreadStoreEvent::Subagent { call, change });
                    }
                    let change = SubagentChange::Status;
                    cx.emit(ThreadStoreEvent::Subagent { call, change });
                }
            }
            ThreadEvent::SubagentUpdated(subagent) => cx.emit(ThreadStoreEvent::Subagent {
                call: subagent.call,
                change: SubagentChange::Status,
            }),
            ThreadEvent::SubagentItem { call, item } => {
                let len = subagent_len(self, *call);
                if len > subagent_had {
                    let range = subagent_had..len;
                    let change = SubagentChange::ItemsInserted { range };
                    cx.emit(ThreadStoreEvent::Subagent {
                        call: *call,
                        change,
                    });
                } else {
                    self.emit_changed(item.id, cx);
                }
            }
            _ => {}
        }
        cx.notify();
        None
    }

    pub(crate) fn apply_delta(&mut self, delta: &ThreadDelta, cx: &mut Context<Self>) {
        if !self.state.apply_delta(delta) {
            return;
        }
        if let ThreadDelta::Text { item_id, .. } | ThreadDelta::ToolOutput { item_id, .. } = delta {
            self.emit_changed(*item_id, cx);
        }
        cx.notify();
    }

    /// Searches from the end, like the reducer: streaming and updated items are nearly always
    /// the last few.
    fn emit_changed(&self, item_id: ItemId, cx: &mut Context<Self>) {
        if let Some(index) = self.state.items.iter().rposition(|i| i.id == item_id) {
            cx.emit(ThreadStoreEvent::ItemChanged { index });
            return;
        }
        for state in self.state.subagents.iter().rev() {
            if let Some(index) = state.items.iter().rposition(|i| i.id == item_id) {
                cx.emit(ThreadStoreEvent::Subagent {
                    call: state.subagent.call,
                    change: SubagentChange::ItemChanged { index },
                });
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use gpui::{AppContext, Entity, TestAppContext};
    use protocol::{EndReason, SessionId, Subagent, Timestamp, ToolKind};

    use super::*;

    fn message(session_id: SessionId, status: ItemStatus, text: &str) -> Item {
        let kind = ItemKind::AssistantMessage { text: text.into() };
        Item::new(session_id, None, status, kind)
    }

    fn store(cx: &mut TestAppContext) -> (Entity<ThreadStore>, Rc<RefCell<Vec<ThreadStoreEvent>>>) {
        let store = cx.new(|_| ThreadStore::new(ThreadId::generate()));
        let events = Rc::new(RefCell::new(Vec::new()));
        cx.update(|cx| {
            let events = events.clone();
            cx.subscribe(&store, move |_, event, _| {
                events.borrow_mut().push(event.clone())
            })
            .detach();
        });
        (store, events)
    }

    fn snapshot(store: &Entity<ThreadStore>, items: Vec<Item>, cx: &mut TestAppContext) {
        store.update(cx, |store, cx| {
            let mut state = ThreadState::new(store.thread_id());
            state.seq = Seq(10);
            state.items = items;
            store.apply_snapshot(state, cx);
        });
    }

    #[gpui::test]
    fn loading_until_snapshot(cx: &mut TestAppContext) {
        let (store, events) = store(cx);
        assert!(store.read_with(cx, |store, _| store.is_loading()));
        snapshot(&store, vec![], cx);
        assert!(!store.read_with(cx, |store, _| store.is_loading()));
        assert_eq!(*events.borrow(), [ThreadStoreEvent::Reset]);
    }

    #[gpui::test]
    fn item_events_and_deltas(cx: &mut TestAppContext) {
        let (store, events) = store(cx);
        let session = SessionId::generate();
        let first = message(session, ItemStatus::Completed, "hi");
        snapshot(&store, vec![first], cx);
        events.borrow_mut().clear();

        let mut streaming = message(session, ItemStatus::InProgress, "");
        store.update(cx, |store, cx| {
            store.apply_event(Seq(11), &ThreadEvent::ItemStarted(streaming.clone()), cx);
            let delta = |text: &str| ThreadDelta::Text {
                item_id: streaming.id,
                text: text.into(),
            };
            store.apply_delta(&delta("Hel"), cx);
            store.apply_delta(&delta("lo"), cx);
            assert_eq!(
                store.items()[1].kind,
                ItemKind::AssistantMessage {
                    text: "Hello".into()
                }
            );

            streaming.status = ItemStatus::Completed;
            store.apply_event(Seq(12), &ThreadEvent::ItemCompleted(streaming.clone()), cx);
            store.apply_event(Seq(12), &ThreadEvent::ItemCompleted(streaming.clone()), cx);
            store.apply_delta(&delta("late"), cx);
        });

        assert_eq!(
            *events.borrow(),
            [
                ThreadStoreEvent::ItemsInserted { range: 1..2 },
                ThreadStoreEvent::ItemChanged { index: 1 },
                ThreadStoreEvent::ItemChanged { index: 1 },
                ThreadStoreEvent::ItemChanged { index: 1 },
            ]
        );
    }

    #[gpui::test]
    fn a_withdrawn_turn_takes_its_items(cx: &mut TestAppContext) {
        let (store, events) = store(cx);
        let session = SessionId::generate();
        let turn_id = TurnId::generate();
        let asked = Item {
            turn_id: Some(turn_id),
            ..message(session, ItemStatus::Completed, "")
        };
        let before = message(session, ItemStatus::Completed, "before");
        snapshot(&store, vec![before.clone(), asked], cx);
        events.borrow_mut().clear();

        store.update(cx, |store, cx| {
            store.apply_event(Seq(11), &ThreadEvent::TurnWithdrawn { turn_id }, cx);
            assert_eq!(store.items(), [before]);
            store.apply_event(Seq(12), &ThreadEvent::TurnWithdrawn { turn_id }, cx);
        });
        let removed = ThreadStoreEvent::ItemsRemoved { range: 1..2 };
        assert_eq!(*events.borrow(), [removed]);
    }

    #[gpui::test]
    fn deltas_change_the_right_index(cx: &mut TestAppContext) {
        let (store, events) = store(cx);
        let session = SessionId::generate();
        let reasoning = Item::new(
            session,
            None,
            ItemStatus::InProgress,
            ItemKind::Reasoning {
                text: String::new(),
            },
        );
        let tool = Item::new(
            session,
            None,
            ItemStatus::InProgress,
            ItemKind::ToolCall(ToolCall {
                name: "Bash".into(),
                title: "ls".into(),
                tool: ToolKind::Shell,
                input: serde_json::Value::Null,
                output: None,
            }),
        );
        let done = message(session, ItemStatus::Completed, "done");
        snapshot(&store, vec![reasoning.clone(), tool.clone(), done], cx);
        events.borrow_mut().clear();

        store.update(cx, |store, cx| {
            let output = ThreadDelta::ToolOutput {
                item_id: tool.id,
                chunk: "a\n".into(),
            };
            store.apply_delta(&output, cx);
            let thinking = ThreadDelta::Text {
                item_id: reasoning.id,
                text: "hmm".into(),
            };
            store.apply_delta(&thinking, cx);
            let unknown = ThreadDelta::Text {
                item_id: ItemId::generate(),
                text: "lost".into(),
            };
            store.apply_delta(&unknown, cx);
        });
        assert_eq!(
            *events.borrow(),
            [
                ThreadStoreEvent::ItemChanged { index: 1 },
                ThreadStoreEvent::ItemChanged { index: 0 },
            ]
        );
    }

    #[gpui::test]
    fn session_end_changes_open_items(cx: &mut TestAppContext) {
        let (store, events) = store(cx);
        let session = SessionId::generate();
        let items = vec![
            message(session, ItemStatus::InProgress, "a"),
            message(session, ItemStatus::Completed, "b"),
            message(SessionId::generate(), ItemStatus::InProgress, "c"),
            message(session, ItemStatus::InProgress, "d"),
        ];
        snapshot(&store, items, cx);
        events.borrow_mut().clear();

        store.update(cx, |store, cx| {
            let ended = ThreadEvent::SessionEnded {
                session_id: session,
                reason: EndReason::Stopped,
                at: Timestamp(0),
            };
            store.apply_event(Seq(11), &ended, cx);
        });
        assert_eq!(
            *events.borrow(),
            [
                ThreadStoreEvent::ItemChanged { index: 0 },
                ThreadStoreEvent::ItemChanged { index: 3 },
            ]
        );
    }

    #[gpui::test]
    fn subagent_items_say_whose_they_are(cx: &mut TestAppContext) {
        let (store, events) = store(cx);
        let session = SessionId::generate();
        let call = ItemId::generate();
        snapshot(&store, vec![], cx);
        events.borrow_mut().clear();

        let item = message(session, ItemStatus::InProgress, "");
        let subagent = Subagent::new(call, session, TurnId::generate());
        store.update(cx, |store, cx| {
            store.apply_event(Seq(11), &ThreadEvent::SubagentUpdated(subagent), cx);
            let started = ThreadEvent::SubagentItem {
                call,
                item: item.clone(),
            };
            store.apply_event(Seq(12), &started, cx);
            let delta = ThreadDelta::Text {
                item_id: item.id,
                text: "Hi".into(),
            };
            store.apply_delta(&delta, cx);
            let ended = ThreadEvent::SessionEnded {
                session_id: session,
                reason: EndReason::Stopped,
                at: Timestamp(0),
            };
            store.apply_event(Seq(13), &ended, cx);
        });
        let of = |change| ThreadStoreEvent::Subagent { call, change };
        assert_eq!(
            *events.borrow(),
            [
                of(SubagentChange::Status),
                of(SubagentChange::ItemsInserted { range: 0..1 }),
                of(SubagentChange::ItemChanged { index: 0 }),
                of(SubagentChange::ItemChanged { index: 0 }),
                of(SubagentChange::Status),
            ]
        );
    }

    #[gpui::test]
    fn gap_resubscribes_once(cx: &mut TestAppContext) {
        let (store, _) = store(cx);
        snapshot(&store, vec![], cx);
        store.update(cx, |store, cx| {
            let started = || {
                ThreadEvent::ItemStarted(message(SessionId::generate(), ItemStatus::InProgress, ""))
            };
            assert_eq!(store.apply_event(Seq(12), &started(), cx), Some(Seq(10)));
            assert_eq!(store.apply_event(Seq(13), &started(), cx), None);
            assert_eq!(store.apply_event(Seq(11), &started(), cx), None);
            assert_eq!(store.apply_event(Seq(13), &started(), cx), Some(Seq(11)));
            assert_eq!(store.subscribe_since(), Some(Seq(11)));
        });
    }
}
