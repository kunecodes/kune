use std::{collections::HashSet, ops::Range};

use protocol::{Item, ItemId, ItemKind, ItemStatus, ToolKind, TurnId};

/// What a click opens or closes, kept across re-renders and folds.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Fold {
    Item(ItemId),
    /// A run, by its first item.
    Run(ItemId),
    /// A finished turn's work behind "Worked for".
    Turn(TurnId),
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
    Run { kind: RunKind, items: Range<usize> },
    Worked { turn: TurnId, items: Range<usize> },
    // Under a running turn, after all the items.
    Status(usize),
    Interrupted(usize),
    // Under a finished turn's answer: the messages after its last bit of work.
    Footer { turn: TurnId, answer: Range<usize> },
}

impl Block {
    pub fn items(&self) -> Range<usize> {
        match self {
            Block::Item(ix) => *ix..*ix + 1,
            Block::Run { items, .. } | Block::Worked { items, .. } => items.clone(),
            Block::Status(at) | Block::Interrupted(at) => *at..*at,
            Block::Footer { answer, .. } => answer.clone(),
        }
    }
}

/// The timeline's rows. Back-to-back calls of a kind fold into one: reads, searches and
/// fetches once they've all finished, edits and writes always, commands once they've all
/// finished, so the call that's running is never hidden. A finished turn's work up to its last
/// answer folds behind "Worked for", which `open` can open.
pub(crate) fn blocks(
    items: &[Item],
    active: Option<TurnId>,
    interrupted: &HashSet<TurnId>,
    open: &HashSet<Fold>,
) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut start = 0;
    while start < items.len() {
        let turn = items[start].turn_id;
        let end = (start + 1..items.len())
            .find(|&ix| turn.is_none() || items[ix].turn_id != turn)
            .unwrap_or(items.len());
        match turn.filter(|turn| Some(*turn) != active) {
            Some(turn) => {
                finished_turn(items, start..end, turn, open, &mut blocks);
                footer(items, start..end, turn, &mut blocks);
                let last = &items[end - 1];
                let stopped = last.status == ItemStatus::Interrupted;
                let stopped_answer =
                    stopped && matches!(last.kind, ItemKind::AssistantMessage { .. });
                let stopped_compaction = stopped && matches!(last.kind, ItemKind::Compaction(_));
                if stopped_answer || (interrupted.contains(&turn) && !stopped_compaction) {
                    blocks.push(Block::Interrupted(end));
                }
            }
            None => runs(items, start..end, &mut blocks),
        }
        start = end;
    }
    if active.is_some() {
        blocks.push(Block::Status(items.len()));
    }
    blocks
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
        matches!(
            item.kind,
            ItemKind::ToolCall(_) | ItemKind::Reasoning { .. }
        )
    });
    if !worked {
        runs(items, turn_items, blocks);
        return;
    }
    runs(items, turn_items.start..work.start, blocks);
    blocks.push(Block::Worked {
        turn,
        items: work.clone(),
    });
    if open.contains(&Fold::Turn(turn)) {
        runs(items, work.clone(), blocks);
    }
    runs(items, work.end..turn_items.end, blocks);
}

fn runs(items: &[Item], range: Range<usize>, blocks: &mut Vec<Block>) {
    let mut ix = range.start;
    while ix < range.end {
        let Some(kind) = run_kind(&items[ix]) else {
            blocks.push(Block::Item(ix));
            ix += 1;
            continue;
        };
        let end = (ix + 1..range.end)
            .find(|&next| run_kind(&items[next]) != Some(kind))
            .unwrap_or(range.end);
        let finished = items[ix..end]
            .iter()
            .all(|item| item.status != ItemStatus::InProgress);
        let folds = end - ix >= 2 && (kind == RunKind::Edits || finished);
        if folds {
            blocks.push(Block::Run {
                kind,
                items: ix..end,
            });
        } else {
            blocks.extend((ix..end).map(Block::Item));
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
    use protocol::{SessionId, ToolCall};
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

    use ItemStatus::{Completed as Done, InProgress as Live};
    use ToolKind::{Edit, Read, Search, Shell, Write};

    #[test]
    fn interrupted_turn_shows_one_divider_with_or_without_a_partial_answer() {
        let turn = TurnId::generate();
        let interrupted = HashSet::from([turn]);
        let rows = |items: &[Item]| blocks(items, None, &interrupted, &HashSet::new());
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
            blocks(&items, None, &HashSet::new(), &HashSet::new()),
            expected
        );
    }

    #[test]
    fn runs_fold_once_finished_except_edits() {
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
        let blocks = blocks(&items, Some(turn), &HashSet::new(), &HashSet::new());
        assert_eq!(
            blocks,
            [
                Block::Item(0),
                Block::Item(1),
                Block::Item(2),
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
    fn finished_runs_fold() {
        let turn = TurnId::generate();
        let items = vec![
            tool(turn, Read, Done),
            tool(turn, Search, Done),
            tool(turn, Shell, Done),
            tool(turn, Shell, ItemStatus::Failed),
            tool(turn, Read, Done),
        ];
        let blocks = blocks(&items, Some(turn), &HashSet::new(), &HashSet::new());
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
        let closed = blocks(&items, None, &HashSet::new(), &HashSet::new());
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
            blocks(&items, None, &HashSet::new(), &open),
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
            blocks(&items, None, &HashSet::new(), &HashSet::new()),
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
            blocks(&items, None, &HashSet::new(), &HashSet::new()),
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
}
