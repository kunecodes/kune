use std::{
    collections::{HashMap, HashSet},
    ops::Range,
};

use protocol::{
    Handoff, HandoffReason, Item, ItemId, ItemKind, ItemStatus, ToolCall, ToolKind, TurnChanges,
    TurnId,
};

use crate::tools;

/// What a click opens or closes, kept across re-renders and folds.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Fold {
    Item(ItemId),
    Tool(ItemId),
    /// What an open tool call's card cuts short.
    More(ItemId),
    /// A run, by its first item.
    Run(ItemId),
    /// A finished turn's work behind "Worked for".
    Turn(TurnId),
    // The files a finished turn changed.
    Changes(TurnId),
    // The diff of one of those, by its place among them.
    File(TurnId, usize),
}

// Each fold starts closed, or open for tool calls and runs while `expand_tool_calls` is on;
// a click flips it.
pub(crate) struct Folds {
    flipped: HashSet<Fold>,
    tools_open: bool,
}

impl Folds {
    pub fn new(tools_open: bool) -> Self {
        Self {
            flipped: HashSet::new(),
            tools_open,
        }
    }

    pub fn is_open(&self, fold: &Fold) -> bool {
        self.flipped.contains(fold) != self.starts_open(fold)
    }

    fn starts_open(&self, fold: &Fold) -> bool {
        self.tools_open && matches!(fold, Fold::Tool(_) | Fold::Run(_))
    }

    pub fn toggle(&mut self, fold: Fold) -> bool {
        if !self.flipped.remove(&fold) {
            self.flipped.insert(fold);
        }
        self.is_open(&fold)
    }

    // Forgets clicks on tool calls and runs, so they all show the new default.
    pub fn set_tools_open(&mut self, open: bool) -> bool {
        if self.tools_open == open {
            return false;
        }
        self.tools_open = open;
        (self.flipped).retain(|fold| !matches!(fold, Fold::Tool(_) | Fold::Run(_)));
        true
    }

    pub fn open_turns(&self) -> impl Iterator<Item = Fold> + '_ {
        (self.flipped.iter())
            .filter(|fold| matches!(fold, Fold::Turn(_)))
            .copied()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum RunKind {
    /// Reads, searches and fetches.
    Explored,
    /// Edits and writes.
    Edits,
    Commands,
}

/// One row of the timeline: an item, or several folded into one.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum Block {
    Item(usize),
    Run {
        kind: RunKind,
        items: Range<usize>,
    },
    Worked {
        turn: TurnId,
        items: Range<usize>,
    },
    // The message on its way, after all the items: the thread doesn't have it yet.
    Echo(usize),
    // Under a running turn, after all the items.
    Status(usize),
    Interrupted(usize),
    // Under the first message of a thread that got a worktree, from while it's being made.
    Worktree(usize),
    // Under a finished turn that changed files, before its footer.
    Changes {
        turn: TurnId,
        at: usize,
        changes: TurnChanges,
    },
    // Under a finished turn's answer: the messages after its last bit of work.
    Footer {
        turn: TurnId,
        answer: Range<usize>,
    },
    // First in a thread that continues another.
    Source,
}

impl Block {
    pub fn items(&self) -> Range<usize> {
        match self {
            Block::Item(ix) => *ix..*ix + 1,
            Block::Run { items, .. } | Block::Worked { items, .. } => items.clone(),
            Block::Echo(at)
            | Block::Status(at)
            | Block::Interrupted(at)
            | Block::Worktree(at)
            | Block::Changes { at, .. } => *at..*at,
            Block::Footer { answer, .. } => answer.clone(),
            Block::Source => 0..0,
        }
    }
}

