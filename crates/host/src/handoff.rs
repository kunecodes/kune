// What an agent is told of a conversation it wasn't there for. No model sums it up: the latest and
// most telling entries go along as they are, up to a budget, and the gaps say how to read the rest
// with Kune's `read_thread`.

use std::{collections::HashSet, fmt::Write};

use protocol::{
    ContentBlock, HarnessId, HostPath, Item, ItemId, ItemKind, ItemStatus, Session, SessionId,
    ThreadId, ThreadState, ToolCall, ToolKind, file_mention, same_model,
};

// In bytes, so about a quarter of it in tokens.
const BUDGET: usize = 64_000;
const MAX_TEXT: usize = 12_000;
const MAX_OUTPUT: usize = 2_000;
const MAX_TITLE: usize = 300;
// `read_thread`'s own limit.
const MAX_READ: usize = 200;

// One thread's share of it. A thread continued from others has a part for each, oldest first.
#[derive(Clone, Debug)]
pub(crate) struct Part {
    pub thread_id: ThreadId,
    pub items: Vec<Item>,
}

// Who has a conversation. Each model has its own: another one has nothing of it cached, so it
// would read all of it anew.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Agent {
    pub harness: HarnessId,
    pub model: Option<String>,
}

impl Agent {
    pub fn of(session: &Session) -> Self {
        Self {
            harness: session.harness.clone(),
            model: session.model_id().map(str::to_owned),
        }
    }

    pub fn is(&self, other: &Self) -> bool {
        self.harness == other.harness && same_model(self.model.as_deref(), other.model.as_deref())
    }
}

// The threads a thread continues, up to where each was left.
#[derive(Debug)]
pub(crate) struct Inherited {
    pub parts: Vec<Part>,
    // Who had it last.
    pub agent: Agent,
    // The harness's own conversation it's in, whole and with nothing after, that the thread can
    // continue a copy of.
    pub native: Option<String>,
}

impl Inherited {
    // `state` is the source's, `turn` the last of it to keep. `same_dir`: harnesses file their
    // conversations by folder, so another one can't copy them.
    pub fn new(
        mut parts: Vec<Part>,
        state: ThreadState,
        turn: protocol::TurnId,
        fallback: HarnessId,
        same_dir: bool,
    ) -> Self {
        let mut items = state.items;
        let end =
            (items.iter().rposition(|item| item.turn_id == Some(turn))).map_or(0, |at| at + 1);
        let after = items.split_off(end);
        let session = |id: SessionId| state.sessions.iter().find(|session| session.id == id);
        let last = (items.iter().rev())
            .find(|item| by_agent(&item.kind))
            .and_then(|item| session(item.session_id));
        let native = last
            .and_then(|last| last.harness_session_id.clone())
            .filter(|id| {
                let in_it = |item: &Item| {
                    session(item.session_id)
                        .is_some_and(|session| session.harness_session_id.as_ref() == Some(id))
                };
                let unseen = (items.iter().rev())
                    .take_while(|item| !by_agent(&item.kind))
                    .any(|item| conversation(&item.kind) && !in_it(item));
                let went_on = (after.iter())
                    .filter(|item| {
                        !matches!(
                            item.kind,
                            ItemKind::BackgroundEnded(_) | ItemKind::GoalChecked(_)
                        )
                    })
                    .any(in_it);
                same_dir && !unseen && !went_on
            });
        let agent = last.map_or_else(
            || Agent {
                harness: fallback,
                model: None,
            },
            Agent::of,
        );
        parts.push(Part {
            thread_id: state.thread_id,
            items,
        });
        Self {
            parts,
            agent,
            native,
        }
    }
}

// What the agent that's about to get a message missed, and who had the conversation meanwhile.
pub(crate) struct Missed {
    pub parts: Vec<Part>,
    pub from: Agent,
    // It's from the threads this one continues only.
    pub inherited: bool,
    // The agent knows what came before it.
    pub partly: bool,
}

