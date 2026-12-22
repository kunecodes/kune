use std::{
    fs::File,
    io::{BufRead, BufReader, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::Duration,
};

use protocol::{Goal, GoalVerdict};
use serde::Deserialize;

use super::{cli, wire::Line};
use crate::harness::recent::entries;

const SET: &str = "Goal set: ";
const CLEARED: &str = "Goal cleared: ";
const FEEDBACK: &str = "Stop hook feedback:\n[";

// Only the end of the log is read after a turn: the verdict is among its last lines.
const TAIL: u64 = 512 * 1024;
// Claude writes the verdict before the turn's `result`; the later tries are for a slow disk.
const TRIES: [Duration; 4] = [
    Duration::ZERO,
    Duration::from_millis(100),
    Duration::from_millis(300),
    Duration::from_millis(600),
];

// An `attachment` line of a session's log. Claude prints a check that finds the goal not met, but
// how the goal ended is only here.
#[derive(Clone, PartialEq, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Status {
    pub condition: String,
    #[serde(default)]
    pub met: bool,
    // It can't be met.
    #[serde(default)]
    pub failed: bool,
    // Not a check: the goal was set, or with `met`, cleared.
    #[serde(default)]
    pub sentinel: bool,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub iterations: Option<u32>,
    #[serde(default)]
    pub duration_ms: Option<u64>,
}

impl Status {
    pub fn is_over(&self) -> bool {
        self.met || self.failed
    }

    pub fn verdict(&self) -> Option<GoalVerdict> {
        match self {
            Self { sentinel: true, .. } => None,
            Self { met: true, .. } => Some(GoalVerdict::Met),
            Self { failed: true, .. } => Some(GoalVerdict::Impossible),
            _ => Some(GoalVerdict::NotMet),
        }
    }
}

#[derive(PartialEq, Debug)]
pub(super) enum Said<'a> {
    Set(&'a str),
    Cleared,
}

// What Claude answers `/goal` with, before it starts working.
pub(super) fn said(answer: &str) -> Option<Said<'_>> {
    if let Some(condition) = answer.strip_prefix(SET) {
        return Some(Said::Set(condition.trim()));
    }
    answer.starts_with(CLEARED).then_some(Said::Cleared)
}

// The condition and why it isn't met, from what Claude is told to go on with.
pub(super) fn not_met<'a>(told: &'a str, goal: Option<&Goal>) -> Option<(&'a str, &'a str)> {
    let told = told.strip_prefix(FEEDBACK)?;
    // The condition can have the brackets too.
    let known = goal.and_then(|goal| {
        let reason = told.strip_prefix(&*goal.condition)?.strip_prefix("]: ")?;
        Some((&told[..goal.condition.len()], reason))
    });
    let (condition, reason) = known.or_else(|| told.split_once("]: "))?;
    Some((condition, reason.trim()))
}

// The goal a conversation still has when it's resumed or copied.
pub(super) async fn active(conversation: String) -> Option<String> {
    let line = read(conversation, None).await?;
    status(&line).filter(|status| !status.is_over())?;
    Some(line)
}

// How the goal ended with the last turn, if it did.
pub(super) async fn verdict(conversation: String) -> Option<String> {
    for wait in TRIES {
        tokio::time::sleep(wait).await;
        if let Some(line) = read(conversation.clone(), Some(TAIL)).await
            && status(&line).is_some_and(|status| status.is_over())
        {
            return Some(line);
        }
    }
    None
}

async fn read(conversation: String, tail: Option<u64>) -> Option<String> {
    let find = move || last(&find_log(&cli::config_dir()?, &conversation)?, tail);
    tokio::task::spawn_blocking(find).await.ok().flatten()
}

// Its folder is named after the one it ran in, in a way that's Claude's own.
fn find_log(config: &Path, conversation: &str) -> Option<PathBuf> {
    let name = format!("{conversation}.jsonl");
    (entries(&config.join("projects")).into_iter())
        .map(|project| project.join(&name))
        .find(|log| log.is_file())
}

fn last(log: &Path, tail: Option<u64>) -> Option<String> {
    let mut file = File::open(log).ok()?;
    if let Some(tail) = tail {
        let len = file.metadata().ok()?.len();
        file.seek(SeekFrom::Start(len.saturating_sub(tail))).ok()?;
    }
    let mut file = BufReader::new(file);
    let mut line = Vec::new();
    let mut last = None;
    while file.read_until(b'\n', &mut line).ok()? > 0 {
        // Most lines have no goal, and some are megabytes.
        if let Ok(text) = std::str::from_utf8(&line)
            && text.contains("\"goal_status\"")
            && status(text).is_some()
        {
            last = Some(text.trim_end().to_owned());
        }
        line.clear();
    }
    last
}

fn status(line: &str) -> Option<Status> {
    match serde_json::from_str(line).ok()? {
        Line::Attachment { attachment } => attachment.goal(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use serde_json::json;

    use super::*;

    fn line(status: serde_json::Value) -> String {
        let mut attachment = json!({ "type": "goal_status", "condition": "It works" });
        (attachment.as_object_mut().unwrap()).extend(status.as_object().unwrap().clone());
        json!({ "type": "attachment", "attachment": attachment }).to_string()
    }

    #[test]
    fn the_last_status_in_the_log_counts() {
        let config = tempfile::tempdir().unwrap();
        let project = config.path().join("projects/-code-app");
        fs::create_dir_all(&project).unwrap();
        fs::create_dir_all(config.path().join("projects/other")).unwrap();
        assert_eq!(find_log(config.path(), "a"), None);

        let log = project.join("a.jsonl");
        let set = line(json!({ "met": false, "sentinel": true }));
        let met = line(json!({ "met": true, "reason": "Yes" }));
        let quoted = json!({ "type": "user", "text": "\"goal_status\"" }).to_string();
        let other = json!({ "type": "attachment", "attachment": { "type": "file" } }).to_string();
        fs::write(
            &log,
            [&*set, &met, "not json", &quoted, &other, ""].join("\n"),
        )
        .unwrap();
        assert_eq!(find_log(config.path(), "a"), Some(log.clone()));
        assert_eq!(last(&log, None), Some(met.clone()));

        let short = (quoted.len() + other.len() + 2) as u64;
        assert_eq!(last(&log, Some(short)), None, "cut off");
        assert_eq!(last(&log, Some(TAIL)), Some(met));

        fs::write(&log, "{}\n").unwrap();
        assert_eq!(last(&log, None), None);
    }

    #[test]
    fn the_reason_is_what_follows_the_condition() {
        let goal = Goal {
            condition: "a[0]: is 1".into(),
            started_at: protocol::Timestamp(0),
            checks: 0,
            reason: None,
        };
        let told = "Stop hook feedback:\n[a[0]: is 1]: It's 2.";
        assert_eq!(not_met(told, Some(&goal)), Some(("a[0]: is 1", "It's 2.")));
        let told = "Stop hook feedback:\n[Tests pass]: One fails: b.";
        assert_eq!(not_met(told, None), Some(("Tests pass", "One fails: b.")));
        assert_eq!(
            not_met(told, Some(&goal)),
            Some(("Tests pass", "One fails: b."))
        );
        assert_eq!(not_met("Something else", None), None);
    }
}