/// The timeline's rows. Back-to-back calls of a kind fold into one: reads, searches and
/// fetches, edits and writes, and commands, except that a running command keeps its own row.
/// A finished turn's work up to its last answer folds behind "Worked for", which `open` can
/// open. Plumbing has no rows, nor do thoughts without `reasoning`. `working` are the calls
/// whose subagents still run, `changes` what finished turns changed.
pub(crate) fn blocks(
    items: &[Item],
    active: Option<TurnId>,
    interrupted: &HashSet<TurnId>,
    open: &HashSet<Fold>,
    working: &HashSet<ItemId>,
    changes: &HashMap<TurnId, TurnChanges>,
    reasoning: bool,
) -> Vec<Block> {
    let shown = |item: &Item| match &item.kind {
        ItemKind::Reasoning { .. } => reasoning,
        ItemKind::ToolCall(call) => !is_plumbing(call),
        // `Block::Source` says it.
        ItemKind::Handoff(Handoff { reason, .. }) => *reason != HandoffReason::Forked,
        _ => true,
    };
    let mut blocks = Vec::new();
    let mut start = 0;
    while start < items.len() {
        let turn = items[start].turn_id;
        let end = (start + 1..items.len())
            .find(|&ix| turn.is_none() || items[ix].turn_id != turn)
            .unwrap_or(items.len());
        match turn.filter(|turn| Some(*turn) != active) {
            Some(turn) => {
                let kept = |item: &Item| stays_in_view(item, working);
                let after = (start..end)
                    .rev()
                    .take_while(|&ix| goes_under(&items[ix]))
                    .last()
                    .filter(|&ix| ix > start)
                    .unwrap_or(end);
                finished_turn(items, start..after, turn, open, &shown, &kept, &mut blocks);
                if let Some(changes) = changes.get(&turn).copied() {
                    let at = after;
                    blocks.push(Block::Changes { turn, at, changes });
                }
                footer(items, start..after, turn, &mut blocks);
                let last = &items[after - 1];
                let stopped = last.status == ItemStatus::Interrupted;
                let stopped_answer =
                    stopped && matches!(last.kind, ItemKind::AssistantMessage { .. });
                let stopped_compaction = stopped && matches!(last.kind, ItemKind::Compaction(_));
                if stopped_answer || (interrupted.contains(&turn) && !stopped_compaction) {
                    blocks.push(Block::Interrupted(after));
                }
                runs(items, after..end, &shown, &mut blocks);
            }
            None => runs(items, start..end, &shown, &mut blocks),
        }
        start = end;
    }
    if active.is_some() {
        blocks.push(Block::Status(items.len()));
    }
    blocks
}

// Something in the background can end while the answer is written, and a goal is checked right
// after it; that goes under the answer.
fn goes_under(item: &Item) -> bool {
    matches!(
        item.kind,
        ItemKind::BackgroundEnded(_) | ItemKind::GoalChecked(_)
    )
}

/// Claude Code loading its own tools' definitions, which says nothing about the work.
pub(crate) fn is_plumbing(call: &ToolCall) -> bool {
    call.name == "ToolSearch"
}

/// What a finished turn's fold leaves in view: messages sent while it worked, images the
/// agent showed, and subagents still working.
pub(crate) fn stays_in_view(item: &Item, working: &HashSet<ItemId>) -> bool {
    matches!(item.kind, ItemKind::UserMessage { .. })
        || working.contains(&item.id)
        || tools::shown_image(item).is_some()
}

fn footer(items: &[Item], turn_items: Range<usize>, turn: TurnId, blocks: &mut Vec<Block>) {
    let Some(start) = (turn_items.clone())
        .rev()
        .take_while(|&ix| matches!(items[ix].kind, ItemKind::AssistantMessage { .. }))
        .last()
    else {
        return;
    };
    let answer = start..turn_items.end;
    let said = items[answer.clone()].iter().any(
        |item| matches!(&item.kind, ItemKind::AssistantMessage { text } if !text.trim().is_empty()),
    );
    if said {
        blocks.push(Block::Footer { turn, answer });
    }
}