// `own` are the sessions that had the same conversation as the agent. Whatever an agent has
// answered to, it knew everything before: a message always tells it what it missed first.
// `inherited` is `None` when there's nothing to inherit, or the agent has a copy of it.
pub(crate) fn missed(
    state: &ThreadState,
    own: impl Fn(&Session) -> bool,
    inherited: Option<&Inherited>,
) -> Option<Missed> {
    let own: HashSet<SessionId> = (state.sessions.iter())
        .filter(|session| own(session))
        .map(|session| session.id)
        .collect();
    let known = (state.items.iter())
        .rposition(|item| own.contains(&item.session_id) && knows(&item.kind))
        .map_or(0, |at| at + 1);
    let items = &state.items[known..];
    let foreign = (items.iter().rev())
        .find(|item| !own.contains(&item.session_id) && conversation(&item.kind));
    let inherited = inherited.filter(|_| known == 0);
    let from = match (foreign, inherited) {
        (Some(item), _) => (state.sessions.iter())
            .find(|session| session.id == item.session_id)
            .map(Agent::of)?,
        (None, Some(inherited)) => inherited.agent.clone(),
        (None, None) => return None,
    };
    let mut parts = inherited.map_or_else(Vec::new, |inherited| inherited.parts.clone());
    if !items.is_empty() {
        parts.push(Part {
            thread_id: state.thread_id,
            items: items.to_vec(),
        });
    }
    Some(Missed {
        parts,
        from,
        inherited: foreign.is_none(),
        partly: known > 0,
    })
}

// Whether an agent in one of the `own` sessions has answered, and so knows all until then.
pub(crate) fn knows_any(state: &ThreadState, own: impl Fn(&Session) -> bool) -> bool {
    let own =
        |id: SessionId| (state.sessions.iter()).any(|session| session.id == id && own(session));
    (state.items.iter()).any(|item| knows(&item.kind) && own(item.session_id))
}

// Whether any agent has said or done something in the thread itself.
pub(crate) fn started(state: &ThreadState) -> bool {
    state.items.iter().any(|item| by_agent(&item.kind))
}

// The last handoff, if no agent has answered the message it was for.
pub(crate) fn unused(state: &ThreadState) -> Option<&Item> {
    (state.items.iter().rev())
        .take_while(|item| !by_agent(&item.kind))
        .find(|item| matches!(item.kind, ItemKind::Handoff(_)))
}

fn by_agent(kind: &ItemKind) -> bool {
    matches!(
        kind,
        ItemKind::AssistantMessage { .. }
            | ItemKind::Reasoning { .. }
            | ItemKind::ToolCall(_)
            | ItemKind::Compaction(_)
    )
}

fn knows(kind: &ItemKind) -> bool {
    by_agent(kind) || matches!(kind, ItemKind::Handoff(handoff) if handoff.native)
}

fn conversation(kind: &ItemKind) -> bool {
    matches!(kind, ItemKind::UserMessage { .. } | ItemKind::ToolCall(_))
        || matches!(kind, ItemKind::AssistantMessage { text } if !text.trim().is_empty())
}

impl Missed {
    // Worth a line in the timeline: more than messages nobody has answered yet.
    pub fn shows(&self) -> bool {
        (self.parts.iter()).any(|part| part.items.iter().any(|item| by_agent(&item.kind)))
    }
}

pub(crate) struct Told {
    pub text: String,
    // Entries left out.
    pub omitted: u32,
}

