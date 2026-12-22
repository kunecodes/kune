use client::ThreadStore;
use protocol::{EndReason, ItemKind, ThreadStatus, TurnId};
use pulldown_cmark::{Event, Parser, TagEnd};
use ui::ToastKind;

use crate::Sound;

const MAX_DETAIL: usize = 160;

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Message {
    pub sound: Sound,
    pub body: String,
}

impl Message {
    fn new(sound: Sound, label: &str, detail: Option<String>) -> Self {
        let detail = detail.map(|detail| shortened(&detail));
        Self {
            sound,
            body: match detail.filter(|detail| !detail.is_empty()) {
                Some(detail) => format!("{label}: {detail}"),
                None => label.to_owned(),
            },
        }
    }

    pub fn toast_kind(&self) -> ToastKind {
        match self.sound {
            Sound::Done => ToastKind::Success,
            Sound::Failed => ToastKind::Error,
            Sound::Approval | Sound::Question | Sound::Pairing => ToastKind::Warning,
        }
    }
}

// What to say about a thread that got to `status`; `None` when that's nothing to tell. Without
// its store (the host went away meanwhile) there's no detail.
pub(crate) fn message(status: ThreadStatus, store: Option<&ThreadStore>) -> Option<Message> {
    match status {
        ThreadStatus::Idle => {
            if store.is_some_and(stopped) {
                return None;
            }
            let answer = store.and_then(last_answer);
            Some(Message::new(Sound::Done, "Finished", answer))
        }
        ThreadStatus::Errored => {
            let error = store.and_then(last_error);
            Some(Message::new(Sound::Failed, "Failed", error))
        }
        ThreadStatus::AwaitingApproval => {
            let approval = store.and_then(|store| store.pending_approvals().first());
            Some(match approval {
                Some(approval) if approval.secret.is_some() => Message::new(
                    Sound::Question,
                    "Needs a secret",
                    Some(approval.title.clone()),
                ),
                Some(approval) if !approval.questions.is_empty() => Message::new(
                    Sound::Question,
                    "Has a question",
                    Some(approval.questions[0].question.clone()),
                ),
                approval => Message::new(
                    Sound::Approval,
                    "Needs your approval",
                    approval.map(|approval| approval.title.clone()),
                ),
            })
        }
        ThreadStatus::Running | ThreadStatus::Unknown => None,
    }
}

// Its last turn was interrupted, or its session was stopped under it.
fn stopped(store: &ThreadStore) -> bool {
    // Turn IDs go up, and a withdrawn turn has no items: it's newer than the last one that does.
    let last = last_turn(store);
    let interrupted = (store.interrupted_turns().iter()).any(|turn| Some(*turn) >= last);
    let ended = (store.sessions().last())
        .and_then(|session| session.end_reason.as_ref())
        .is_some_and(|reason| matches!(reason, EndReason::Stopped | EndReason::Updated));
    interrupted || ended
}

fn last_turn(store: &ThreadStore) -> Option<TurnId> {
    store.items().iter().rev().find_map(|item| item.turn_id)
}

fn last_answer(store: &ThreadStore) -> Option<String> {
    let turn = last_turn(store)?;
    (store.items().iter().rev())
        .filter(|item| item.turn_id == Some(turn))
        .find_map(|item| match &item.kind {
            ItemKind::AssistantMessage { text } => Some(first_line(text)),
            _ => None,
        })
}

fn last_error(store: &ThreadStore) -> Option<String> {
    let turn = last_turn(store);
    let item = (store.items().iter().rev())
        .filter(|item| turn.is_none() || item.turn_id.is_none() || item.turn_id == turn)
        .find_map(|item| match &item.kind {
            ItemKind::Error { message } => Some(message.clone()),
            _ => None,
        });
    item.or_else(|| match &store.sessions().last()?.end_reason {
        Some(EndReason::Crashed { message, .. }) => message.clone(),
        _ => None,
    })
}

// The first paragraph or heading with any text, without its markdown.
fn first_line(markdown: &str) -> String {
    let mut line = String::new();
    for event in Parser::new(markdown) {
        match event {
            Event::Text(text) | Event::Code(text) => line.push_str(&text),
            Event::SoftBreak | Event::HardBreak => line.push(' '),
            Event::End(TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::Item)
                if !line.trim().is_empty() =>
            {
                break;
            }
            _ => {}
        }
    }
    line
}

fn shortened(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match text.char_indices().nth(MAX_DETAIL) {
        Some((end, _)) => format!("{}…", text[..end].trim_end()),
        None => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_lines_lose_their_markdown() {
        for (markdown, expected) in [
            (
                "**Done.** The `parser` works.\n\nMore.",
                "Done. The parser works.",
            ),
            ("## Summary\n\ntext", "Summary"),
            ("- one\n- two", "one"),
            (
                "See [the docs](https://a.b)\nfor more",
                "See the docs for more",
            ),
            ("", ""),
        ] {
            assert_eq!(first_line(markdown), expected);
        }
    }

    #[test]
    fn long_details_are_cut() {
        let cut = shortened(&"é ".repeat(300));
        assert!(cut.ends_with("é…"));
        assert!(cut.chars().count() <= MAX_DETAIL + 1);
        assert_eq!(shortened(" a\n  b "), "a b");
    }
}