fn finished_turn(
    items: &[Item],
    turn_items: Range<usize>,
    turn: TurnId,
    open: &HashSet<Fold>,
    shown: &dyn Fn(&Item) -> bool,
    kept: &dyn Fn(&Item) -> bool,
    blocks: &mut Vec<Block>,
) {
    // A compaction before the work stays out of the fold, with the message that set it off.
    let work_start = (turn_items.clone())
        .find(|&ix| {
            !matches!(
                items[ix].kind,
                ItemKind::UserMessage { .. } | ItemKind::Compaction(_)
            )
        })
        .unwrap_or(turn_items.end);
    let answer = (work_start..turn_items.end)
        .rev()
        .find(|&ix| matches!(items[ix].kind, ItemKind::AssistantMessage { .. }));
    let work = match answer {
        Some(answer) => work_start..answer,
        None => work_start..work_start,
    };
    let worked = items[work.clone()].iter().any(|item| {
        shown(item)
            && !kept(item)
            && matches!(
                item.kind,
                ItemKind::ToolCall(_) | ItemKind::Reasoning { .. }
            )
    });
    if !worked {
        runs(items, turn_items, shown, blocks);
        return;
    }
    runs(items, turn_items.start..work.start, shown, blocks);
    blocks.push(Block::Worked {
        turn,
        items: work.clone(),
    });
    if open.contains(&Fold::Turn(turn)) {
        runs(items, work.clone(), shown, blocks);
    } else {
        let kept = work.clone().filter(|&ix| kept(&items[ix]));
        blocks.extend(kept.map(Block::Item));
    }
    runs(items, work.end..turn_items.end, shown, blocks);
}

fn runs(
    items: &[Item],
    range: Range<usize>,
    shown: &dyn Fn(&Item) -> bool,
    blocks: &mut Vec<Block>,
) {
    let mut ix = range.start;
    while ix < range.end {
        if !shown(&items[ix]) {
            ix += 1;
            continue;
        }
        let Some(kind) = run_kind(&items[ix]) else {
            blocks.push(Block::Item(ix));
            ix += 1;
            continue;
        };
        let stands_alone =
            |ix: usize| kind == RunKind::Commands && items[ix].status == ItemStatus::InProgress;
        if stands_alone(ix) {
            blocks.push(Block::Item(ix));
            ix += 1;
            continue;
        }
        // Hidden items in between don't end a run.
        let calls: Vec<usize> = (ix..range.end)
            .filter(|&next| shown(&items[next]))
            .take_while(|&next| run_kind(&items[next]) == Some(kind) && !stands_alone(next))
            .collect();
        let end = calls.last().map_or(ix + 1, |last| last + 1);
        if calls.len() >= 2 {
            blocks.push(Block::Run {
                kind,
                items: ix..end,
            });
        } else {
            blocks.extend(calls.into_iter().map(Block::Item));
        }
        ix = end;
    }
}

fn run_kind(item: &Item) -> Option<RunKind> {
    let ItemKind::ToolCall(call) = &item.kind else {
        return None;
    };
    match call.tool {
        ToolKind::Read | ToolKind::Search | ToolKind::Fetch => Some(RunKind::Explored),
        ToolKind::Edit | ToolKind::Write => Some(RunKind::Edits),
        ToolKind::Shell => Some(RunKind::Commands),
        ToolKind::Task | ToolKind::Question | ToolKind::Other => None,
    }
}

/// Where a list splice for a change from `old` to `new` blocks starts and ends: unchanged
/// blocks at both ends are kept, except `dirty` (an item index whose block must re-render)
/// and each changed block's neighbours, whose spacing depends on it.
pub(crate) fn splice(
    old: &[Block],
    new: &[Block],
    dirty: Option<usize>,
) -> Option<(Range<usize>, usize)> {
    let mut start = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    if start == old.len() && start == new.len() && dirty.is_none() {
        return None;
    }
    let dirty_block = dirty.and_then(|ix| new.iter().position(|block| block.items().end > ix));
    if let Some(block) = dirty_block {
        start = start.min(block);
    }
    start = start.saturating_sub(1);
    let room = (old.len() - start).min(new.len() - start);
    let mut kept = (old.iter().rev())
        .zip(new.iter().rev())
        .take(room)
        .take_while(|(a, b)| a == b)
        .count();
    if let Some(block) = dirty_block {
        kept = kept.min(new.len() - block - 1);
    }
    kept = kept.saturating_sub(1);
    Some((start..old.len() - kept, new.len() - kept - start))
}

#[cfg(test)]
mod tests {
    use protocol::SessionId;
    use serde_json::Value;

    use super::*;

    fn item(turn: Option<TurnId>, status: ItemStatus, kind: ItemKind) -> Item {
        Item::new(SessionId::from_uuid(Default::default()), turn, status, kind)
    }

    fn tool(turn: TurnId, tool: ToolKind, status: ItemStatus) -> Item {
        let call = ToolCall {
            name: String::new(),
            title: String::new(),
            tool,
            input: Value::Null,
            output: None,
        };
        item(Some(turn), status, ItemKind::ToolCall(call))
    }