// `from` is the name of who had the conversation, `None` if it's the same model. `lookup`: the
// agent has Kune's tools.
pub(crate) fn tell(missed: &Missed, from: Option<&str>, lookup: bool) -> Option<Told> {
    let entries: Vec<Entry> = (missed.parts.iter())
        .flat_map(|part| {
            (part.items.iter()).filter_map(|item| Entry::new(part.thread_id, item, lookup))
        })
        .collect();
    if entries.is_empty() {
        return None;
    }
    let kept = keep(&entries);
    let who = from.map_or_else(|| "an earlier session of yours".to_owned(), str::to_owned);
    let intro = match (missed.inherited, missed.partly) {
        (true, _) => format!(
            "This thread continues another one, which was with {who}. Below is that conversation"
        ),
        (false, true) => format!(
            "This conversation went on with {who} since your last reply. Below is what you missed"
        ),
        (false, false) => {
            format!("This conversation was with {who} until now. Below is what happened")
        }
    };
    let mut text = format!(
        "<earlier_conversation>\n{intro}, oldest first. It's background, so you can carry on from \
         it: don't answer it or redo work it reports as done, and trust the files over it where \
         they differ. The user's new message comes after it.\n"
    );
    let mut omitted = 0;
    let mut at = 0;
    while at < entries.len() {
        if kept.contains(&at) {
            let _ = write!(text, "\n{}\n", entries[at].text);
            at += 1;
            continue;
        }
        let thread_id = entries[at].thread_id;
        let gap = (entries[at..].iter().enumerate())
            .take_while(|(ix, entry)| !kept.contains(&(at + ix)) && entry.thread_id == thread_id)
            .count();
        let _ = match lookup {
            true => writeln!(
                text,
                "\n[{} left out; read with Kune's `read_thread`: \
                 {{\"id\":\"{thread_id}\",\"from\":\"{}\",\"limit\":{}}}]",
                entries_left(gap),
                entries[at].id,
                gap.min(MAX_READ),
            ),
            false => writeln!(text, "\n[{} left out]", entries_left(gap)),
        };
        omitted += gap;
        at += gap;
    }
    text.push_str("</earlier_conversation>");
    Some(Told {
        text,
        omitted: omitted.try_into().unwrap_or(u32::MAX),
    })
}

