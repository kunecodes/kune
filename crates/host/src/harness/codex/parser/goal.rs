use protocol::{Goal, GoalCheck, GoalVerdict};
use serde::Deserialize;

use super::*;
use crate::harness::process::Lookup;

// Codex starts the next turn within half a second, if it does.
const NEXT_TURN: Duration = Duration::from_secs(3);
const NO_GOAL: &str = "No goal is set.";

// The goal of Codex's thread. Codex works on an active one in turn after turn, each started as the
// last one ends, or as the thread is resumed. For Kune that's one turn, and between turns of its
// own the goal is kept paused, or Codex would start working by itself.
pub(super) struct Pursued {
    goal: Goal,
    status: Status,
    took: Option<u64>,
    // How it ended in this turn, told once the turn is over.
    verdict: Option<GoalVerdict>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Status {
    Active,
    Paused,
    Blocked,
    UsageLimited,
    BudgetLimited,
    Complete,
    #[serde(other)]
    Unknown,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadGoal {
    objective: String,
    status: Status,
    #[serde(default)]
    time_used_seconds: u64,
    // In seconds.
    created_at: i64,
}

impl Pursued {
    pub(super) fn is_active(&self) -> bool {
        self.status == Status::Active
    }

    fn can_go_on(&self) -> bool {
        !matches!(self.status, Status::BudgetLimited | Status::Complete)
    }
}

impl Parser {
    // Codex names the turn this starts only as it starts it.
    pub(super) fn set_goal(&mut self, objective: &str, actions: &mut Actions) {
        if objective.is_empty() {
            let text = match &self.goal {
                Some(pursued) => format!("The goal is: {}", pursued.goal.condition),
                None => format!("{NO_GOAL} Write what to reach after `/goal`."),
            };
            return self.reply_as_codex(text, actions);
        }
        let mut settings = self.turn_settings();
        settings["threadId"] = json!(self.thread_id);
        self.request(Request::Other, "thread/settings/update", settings, actions);
        let params = json!({
            "threadId": self.thread_id,
            "objective": objective,
            "status": "active",
            "origin": "user",
        });
        self.request(Request::SetGoal, "thread/goal/set", params, actions);
    }

    pub(super) fn goal_cleared_by_message(&mut self, actions: &mut Actions) {
        let text = match &self.goal {
            Some(pursued) => format!("Goal cleared: {}", pursued.goal.condition),
            None => NO_GOAL.to_owned(),
        };
        self.drop_goal(actions);
        self.reply_as_codex(text, actions);
    }

    // Codex's own UI answers these, without a turn.
    fn reply_as_codex(&mut self, text: String, actions: &mut Actions) {
        let turn_id = self.turn(actions).id;
        let kind = ItemKind::AssistantMessage { text };
        let item = self.item(turn_id, ItemStatus::Completed, kind);
        actions.event(ThreadEvent::ItemCompleted(item));
        self.finish_turn(TurnOutcome::Completed, None, actions);
    }

    pub(super) fn clear_goal(&mut self) -> Actions {
        let mut actions = Actions::default();
        self.drop_goal(&mut actions);
        let stopped = self.interrupt();
        actions.stdin.extend(stopped.stdin);
        actions.outputs.extend(stopped.outputs);
        actions
    }

    pub(super) fn drop_goal(&mut self, actions: &mut Actions) {
        self.clearing = true;
        self.forget_goal(actions);
        self.send_clear(actions);
    }

    // Before the thread is ready there's nothing to clear it from.
    pub(super) fn send_clear(&mut self, actions: &mut Actions) {
        if self.clearing && self.thread_id.is_some() {
            let params = json!({ "threadId": self.thread_id, "origin": "user" });
            self.request(Request::ClearGoal, "thread/goal/clear", params, actions);
        }
    }

    pub(super) fn forget_goal(&mut self, actions: &mut Actions) {
        if self.goal.take().is_some() {
            self.report_goal(actions);
        }
    }

    fn report_goal(&self, actions: &mut Actions) {
        actions.event(ThreadEvent::GoalUpdated {
            session_id: self.session_id,
            goal: self.goal.as_ref().map(|pursued| pursued.goal.clone()),
        });
    }

    // Whether the thread to resume has an active goal, which Codex would go on with at once.
    pub(super) fn is_pursuing(result: &Value) -> bool {
        result["goal"]["status"] == "active"
    }

    pub(super) fn pause_goal(&mut self, kind: Request, thread_id: &str, actions: &mut Actions) {
        let params = json!({
            "threadId": thread_id,
            "status": "paused",
            "origin": "automatic",
        });
        self.request(kind, "thread/goal/set", params, actions);
    }

    // Once the user's turn runs: set active without one, the goal starts its own.
    pub(super) fn resume_goal(&mut self, actions: &mut Actions) {
        let paused =
            (self.goal.as_ref()).is_some_and(|pursued| !pursued.is_active() && pursued.can_go_on());
        if paused && self.turn.as_ref().is_some_and(|turn| !turn.interrupted) {
            let params = json!({
                "threadId": self.thread_id,
                "status": "active",
                "origin": "user",
            });
            self.request(Request::Other, "thread/goal/set", params, actions);
        }
    }

    pub(super) fn goal_updated(&mut self, goal: &Value, actions: &mut Actions) {
        // One on its way out can still be reported.
        if self.clearing {
            return;
        }
        let Ok(new) = ThreadGoal::deserialize(goal) else {
            tracing::debug!(%goal, "skipping an unreadable codex goal");
            return;
        };
        let started_at = Timestamp(new.created_at * 1000);
        if let Some(pursued) = &mut self.goal
            && pursued.goal.condition == new.objective
            && pursued.goal.started_at == started_at
        {
            pursued.took = Some(new.time_used_seconds * 1000);
            if pursued.status != new.status {
                pursued.status = new.status;
                pursued.verdict = match new.status {
                    Status::Complete => Some(GoalVerdict::Met),
                    Status::Blocked => Some(GoalVerdict::Blocked),
                    _ => None,
                };
            }
            if self.turn.is_none() && new.status == Status::Complete {
                self.forget_goal(actions);
            }
            return;
        }
        // Codex keeps one that's done.
        if new.status == Status::Complete {
            return self.forget_goal(actions);
        }
        self.goal = Some(Pursued {
            goal: Goal {
                condition: new.objective,
                started_at,
                checks: 0,
                reason: None,
            },
            status: new.status,
            took: None,
            verdict: None,
        });
        self.report_goal(actions);
    }

    // Codex's turn is over but the goal isn't reached, so its next one belongs to the same turn of
    // ours. If none comes, the turn ends after all.
    pub(super) fn await_next_turn(&mut self, codex_id: Option<&str>, actions: &mut Actions) {
        let Some(turn) = &mut self.turn else {
            return;
        };
        let ended = codex_id.unwrap_or_default().to_owned();
        turn.codex_id = None;
        turn.started = false;
        turn.between = Some(ended.clone());
        actions.lookup = Some(Lookup::new(async move {
            tokio::time::sleep(NEXT_TURN).await;
            Some(ended)
        }));
    }

    pub(super) fn next_turn_started(&mut self, actions: &mut Actions) {
        let Some(turn) = &mut self.turn else {
            return;
        };
        if turn.between.take().is_none() {
            return;
        }
        // It may well say the same again.
        turn.finals.clear();
        turn.error = None;
        let turn_id = turn.id;
        let Some(pursued) = &mut self.goal else {
            return;
        };
        pursued.goal.checks += 1;
        self.report_goal(actions);
        self.report_check(turn_id, GoalVerdict::NotMet, None, None, actions);
    }

    pub(super) fn no_next_turn(&mut self, ended: &str, actions: &mut Actions) {
        let Some(turn) = &mut self.turn else {
            return;
        };
        if turn.between.as_deref() != Some(ended) {
            return;
        }
        turn.between = None;
        if turn.interrupted {
            return self.finish_turn(TurnOutcome::Interrupted, None, actions);
        }
        let steers = std::mem::take(&mut turn.steers).concat();
        match steers.is_empty() {
            true => self.finish_turn(TurnOutcome::Completed, None, actions),
            false => self.start_turn(steers, actions),
        }
    }

    // How the goal ended with the turn, after everything said in it.
    pub(super) fn report_verdict(
        &mut self,
        turn_id: TurnId,
        outcome: TurnOutcome,
        actions: &mut Actions,
    ) {
        let Some(pursued) = &mut self.goal else {
            return;
        };
        match pursued.verdict.take() {
            Some(GoalVerdict::Met) => {
                let (checks, took) = (pursued.goal.checks + 1, pursued.took);
                self.report_check(turn_id, GoalVerdict::Met, took, Some(checks), actions);
                self.forget_goal(actions);
            }
            // A turn that failed blocks the goal too, and its error says why.
            Some(verdict) if outcome == TurnOutcome::Completed => {
                self.report_check(turn_id, verdict, None, None, actions);
            }
            _ => {}
        }
    }

    fn report_check(
        &self,
        turn_id: TurnId,
        verdict: GoalVerdict,
        duration_ms: Option<u64>,
        checks: Option<u32>,
        actions: &mut Actions,
    ) {
        let kind = ItemKind::GoalChecked(GoalCheck {
            verdict,
            reason: None,
            duration_ms,
            checks,
        });
        let item = self.item(turn_id, ItemStatus::Completed, kind);
        actions.event(ThreadEvent::ItemCompleted(item));
    }

    pub(super) fn rest_goal(&mut self, actions: &mut Actions) {
        let Some(pursued) = self.goal.as_mut().filter(|pursued| pursued.is_active()) else {
            return;
        };
        pursued.status = Status::Paused;
        if let Some(thread_id) = self.thread_id.clone() {
            self.pause_goal(Request::Other, &thread_id, actions);
        }
    }
}