    fn user(turn: TurnId) -> Item {
        let kind = ItemKind::UserMessage { content: vec![] };
        item(Some(turn), ItemStatus::Completed, kind)
    }

    fn answer(turn: TurnId) -> Item {
        let kind = ItemKind::AssistantMessage { text: "ok".into() };
        item(Some(turn), ItemStatus::Completed, kind)
    }

    fn blocks(
        items: &[Item],
        active: Option<TurnId>,
        interrupted: &HashSet<TurnId>,
        open: &HashSet<Fold>,
        reasoning: bool,
    ) -> Vec<Block> {
        let (working, changes) = (HashSet::new(), HashMap::new());
        super::blocks(
            items,
            active,
            interrupted,
            open,
            &working,
            &changes,
            reasoning,
        )
    }

    use ItemStatus::{Completed as Done, InProgress as Live};
    use ToolKind::{Edit, Read, Search, Shell, Write};

    #[test]
    fn interrupted_turn_shows_one_divider_with_or_without_a_partial_answer() {
        let turn = TurnId::generate();
        let interrupted = HashSet::from([turn]);
        let rows = |items: &[Item]| blocks(items, None, &interrupted, &HashSet::new(), true);
        let mut items = vec![user(turn)];
        assert_eq!(rows(&items), [Block::Item(0), Block::Interrupted(1)]);
        items.push(answer(turn));
        let expected = [
            Block::Item(0),
            Block::Item(1),
            Block::Footer { turn, answer: 1..2 },
            Block::Interrupted(2),
        ];
        assert_eq!(rows(&items), expected);
        items[1].status = ItemStatus::Interrupted;
        assert_eq!(rows(&items), expected);
        assert_eq!(
            blocks(&items, None, &HashSet::new(), &HashSet::new(), true),
            expected
        );
    }

    #[test]
    fn a_handoff_is_a_row_of_its_own_between_turns() {
        let (first, second) = (TurnId::generate(), TurnId::generate());
        let handoff = |reason| {
            let kind = ItemKind::Handoff(Handoff {
                reason,
                from: protocol::HarnessId::CLAUDE_CODE,
                from_model: None,
                to: protocol::HarnessId::CODEX,
                to_model: None,
                native: false,
                omitted: 0,
            });
            item(Some(TurnId::generate()), Done, kind)
        };
        let items = vec![
            handoff(HandoffReason::Forked),
            user(first),
            answer(first),
            handoff(HandoffReason::Switched),
            user(second),
        ];
        let rows = blocks(&items, Some(second), &HashSet::new(), &HashSet::new(), true);
        assert_eq!(
            rows,
            [
                Block::Item(1),
                Block::Item(2),
                Block::Footer {
                    turn: first,
                    answer: 2..3
                },
                Block::Item(3),
                Block::Item(4),
                Block::Status(5),
            ]
        );
    }

    #[test]
    fn runs_fold_while_live_except_commands() {
        let turn = TurnId::generate();
        let items = vec![
            user(turn),
            tool(turn, Read, Done),
            tool(turn, Search, Live),
            tool(turn, Edit, Done),
            tool(turn, Write, Live),
            tool(turn, Shell, Done),
            tool(turn, Shell, Live),
        ];
        let blocks = blocks(&items, Some(turn), &HashSet::new(), &HashSet::new(), true);
        assert_eq!(
            blocks,
            [
                Block::Item(0),
                Block::Run {
                    kind: RunKind::Explored,
                    items: 1..3
                },
                Block::Run {
                    kind: RunKind::Edits,
                    items: 3..5
                },
                Block::Item(5),
                Block::Item(6),
                Block::Status(7),
            ]
        );
    }

    #[test]
    fn finished_commands_stay_folded_around_a_running_one() {
        let turn = TurnId::generate();
        let mut items = vec![
            tool(turn, Shell, Done),
            tool(turn, Shell, Done),
            tool(turn, Shell, Live),
            tool(turn, Shell, Done),
            tool(turn, Shell, ItemStatus::Failed),
        ];
        let rows =
            |items: &[Item]| blocks(items, Some(turn), &HashSet::new(), &HashSet::new(), true);
        let ran = |items| Block::Run {
            kind: RunKind::Commands,
            items,
        };
        assert_eq!(
            rows(&items),
            [ran(0..2), Block::Item(2), ran(3..5), Block::Status(5)]
        );
        items[2].status = Done;
        assert_eq!(rows(&items), [ran(0..5), Block::Status(5)]);
    }