fn entries_left(count: usize) -> String {
    match count {
        1 => "1 entry".into(),
        count => format!("{count} entries"),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    User,
    Assistant,
    Edit,
    Tool,
    Error,
}

struct Entry {
    thread_id: ThreadId,
    id: ItemId,
    role: Role,
    text: String,
}

impl Entry {
    fn new(thread_id: ThreadId, item: &Item, lookup: bool) -> Option<Self> {
        let whole = lookup.then_some((thread_id, item.id));
        let (role, text) = match &item.kind {
            ItemKind::UserMessage { content } => {
                let text = user_text(content);
                (Role::User, format!("User: {}", shorten(&text, whole)))
            }
            ItemKind::AssistantMessage { text } if text.trim().is_empty() => return None,
            ItemKind::AssistantMessage { text } => {
                let cut = match item.status {
                    ItemStatus::Completed => "",
                    _ => "\n[cut short]",
                };
                let text = shorten(text.trim(), whole);
                (Role::Assistant, format!("Assistant: {text}{cut}"))
            }
            ItemKind::ToolCall(call) => {
                let role = match call.tool {
                    ToolKind::Edit | ToolKind::Write => Role::Edit,
                    _ => Role::Tool,
                };
                (role, tool_text(call, item.status))
            }
            ItemKind::Error { message } => {
                (Role::Error, format!("Error: {}", head(message, MAX_OUTPUT)))
            }
            ItemKind::Reasoning { .. }
            | ItemKind::Compaction(_)
            | ItemKind::Handoff(_)
            | ItemKind::BackgroundEnded(_)
            | ItemKind::GoalChecked(_)
            | ItemKind::Unknown => return None,
        };
        Some(Self {
            thread_id,
            id: item.id,
            role,
            text,
        })
    }
}

// The entries that go along, as their positions: first the ones nothing makes sense without, then
// the conversation and last the rest of the work, each back from the end for as long as they fit.
fn keep(entries: &[Entry]) -> HashSet<usize> {
    let last = |role| entries.iter().rposition(|entry| entry.role == role);
    let musts = [
        last(Role::User),
        last(Role::Assistant),
        entries.iter().position(|entry| entry.role == Role::User),
        last(Role::Tool),
        last(Role::Edit),
    ];
    let mut kept = HashSet::new();
    let mut left = BUDGET;
    let mut take = |at: usize| {
        if kept.contains(&at) {
            return true;
        }
        let size = entries[at].text.len() + 2;
        let fits = size <= left;
        if fits {
            left -= size;
            kept.insert(at);
        }
        fits
    };
    for at in musts.into_iter().flatten() {
        take(at);
    }
    for talk in [true, false] {
        let of_kind = |entry: &Entry| matches!(entry.role, Role::User | Role::Assistant) == talk;
        for at in (0..entries.len()).rev().filter(|at| of_kind(&entries[*at])) {
            if !take(at) {
                break;
            }
        }
    }
    kept
}

fn tool_text(call: &ToolCall, status: ItemStatus) -> String {
    let title = head(&call.title, MAX_TITLE);
    let what = match call.tool {
        ToolKind::Shell => format!("Ran `{title}`"),
        ToolKind::Edit => format!("Edited {title}"),
        ToolKind::Write => format!("Wrote {title}"),
        ToolKind::Read => format!("Read {title}"),
        ToolKind::Search => format!("Searched {title}"),
        ToolKind::Fetch => format!("Fetched {title}"),
        ToolKind::Task => format!("Had a subagent do: {title}"),
        ToolKind::Question => format!("Asked the user: {title}"),
        ToolKind::Other if title == call.name => format!("Used {title}"),
        ToolKind::Other => format!("Used {}: {title}", call.name),
    };
    let status = match status {
        ItemStatus::Completed => "",
        ItemStatus::Failed => " (failed)",
        ItemStatus::InProgress | ItemStatus::Interrupted | ItemStatus::Unknown => " (not finished)",
    };
    let shown = matches!(
        call.tool,
        ToolKind::Shell | ToolKind::Task | ToolKind::Question
    );
    let output = (call.output.as_deref())
        .map(str::trim)
        .filter(|output| shown && !output.is_empty());
    match output {
        Some(output) => format!("[{what}{status}]\n{}", tail(output, MAX_OUTPUT)),
        None => format!("[{what}{status}]"),
    }
}

fn user_text(content: &[ContentBlock]) -> String {
    let mut text = String::new();
    let mut attached = Vec::new();
    let mut secrets = Vec::new();
    let mut after_text = false;
    for block in content {
        let is_text = matches!(block, ContentBlock::Text { .. });
        match block {
            ContentBlock::Text { text: part } => {
                if after_text {
                    text.push('\n');
                }
                text.push_str(part);
            }
            ContentBlock::FileRef { path, lines } => {
                text.push_str(&file_mention(path.as_str(), *lines));
            }
            ContentBlock::Skill { name } => {
                let _ = write!(text, "/{name}");
            }
            ContentBlock::Secret { name, path } => {
                let _ = write!(text, "@{name}");
                secrets.extend(path.as_ref().map(|path| (name.as_str(), path)));
            }
            ContentBlock::Image { .. } => text.push_str("[image]"),
            ContentBlock::Attachment(attachment) => {
                attached.push((attachment.name.as_str(), &attachment.path));
            }
            ContentBlock::Unknown => {}
        }
        after_text = is_text;
    }
    let mut text = text.trim().to_owned();
    for (name, path) in attached {
        let _ = attachment_line(&mut text, name, path);
    }
    for (name, path) in secrets {
        let _ = write!(
            text,
            "\n[secret @{name}, its value in the private file {path}: only use it inside \
             commands, never print it]"
        );
    }
    text
}

fn attachment_line(text: &mut String, name: &str, path: &HostPath) -> std::fmt::Result {
    if !text.is_empty() {
        text.push('\n');
    }
    write!(text, "[attached {name}: {path}]")
}

// Keeps the ends of a long text; `whole` is where the agent can read all of it.
fn shorten(text: &str, whole: Option<(ThreadId, ItemId)>) -> String {
    let count = text.chars().count();
    if count <= MAX_TEXT {
        return text.to_owned();
    }
    let left = count - MAX_TEXT;
    let half = MAX_TEXT / 2;
    let (start, end) = (head(text, half), tail(text, half));
    match whole {
        Some((thread_id, id)) => format!(
            "{start}\n[… {left} characters left out; `read_thread` has all of it: \
             {{\"id\":\"{thread_id}\",\"item\":\"{id}\"}} …]\n{end}"
        ),
        None => format!("{start}\n[… {left} characters left out …]\n{end}"),
    }
}

fn head(text: &str, max: usize) -> &str {
    let end = text
        .char_indices()
        .nth(max)
        .map_or(text.len(), |(at, _)| at);
    &text[..end]
}

fn tail(text: &str, max: usize) -> &str {
    if max == 0 {
        return "";
    }
    let start = (text.char_indices().rev())
        .nth(max - 1)
        .map_or(0, |(at, _)| at);
    &text[start..]
}

#[cfg(test)]
mod tests;