    #[test]
    fn finished_runs_fold() {
        let turn = TurnId::generate();
        let items = vec![
            tool(turn, Read, Done),
            tool(turn, Search, Done),
            tool(turn, Shell, Done),
            tool(turn, Shell, ItemStatus::Failed),
            tool(turn, Read, Done),
        ];
        let blocks = blocks(&items, Some(turn), &HashSet::new(), &HashSet::new(), true);
        assert_eq!(
            blocks,
            [
                Block::Run {
                    kind: RunKind::Explored,
                    items: 0..2
                },
                Block::Run {
                    kind: RunKind::Commands,
                    items: 2..4
                },
                Block::Item(4),
                Block::Status(5),
            ]
        );
    }

    #[test]
    fn finished_turn_folds_its_work_up_to_the_answer() {
        let turn = TurnId::generate();
        let items = vec![
            user(turn),
            tool(turn, Read, Done),
            answer(turn),
            tool(turn, Shell, Done),
            answer(turn),
        ];
        let closed = blocks(&items, None, &HashSet::new(), &HashSet::new(), true);
        assert_eq!(
            closed,
            [
                Block::Item(0),
                Block::Worked { turn, items: 1..4 },
                Block::Item(4),
                Block::Footer { turn, answer: 4..5 },
            ]
        );
        let open = HashSet::from([Fold::Turn(turn)]);
        assert_eq!(
            blocks(&items, None, &HashSet::new(), &open, true),
            [
                Block::Item(0),
                Block::Worked { turn, items: 1..4 },
                Block::Item(1),
                Block::Item(2),
                Block::Item(3),
                Block::Item(4),
                Block::Footer { turn, answer: 4..5 },
            ]
        );
    }

    #[test]
    fn messages_sent_while_it_worked_stay_out_of_the_fold() {
        let turn = TurnId::generate();
        let items = vec![
            user(turn),
            tool(turn, Shell, Done),
            user(turn),
            tool(turn, Shell, Done),
            answer(turn),
        ];
        assert_eq!(
            blocks(&items, None, &HashSet::new(), &HashSet::new(), true),
            [
                Block::Item(0),
                Block::Worked { turn, items: 1..4 },
                Block::Item(2),
                Block::Item(4),
                Block::Footer { turn, answer: 4..5 },
            ]
        );
    }

    #[test]
    fn shown_images_stay_out_of_the_fold() {
        let turn = TurnId::generate();
        let mut image = tool(turn, ToolKind::Other, Done);
        if let ItemKind::ToolCall(call) = &mut image.kind {
            call.name = "mcp__kune__show_image".into();
            let shown = r#"{"image":{"name":"a.png","path":"/a.png","width":2,"height":1}}"#;
            call.output = Some(shown.into());
        }
        let items = vec![
            user(turn),
            tool(turn, Shell, Done),
            image.clone(),
            answer(turn),
        ];
        assert_eq!(
            blocks(&items, None, &HashSet::new(), &HashSet::new(), true),
            [
                Block::Item(0),
                Block::Worked { turn, items: 1..3 },
                Block::Item(2),
                Block::Item(3),
                Block::Footer { turn, answer: 3..4 },
            ]
        );
        let only = vec![user(turn), image, answer(turn)];
        assert_eq!(
            blocks(&only, None, &HashSet::new(), &HashSet::new(), true),
            [
                Block::Item(0),
                Block::Item(1),
                Block::Item(2),
                Block::Footer { turn, answer: 2..3 },
            ]
        );
    }

    #[test]
    fn a_subagent_at_work_stays_out_of_the_fold() {
        let turn = TurnId::generate();
        let items = vec![
            user(turn),
            tool(turn, ToolKind::Task, Done),
            tool(turn, ToolKind::Task, Done),
            answer(turn),
        ];
        let working = HashSet::from([items[2].id]);
        let none = HashSet::new();
        assert_eq!(
            super::blocks(
                &items,
                None,
                &none,
                &HashSet::new(),
                &working,
                &HashMap::new(),
                true
            ),
            [
                Block::Item(0),
                Block::Worked { turn, items: 1..3 },
                Block::Item(2),
                Block::Item(3),
                Block::Footer { turn, answer: 3..4 },
            ]
        );
    }

    #[test]
    fn a_compaction_before_the_work_stays_out_of_the_fold() {
        let turn = TurnId::generate();
        let compaction = ItemKind::Compaction(Default::default());
        let items = vec![
            user(turn),
            item(Some(turn), Done, compaction),
            tool(turn, Read, Done),
            answer(turn),
        ];
        assert_eq!(
            blocks(&items, None, &HashSet::new(), &HashSet::new(), true),
            [
                Block::Item(0),
                Block::Item(1),
                Block::Worked { turn, items: 2..3 },
                Block::Item(3),
                Block::Footer { turn, answer: 3..4 },
            ]
        );
    }

    #[test]
    fn a_background_end_goes_under_the_answer_it_came_during() {
        let turn = TurnId::generate();
        let ended = |turn| {
            let kind = ItemKind::BackgroundEnded(protocol::BackgroundEnded {
                label: "Run the tests".into(),
                tool: Shell,
                exit_code: None,
                duration_ms: None,
            });
            item(turn, Done, kind)
        };
        let items = vec![
            user(turn),
            tool(turn, Read, Done),
            answer(turn),
            ended(Some(turn)),
            ended(None),
        ];
        assert_eq!(
            blocks(&items, None, &HashSet::new(), &HashSet::new(), true),
            [
                Block::Item(0),
                Block::Worked { turn, items: 1..2 },
                Block::Item(2),
                Block::Footer { turn, answer: 2..3 },
                Block::Item(3),
                Block::Item(4),
            ]
        );
    }

    #[test]
    fn a_goals_checks_fold_with_the_work_but_how_it_ended_stays_under_the_answer() {
        let turn = TurnId::generate();
        let checked = |verdict| {
            let kind = ItemKind::GoalChecked(protocol::GoalCheck {
                verdict,
                reason: None,
                duration_ms: None,
                checks: None,
            });
            item(Some(turn), Done, kind)
        };
        let items = vec![
            user(turn),
            tool(turn, Read, Done),
            answer(turn),
            checked(protocol::GoalVerdict::NotMet),
            tool(turn, Read, Done),
            answer(turn),
            checked(protocol::GoalVerdict::Met),
        ];
        assert_eq!(
            blocks(&items, None, &HashSet::new(), &HashSet::new(), true),
            [
                Block::Item(0),
                Block::Worked { turn, items: 1..5 },
                Block::Item(5),
                Block::Footer { turn, answer: 5..6 },
                Block::Item(6),
            ]
        );
    }

    #[test]
    fn what_a_turn_changed_goes_between_its_answer_and_the_footer() {
        let (first, stopped, live) = (TurnId::generate(), TurnId::generate(), TurnId::generate());
        let changes = TurnChanges {
            files: 1,
            added: 2,
            removed: 0,
        };
        let items = vec![
            user(first),
            tool(first, Edit, Done),
            answer(first),
            user(stopped),
            tool(stopped, Edit, Done),
            user(live),
        ];
        let none = HashSet::new();
        let changed = HashMap::from([first, stopped, live].map(|turn| (turn, changes)));
        let line = |turn, at| Block::Changes { turn, at, changes };
        assert_eq!(
            super::blocks(
                &items,
                Some(live),
                &HashSet::from([stopped]),
                &HashSet::new(),
                &none,
                &changed,
                true
            ),
            [
                Block::Item(0),
                Block::Worked {
                    turn: first,
                    items: 1..2
                },
                Block::Item(2),
                line(first, 3),
                Block::Footer {
                    turn: first,
                    answer: 2..3
                },
                Block::Item(3),
                Block::Item(4),
                line(stopped, 5),
                Block::Interrupted(5),
                Block::Item(5),
                Block::Status(6),
            ]
        );
    }

    #[test]
    fn turns_without_work_or_an_answer_stay_open() {
        let chat = TurnId::generate();
        let cut = TurnId::generate();
        let items = vec![
            user(chat),
            answer(chat),
            user(cut),
            tool(cut, Shell, ItemStatus::Interrupted),
        ];
        assert_eq!(
            blocks(&items, None, &HashSet::new(), &HashSet::new(), true),
            [
                Block::Item(0),
                Block::Item(1),
                Block::Footer {
                    turn: chat,
                    answer: 1..2
                },
                Block::Item(2),
                Block::Item(3)
            ]
        );
    }

    #[test]
    fn splice_keeps_unchanged_ends() {
        let a = |ix| Block::Item(ix);
        let old = [a(0), a(1), a(2), a(3)];
        assert_eq!(splice(&old, &old, None), None);
        assert_eq!(splice(&old, &old, Some(2)), Some((1..4, 3)));
        let grown = [a(0), a(1), a(2), a(3), a(4)];
        assert_eq!(splice(&old, &grown, None), Some((3..4, 2)));
        let folded = [
            a(0),
            Block::Run {
                kind: RunKind::Commands,
                items: 1..3,
            },
            a(3),
        ];
        assert_eq!(splice(&old, &folded, None), Some((0..4, 3)));
    }

    fn thought(turn: TurnId) -> Item {
        let kind = ItemKind::Reasoning { text: "hm".into() };
        item(Some(turn), Done, kind)
    }

    #[test]
    fn hidden_reasoning_has_no_rows_and_doesnt_split_runs() {
        let turn = TurnId::generate();
        let items = vec![
            user(turn),
            thought(turn),
            tool(turn, Read, Done),
            thought(turn),
            tool(turn, Read, Done),
        ];
        let rows = |reasoning| {
            blocks(
                &items,
                Some(turn),
                &HashSet::new(),
                &HashSet::new(),
                reasoning,
            )
        };
        assert_eq!(
            rows(false),
            [
                Block::Item(0),
                Block::Run {
                    kind: RunKind::Explored,
                    items: 2..5
                },
                Block::Status(5),
            ]
        );
        assert_eq!(rows(true).len(), 6);
    }

    #[test]
    fn a_turn_with_only_hidden_thoughts_doesnt_fold() {
        let turn = TurnId::generate();
        let items = vec![user(turn), thought(turn), answer(turn)];
        assert_eq!(
            blocks(&items, None, &HashSet::new(), &HashSet::new(), false),
            [
                Block::Item(0),
                Block::Item(2),
                Block::Footer { turn, answer: 2..3 },
            ]
        );
    }

    fn tool_search(turn: TurnId, status: ItemStatus) -> Item {
        let mut item = tool(turn, ToolKind::Other, status);
        if let ItemKind::ToolCall(call) = &mut item.kind {
            call.name = "ToolSearch".into();
        }
        item
    }

    #[test]
    fn tool_searches_have_no_rows_and_dont_split_runs() {
        let turn = TurnId::generate();
        let items = vec![
            user(turn),
            tool(turn, Read, Done),
            tool_search(turn, Done),
            tool(turn, Read, Done),
            tool_search(turn, Live),
        ];
        assert_eq!(
            blocks(&items, Some(turn), &HashSet::new(), &HashSet::new(), true),
            [
                Block::Item(0),
                Block::Run {
                    kind: RunKind::Explored,
                    items: 1..4
                },
                Block::Status(5),
            ]
        );
    }

    #[test]
    fn a_turn_with_only_tool_searches_doesnt_fold() {
        let turn = TurnId::generate();
        let items = vec![user(turn), tool_search(turn, Done), answer(turn)];
        assert_eq!(
            blocks(&items, None, &HashSet::new(), &HashSet::new(), true),
            [
                Block::Item(0),
                Block::Item(2),
                Block::Footer { turn, answer: 2..3 },
            ]
        );
    }

    #[test]
    fn tool_folds_start_open_while_expanded_and_clicks_reset_on_change() {
        let id = ItemId::generate();
        let mut folds = Folds::new(true);
        assert!(folds.is_open(&Fold::Tool(id)));
        assert!(folds.is_open(&Fold::Run(id)));
        assert!(!folds.is_open(&Fold::Item(id)));
        assert!(!folds.toggle(Fold::Tool(id)));
        assert!(folds.set_tools_open(false));
        assert!(!folds.is_open(&Fold::Tool(id)));
        assert!(folds.toggle(Fold::Tool(id)));
        assert!(!folds.set_tools_open(false));
    }
}
