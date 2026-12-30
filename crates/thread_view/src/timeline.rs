use std::{
    collections::{HashMap, HashSet},
    f32::consts::{FRAC_PI_2, PI},
    rc::Rc,
    time::{Duration, Instant},
};

use client::{FilePlace, split_mention};
use diff::DiffView;
use gpui::{
    Animation, AnimationExt, AnyElement, App, Context, ElementId, HighlightStyle, Hsla,
    InteractiveElement, IntoElement, ParentElement, Pixels, SharedString, SpringAnimation,
    SpringConfig, StatefulInteractiveElement, Styled, StyledText, Transformation, canvas, div, img,
    linear_color_stop, linear_gradient, prelude::FluentBuilder, px, radians, relative, size,
    transparent_black,
};
use link_preview::LinkPreview;
use markdown::{Embeds, ImageLink, Markdown, MarkdownStyle, OpenLink, render_markdown_in};
use protocol::{
    Attachment, BackgroundEnded, Compaction, ContentBlock, EndReason, Handoff, HandoffReason,
    HarnessId, HarnessInfo, Item, ItemId, ItemKind, ItemStatus, Session, SubagentState, Timestamp,
    ToolCall, ToolKind, TurnId, file_mention,
};
use settings::{Settings, TimeFormat};
use theme::ActiveTheme;
use ui::{
    Button, ButtonSize, ButtonVariant, Color, CopyButton, FileIcon, Icon, IconName, IconSize,
    LabeledDivider, MONOSPACE, MarkSpinner, MarkSpinnerMode, Roll, Shimmer, Text, TextSelection,
    TextSize, Tooltip, TooltipExt, harness_icon, keep_press, keys_text, relative_time,
};

use crate::{
    Interrupt, ThreadStatusIcon, ThreadView,
    arrival::{self, Arrivals},
    attachments::{self, Thumbnails},
    blocks::{Block, Fold, Folds, RunKind, is_plumbing},
    changes::{self, Changes},
    code_files::CodeFiles,
    context,
    diagrams::{self, Diagrams},
    goal, mcp,
    motion::{self, Heights, Measured, Motion},
    output::{self, FoundFile, Piece},
    row_action::row_action,
    secret::SECRET_ICON,
    status,
    thread_view::OpenDiff,
    tools::{self, Change},
    trail::{MARK, Spot, Stop, Trail},
};

const ROW_HEIGHT: Pixels = px(26.);
const GLYPH: Pixels = MARK;
const GAP: Pixels = px(8.);
const AVATAR: Pixels = px(28.);
// Lines up a row's body with the text after its glyph.
const INDENT: Pixels = px(22.);
const TEXT: Pixels = px(13.);
pub(crate) const NOTE: Pixels = px(12.);
// Output past this folds into a "N more lines" line.
pub(crate) const MAX_LINES: usize = 24;
// Of a command still running.
const LIVE_LINES: usize = 6;
// "Show more" of a command's output stops here: each line is drawn, seen or not.
const WHOLE_LINES: usize = 400;
const FOUND_LINES: usize = 200;
// A pattern longer than this may be cut short in its row.
const LONG_PATTERN: usize = 60;
// `DiffView`'s, whose last bar follows the corners.
const CARD_RADIUS: Pixels = px(9.);
pub(crate) const SITES_SHOWN: usize = 3;
const PROGRAMS_SHOWN: usize = 3;
const LINE: Pixels = px(18.);
// A card taller than this (about ten lines) shows that much until "Show more".
const CARD_HEIGHT: Pixels = px(200.);
// Calls quicker than this don't say how long they took.
const SLOW_MS: i64 = 3000;
const FILES_SHOWN: usize = 3;
const SOURCE_CHARS: usize = 32;
const BACKGROUND_CHARS: usize = 48;
const HANDOFF: &str = "Context handoff";

/// What the rows read besides their own item: the thread around them.
pub(crate) struct Timeline<'a> {
    pub items: &'a [Item],
    /// The message on its way, for `Block::Echo`.
    pub echo: Option<&'a Item>,
    // For `Block::Waiting`.
    pub waiting: Option<&'a Waiting<'a>>,
    // The whole thread's, whichever items these are.
    pub subagents: &'a [SubagentState],
    pub sessions: &'a [Session],
    /// The one these rows are from; a thread can go to another.
    pub harness: Option<&'a HarnessId>,
    pub harnesses: &'a [HarnessInfo],
    /// The title of the thread this one continues, if that's still there.
    pub source: Option<&'a str>,
    /// Whether a new thread can go on from an answer.
    pub continues: bool,
    /// The thread's worktree's branch, once there is one.
    pub branch: Option<&'a str>,
    pub open: &'a Folds,
    // `settings.show_elapsed_time`: how long a turn, its work and its calls took.
    pub elapsed: bool,
    pub awaiting: &'a HashSet<ItemId>,
    /// The folder the thread runs in; paths under it show relative to it.
    pub root: Option<&'a str>,
    pub motion: &'a HashMap<Fold, Motion>,
    pub heights: &'a Heights,
    pub now: Instant,
    pub status: Option<&'a TurnStatus>,
    pub trail: &'a Trail,
    pub arrivals: &'a Arrivals,
    pub copied: Option<MessageKey>,
    pub hovered: Option<MessageKey>,
    pub selection: &'a TextSelection,
    /// What `ThreadView::markdown_text` gave, parsed; for the calls in a run.
    pub markdown: &'a HashMap<ItemId, Markdown>,
    pub thumbnails: &'a Thumbnails,
    pub diagrams: &'a Diagrams,
    pub code_files: &'a CodeFiles,
    // `None` with `settings.link_previews` off.
    pub link_previews: Option<&'a HashMap<SharedString, LinkPreview>>,
    /// Of the edits and writes that are open.
    pub diffs: &'a HashMap<ItemId, OpenDiff>,
    /// Diffs shown past `MAX_LINES`.
    pub whole_diffs: &'a HashSet<ItemId>,
    pub changes: &'a Changes,
    pub viewing: bool,
}

// A message with its own actions (time, copy): a user message, or a finished turn's answer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum MessageKey {
    Answer(TurnId),
    Message(ItemId),
}

impl Timeline<'_> {
    // Whether the turn that ends before `at` is the one its session was updated under.
    fn stopped_for_update(&self, at: usize) -> bool {
        let Some(session) = at.checked_sub(1).map(|last| self.items[last].session_id) else {
            return false;
        };
        let updated = |s: &Session| s.id == session && s.end_reason == Some(EndReason::Updated);
        self.sessions.iter().any(updated)
            && self.items[at..]
                .iter()
                .all(|item| item.session_id != session)
    }

    // Actions show while their message is hovered, and stay while they say "Copied".
    fn actions_shown(&self, key: MessageKey) -> bool {
        self.copied == Some(key) || self.hovered == Some(key)
    }
}

// A message the agent hasn't read, and what can be done with it.
pub(crate) struct Waiting<'a> {
    pub id: usize,
    pub message: &'a Item,
    // On its way into the running turn, instead of waiting for it to end.
    pub steering: bool,
    pub steer: bool,
    pub interrupt: bool,
    pub remove: bool,
    // Set on the message the shortcut acts on.
    pub steer_keys: Option<SharedString>,
    pub interrupt_keys: Option<SharedString>,
}

// The row under a running turn.
pub(crate) struct TurnStatus {
    pub label: SharedString,
    pub since: Timestamp,
    pub waiting: bool,
}

impl Timeline<'_> {
    /// How much of a fold shows: 0 closed, 1 open, in between while it moves.
    pub fn openness(&self, fold: Fold) -> f32 {
        match self.motion.get(&fold) {
            Some(motion) => motion.openness(self.now),
            None if self.open.is_open(&fold) => 1.,
            None => 0.,
        }
    }

    /// A fold's body as much as it shows: whole once settled, cut to its openness while it
    /// moves, nothing while closed. `content` is only built when some of it shows.
    pub fn body(&self, fold: Fold, content: impl FnOnce() -> AnyElement) -> Option<AnyElement> {
        let openness = self.openness(fold);
        if openness <= 0. {
            return None;
        }
        Some(match self.motion.get(&fold) {
            Some(motion) => motion::reveal(
                content(),
                Measured::Body(fold),
                *motion,
                self.now,
                self.heights,
            ),
            None => content(),
        })
    }
}

/// The subagent a call started, once it has.
fn subagent_of(id: ItemId, subagents: &[SubagentState]) -> Option<&SubagentState> {
    subagents.iter().find(|state| state.subagent.call == id)
}

/// Rows that sit flush, with no gap: tool calls, folds of them and thoughts.
pub(crate) fn is_line(block: &Block, items: &[Item], subagents: &[SubagentState]) -> bool {
    match block {
        Block::Run { .. } | Block::Status(_) => true,
        Block::Item(ix) => match items[*ix].kind {
            ItemKind::ToolCall(_) => {
                tools::shown_image(&items[*ix]).is_none()
                    && subagent_of(items[*ix].id, subagents).is_none()
            }
            ItemKind::Reasoning { .. } => true,
            _ => false,
        },
        Block::Pages(_)
        | Block::Echo(_)
        | Block::Waiting { .. }
        | Block::Worked { .. }
        | Block::Changes { .. }
        | Block::Footer { .. }
        | Block::Interrupted(_)
        | Block::Worktree(_)
        | Block::Source => false,
    }
}

pub(crate) fn render_block(
    block: &Block,
    timeline: &Timeline,
    markdown: Option<&Markdown>,
    cx: &Context<ThreadView>,
) -> AnyElement {
    match block {
        Block::Item(ix) => {
            let item = &timeline.items[*ix];
            match &item.kind {
                ItemKind::UserMessage { content } => {
                    user_message(item, content, None, timeline, cx)
                }
                ItemKind::AssistantMessage { .. } => {
                    assistant_message(item, markdown, timeline, cx)
                }
                ItemKind::Reasoning { text } => reasoning(item, text, markdown, timeline, cx),
                ItemKind::ToolCall(call) => tool_call(item, call, markdown, true, timeline, cx),
                ItemKind::Error { message } => error_banner(message, cx),
                ItemKind::Compaction(compaction) => compaction_marker(item, compaction),
                ItemKind::Handoff(handoff) => handoff_marker(item, handoff, timeline),
                ItemKind::BackgroundEnded(ended) => background_marker(item, ended, timeline),
                ItemKind::GoalChecked(check) => goal::marker(item, check, timeline.elapsed),
                ItemKind::Unknown => div().into_any_element(),
            }
        }
        Block::Echo(_) => match timeline.echo.map(|item| (item, &item.kind)) {
            Some((item, ItemKind::UserMessage { content })) => div()
                .debug_selector(|| "message-echo".into())
                .child(user_message(item, content, None, timeline, cx))
                .into_any_element(),
            _ => div().into_any_element(),
        },
        Block::Waiting { .. } => {
            match (timeline.waiting).map(|waiting| (waiting, &waiting.message.kind)) {
                Some((waiting, ItemKind::UserMessage { content })) => div()
                    .debug_selector(|| format!("message-waiting-{}", waiting.id))
                    .child(user_message(
                        waiting.message,
                        content,
                        Some(waiting),
                        timeline,
                        cx,
                    ))
                    .into_any_element(),
                _ => div().into_any_element(),
            }
        }
        Block::Pages(items) => attachments::page_cards(&timeline.items[items.clone()], cx),
        Block::Run { kind, items } => run(*kind, &timeline.items[items.clone()], timeline, cx),
        Block::Worked { turn, items } => {
            let took =
                (tools::turn_duration(timeline.items, items.clone())).filter(|_| timeline.elapsed);
            let label = match took {
                Some(ms) if ms >= 1000 => format!("Worked for {}", tools::duration(ms)),
                _ => "Worked".to_owned(),
            };
            let fold = Fold::Turn(*turn);
            worked(
                format!("worked-{turn}"),
                label,
                fold,
                timeline.openness(fold),
                cx,
            )
        }
        Block::Changes { turn, changes, .. } => changes::render(*turn, *changes, timeline, cx),
        Block::Footer { turn, answer } => {
            footer(*turn, &timeline.items[answer.clone()], timeline, cx)
        }
        Block::Interrupted(at) => {
            let (label, icon) = match timeline.stopped_for_update(*at) {
                true => ("Stopped for the update", IconName::Refresh),
                false => ("Interrupted", IconName::Stop),
            };
            timeline_marker(
                LabeledDivider::new(format!("interrupted-{at}"), label)
                    .icon(icon)
                    .icon_size(IconSize::XSmall),
            )
        }
        Block::Worktree(_) => worktree_marker(timeline.branch),
        Block::Source => source_marker(timeline, cx),
        Block::Status(_) => match timeline.status {
            Some(status) => status_row(status, timeline, cx),
            None => div().into_any_element(),
        },
    }
}

fn compaction_marker(item: &Item, compaction: &Compaction) -> AnyElement {
    let id = format!("compaction-{}", item.id);
    let label = match item.status {
        ItemStatus::InProgress => "Compacting…",
        ItemStatus::Completed => "Compacted",
        ItemStatus::Interrupted => "Compaction stopped",
        ItemStatus::Failed | ItemStatus::Unknown => "Couldn't compact",
    };
    let mut divider = LabeledDivider::new(id, label)
        .icon(IconName::Layers)
        .live(item.status == ItemStatus::InProgress);
    if item.status == ItemStatus::Completed {
        let tokens = context::tokens;
        match (compaction.tokens_before, compaction.tokens_after) {
            (Some(before), Some(after)) => {
                divider = divider.detail(format!("{} → {} tokens", tokens(before), tokens(after)));
            }
            (Some(before), None) => divider = divider.detail(format!("{} tokens", tokens(before))),
            (None, _) => {}
        }
    }
    timeline_marker(divider)
}

fn background_marker(item: &Item, ended: &BackgroundEnded, timeline: &Timeline) -> AnyElement {
    let label = shorten(&ended.label, BACKGROUND_CHARS);
    let how = match item.status {
        ItemStatus::Failed => "failed",
        ItemStatus::Interrupted => "stopped",
        _ => "finished",
    };
    let mut divider = LabeledDivider::new(
        format!("background-{}", item.id),
        format!("{label} {how}").trim_start().to_owned(),
    )
    .icon(tool_icon(ended.tool));
    if item.status == ItemStatus::Failed {
        divider = divider.icon_color(Color::Danger);
    }
    if let Some(code) = ended.exit_code {
        divider = divider.detail(format!("exit code {code}"));
    }
    if let Some(ms) = ended.duration_ms.filter(|_| timeline.elapsed) {
        divider = divider.detail(tools::duration(ms as i64));
    }
    div()
        .debug_selector(|| "background-ended".into())
        .child(timeline_marker(divider))
        .into_any_element()
}

fn handoff_marker(item: &Item, handoff: &Handoff, timeline: &Timeline) -> AnyElement {
    let divider = LabeledDivider::new(format!("handoff-{}", item.id), HANDOFF)
        .icon(IconName::Transfer)
        .detail_element(handoff_models(handoff, timeline));
    let divider = match handoff.reason {
        HandoffReason::Lost => divider.detail("its session was gone"),
        _ => divider,
    };
    div()
        .debug_selector(|| "handoff".into())
        .child(timeline_marker(divider))
        .into_any_element()
}

// Whose the conversation was and is now, once if that's the same.
fn handoff_models(handoff: &Handoff, timeline: &Timeline) -> AnyElement {
    let from = model_mark(&handoff.from, handoff.from_model.as_deref(), timeline);
    let to = model_mark(&handoff.to, handoff.to_model.as_deref(), timeline);
    let moved = (&handoff.from, &handoff.from_model) != (&handoff.to, &handoff.to_model);
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .when(moved, |this| {
            this.child(from).child(
                Icon::new(IconName::ArrowRight)
                    .icon_size(IconSize::XSmall)
                    .color(Color::Muted),
            )
        })
        .child(to)
        .into_any_element()
}

// The model with its harness's mark. The harness's name if it isn't known which it was.
fn model_mark(harness: &HarnessId, model: Option<&str>, timeline: &Timeline) -> impl IntoElement {
    let info = timeline.harnesses.iter().find(|info| info.id == *harness);
    let label = match model {
        Some(id) => (info.and_then(|info| info.models.iter().find(|model| model.id == id)))
            .map_or_else(|| id.to_owned(), |model| model.label.clone()),
        None => info.map_or_else(|| harness.to_string(), |info| info.name.clone()),
    };
    div()
        .flex()
        .items_center()
        .gap(px(5.))
        .children(harness_icon(harness.as_str()).map(|icon| icon.icon_size(IconSize::XSmall)))
        .child(label)
}

// A click opens the thread this one continues.
fn source_marker(timeline: &Timeline, cx: &Context<ThreadView>) -> AnyElement {
    let from = match timeline.source {
        Some(title) => format!("from {}", shorten(title, SOURCE_CHARS)),
        None => "from a deleted thread".to_owned(),
    };
    let handoff = timeline.items.iter().find_map(|item| match &item.kind {
        ItemKind::Handoff(handoff) if handoff.reason == HandoffReason::Forked => Some(handoff),
        _ => None,
    });
    let mut divider = LabeledDivider::new("source", HANDOFF)
        .icon(IconName::Transfer)
        .detail(from);
    if let Some(handoff) = handoff {
        divider = divider.detail_element(handoff_models(handoff, timeline));
    }
    div()
        .id("source-thread")
        .debug_selector(|| "source-thread".into())
        .when(timeline.source.is_some(), |this| {
            keep_press(this)
                .cursor_pointer()
                .hover(|style| style.opacity(0.75))
                .on_click(cx.listener(|this, _, _, cx| this.open_source(cx)))
        })
        .child(timeline_marker(divider))
        .into_any_element()
}

fn shorten(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((end, _)) => format!("{}…", text[..end].trim_end()),
        None => text.to_owned(),
    }
}

fn worktree_marker(branch: Option<&str>) -> AnyElement {
    let (selector, label) = match branch {
        Some(_) => ("worktree-created", "Worktree created"),
        None => ("worktree-setup", "Setting up worktree…"),
    };
    let mut divider = LabeledDivider::new("worktree", label)
        .icon(IconName::Worktree)
        .live(branch.is_none());
    if let Some(branch) = branch {
        divider = divider.detail(branch.to_owned());
    }
    div()
        .debug_selector(|| selector.into())
        .child(timeline_marker(divider))
        .into_any_element()
}

pub(crate) fn timeline_marker(divider: LabeledDivider) -> AnyElement {
    div().py(px(8.)).child(divider).into_any_element()
}

fn answer_text(items: &[Item]) -> String {
    let texts = items.iter().filter_map(|item| match &item.kind {
        ItemKind::AssistantMessage { text } if !text.trim().is_empty() => Some(text.trim()),
        _ => None,
    });
    texts.collect::<Vec<_>>().join("\n\n")
}

// A finished turn's answer's actions, under it.
fn footer(
    turn: TurnId,
    answer: &[Item],
    timeline: &Timeline,
    cx: &Context<ThreadView>,
) -> AnyElement {
    let key = MessageKey::Answer(turn);
    let shown = timeline.actions_shown(key);
    let last = answer.last().expect("an answer has messages");
    let at = last.completed_at.unwrap_or(last.created_at);
    let copy = copy_button(format!("copy-answer-{turn}"), key, answer_text(answer), cx);
    let actions = div()
        .ml(px(-5.))
        .flex()
        .items_center()
        .gap(px(2.))
        .child(copy)
        .children((timeline.continues).then(|| continue_button(turn, cx)))
        .child(message_time(at, cx));
    // The mark leaves from here, unless the buttons are in its place.
    let place = (!shown).then(|| {
        let placed = timeline.trail.placed(Stop::Footer(turn));
        let place = canvas(move |bounds, _, _| placed(bounds.center()), |_, _, _, _| {});
        place.absolute().top_0().left_0().w(GLYPH).h_full()
    });
    div()
        .relative()
        .child(fade_in(format!("answer-{turn}-actions"), shown, actions))
        .children(place)
        .into_any_element()
}

fn continue_button(turn: TurnId, cx: &Context<ThreadView>) -> AnyElement {
    let button = Button::new(ElementId::Name(format!("continue-{turn}").into()))
        .icon(IconName::Continue)
        .size(ButtonSize::Small)
        .variant(ButtonVariant::Ghost)
        .with_tooltip(Tooltip::new("Continue in a new thread"))
        .on_click(cx.listener(move |this, _, _, cx| this.continue_elsewhere(turn, cx)));
    div()
        .debug_selector(move || format!("continue-{turn}"))
        .child(keep_press(button))
        .into_any_element()
}

fn message_time(at: Timestamp, cx: &App) -> impl IntoElement {
    div()
        .flex_none()
        .text_size(NOTE)
        .text_color(faint(cx))
        .child(clock(at, Timestamp::now(), cx.settings().time_format))
}

// Fades in and out on a critically damped spring, the `ui` toggles' (about 150ms).
fn fade_in(id: String, shown: bool, content: impl IntoElement) -> AnyElement {
    let spring =
        SpringAnimation::new(SpringConfig::new(900., 60., 1.)).to(if shown { 1. } else { 0. });
    div()
        .flex_none()
        .child(content)
        .with_spring(id, spring, |this, shown: f32| {
            this.opacity(shown.clamp(0., 1.))
        })
        .into_any_element()
}

// "14:32" today, "Dec 14, 14:32" this year, "Dec 14 2025, 14:32" before.
pub fn clock(at: Timestamp, now: Timestamp, format: TimeFormat) -> String {
    clock_in(&jiff::tz::TimeZone::system(), at, now, format)
}

fn clock_in(tz: &jiff::tz::TimeZone, at: Timestamp, now: Timestamp, format: TimeFormat) -> String {
    let zoned = |at: Timestamp| {
        jiff::Timestamp::from_millisecond(at.0)
            .ok()
            .map(|at| at.to_zoned(tz.clone()))
    };
    let (Some(at), Some(now)) = (zoned(at), zoned(now)) else {
        return String::new();
    };
    let time = match format {
        TimeFormat::TwentyFourHour => "%H:%M",
        TimeFormat::TwelveHour => "%-I:%M %p",
    };
    let date = if at.date() == now.date() {
        ""
    } else if at.year() == now.year() {
        "%b %-d, "
    } else {
        "%b %-d %Y, "
    };
    at.strftime(&format!("{date}{time}")).to_string()
}

fn copy_button(id: String, key: MessageKey, text: String, cx: &Context<ThreadView>) -> CopyButton {
    CopyButton::new(ElementId::Name(id.into()), text)
        .size(ButtonSize::Small)
        .on_change(cx.listener(move |this, copied, _, cx| this.mark_copied(key, *copied, cx)))
}

pub(crate) fn turn_status(status: &TurnStatus, elapsed: bool, cx: &App) -> AnyElement {
    let (mode, color) = match status.waiting {
        true => (MarkSpinnerMode::Waiting, Color::Warning),
        false => (MarkSpinnerMode::Working, Color::Muted),
    };
    let label = match status.waiting {
        true => (div().flex_none())
            .text_color(cx.theme().colors.muted)
            .child("Waiting for you")
            .into_any_element(),
        false => (div().min_w_0().flex())
            .child(Shimmer::new("turn-status-label", status.label.clone()).truncate(true))
            .into_any_element(),
    };
    div()
        .h(ROW_HEIGHT)
        .w_full()
        .flex()
        .items_center()
        .gap(GAP)
        .text_size(TEXT)
        .whitespace_nowrap()
        .child(
            div()
                .flex_none()
                .size(GLYPH)
                .flex()
                .items_center()
                .justify_center()
                .child(MarkSpinner::new("turn-status-mark").mode(mode).color(color)),
        )
        .child(label)
        .children(elapsed.then(|| turn_time(status, cx)))
        .into_any_element()
}

fn turn_time(status: &TurnStatus, cx: &App) -> gpui::Div {
    div()
        .flex_none()
        .text_color(faint(cx))
        .child(tools::duration(Timestamp::now().0 - status.since.0))
}

fn status_row(status: &TurnStatus, timeline: &Timeline, cx: &App) -> AnyElement {
    let spot = timeline.trail.spot(Stop::Status, cx);
    let label = div()
        .flex_none()
        .text_color(cx.theme().colors.muted)
        .child(match status.waiting {
            true => Roll::new("turn-status-label", "Waiting for you", 0),
            false => Roll::new("turn-status-label", status.label.clone(), 0).live(true),
        });
    let stop = keymap::keys_for(&Interrupt, cx).map(|keys| {
        div()
            .flex_none()
            .text_color(faint(cx))
            .opacity(0.)
            .group_hover("turn-status", |style| style.opacity(1.))
            .child(format!("{} to stop", keys_text(&keys)))
    });
    let words = div()
        .flex()
        .items_center()
        .gap(GAP)
        .child(label)
        .children((timeline.elapsed).then(|| turn_time(status, cx)))
        .children(stop);
    div()
        .group("turn-status")
        .debug_selector(|| "turn-status".into())
        .h(ROW_HEIGHT * spot.grown.unwrap_or(1.))
        .w_full()
        .flex()
        .items_center()
        .gap(GAP)
        .text_size(TEXT)
        .whitespace_nowrap()
        .child(div().relative().flex_none().size(GLYPH).child(mark_glyph(
            Stop::Status,
            &spot,
            None,
            timeline,
        )))
        .child(arrival::rise(words, spot.grown))
        .into_any_element()
}

// The mark on a row, if it's there, and where that is, for the ones on their way. A row that
// opens has its caret there while it's pointed at.
fn mark_glyph(
    stop: Stop,
    spot: &Spot,
    caret: Option<&SharedString>,
    timeline: &Timeline,
) -> AnyElement {
    let placed = timeline.trail.placed(stop);
    let place = canvas(move |bounds, _, _| placed(bounds.center()), |_, _, _, _| {})
        .absolute()
        .inset_0()
        .size_full();
    let mark = spot.mark.clone().map(|look| {
        let paint = canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| look.paint(bounds.center(), window, cx),
        );
        let mark = div()
            .absolute()
            .inset_0()
            .when_some(caret.cloned(), |this, group| {
                this.group_hover(group, |style| style.opacity(0.))
            })
            .child(paint.size_full());
        // Only draws again, at the spinners' pace: the trail knows what to draw.
        let pace = Animation::new(Duration::from_secs(1))
            .repeat_synced()
            .with_max_fps(30.);
        mark.with_animation("mark", pace, |mark, _| mark)
    });
    div()
        .id("mark-glyph")
        .absolute()
        .inset_0()
        .child(place)
        .children(mark)
        .into_any_element()
}

enum Target {
    Text(SharedString),
    // A tool's name and what the call was about.
    Call(SharedString, SharedString),
    // What a command is for, and the command.
    Purpose(SharedString, SharedString),
    Pattern(SharedString),
    Soft(SharedString),
    Path(String),
    Files(Vec<(String, Change)>),
}

enum Note {
    Faint(SharedString),
    Danger(SharedString),
    Warning(SharedString),
    Counts(Change),
    // Sites' own pages, for their icons.
    Sites(Vec<SharedString>),
}

struct Row {
    id: SharedString,
    icon: IconName,
    // Empty when the target says it.
    verb: SharedString,
    live: bool,
    target: Option<Target>,
    notes: Vec<Note>,
    // How open it is, and what a click does, for a row that opens.
    toggle: Option<(f32, Fold)>,
    copy: Option<(&'static str, String)>,
    file: Option<FilePlace>,
    // For a row the turn's mark can be on.
    stop: Option<Stop>,
}

impl Row {
    fn new(id: impl Into<SharedString>, icon: IconName, verb: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            icon,
            verb: verb.into(),
            live: false,
            target: None,
            notes: Vec::new(),
            toggle: None,
            copy: None,
            file: None,
            stop: None,
        }
    }

    fn marked(mut self, first: ItemId) -> Self {
        self.stop = Some(Stop::Row(first));
        self
    }

    fn render(self, timeline: &Timeline, cx: &Context<ThreadView>) -> AnyElement {
        let colors = &cx.theme().colors;
        let group: SharedString = format!("row-{}", self.id).into();
        let openness = self.toggle.map(|(openness, _)| openness);
        let spot = (self.stop).map_or_else(Spot::default, |stop| timeline.trail.spot(stop, cx));
        let open = openness.is_some_and(|openness| openness > 0.) && !spot.taken;
        let arrived = (self.stop)
            .filter(|stop| timeline.trail.brings(*stop))
            .and_then(|stop| match stop {
                Stop::Row(first) => timeline.arrivals.item(first),
                _ => None,
            });

        let icon = Icon::new(self.icon)
            .icon_size(IconSize::Small)
            .color(Color::Muted)
            .when_some(spot.icon, |icon, shown| {
                let scale = overshoot(shown);
                let grown = Transformation::scale(size(scale, scale));
                icon.transform(grown.with_alpha(shown.min(0.5) * 2.))
            })
            .when(openness.is_some(), |icon| {
                icon.when(open, |icon| icon.text_color(transparent_black()))
                    .group_hover(group.clone(), |style| style.text_color(transparent_black()))
            });
        let caret = openness.map(|openness| {
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    Icon::new(IconName::ChevronRight)
                        .icon_size(IconSize::XSmall)
                        .text_color(if open {
                            colors.muted
                        } else {
                            transparent_black()
                        })
                        .group_hover(group.clone(), |style| style.text_color(colors.muted))
                        .transform(Transformation::rotate(radians(FRAC_PI_2 * openness))),
                )
        });
        let glyph = div()
            .relative()
            .flex_none()
            .size(GLYPH)
            .flex()
            .items_center()
            .justify_center()
            .children((!spot.taken).then_some(icon))
            .children(self.stop.map(|stop| {
                let caret = self.toggle.is_some().then_some(&group);
                mark_glyph(stop, &spot, caret, timeline)
            }))
            .children(caret);

        // The same word goes on where it was.
        let kept = (spot.swapped.as_ref()).is_some_and(|(words, _)| *words == self.verb);
        let verb = (!self.verb.is_empty()).then(|| {
            div()
                .flex_none()
                .text_color(colors.muted)
                .child(Roll::new(format!("{}-verb", self.id), self.verb, 0).live(self.live))
        });

        let live = self.live.then(|| self.id.clone());
        let target = self
            .target
            .map(|target| render_target(target, live, &group, timeline, cx));
        let notes = (!self.notes.is_empty()).then(|| {
            div()
                .ml(px(2.))
                .flex_none()
                .flex()
                .items_center()
                .gap(GAP)
                .text_size(NOTE)
                .text_color(faint(cx))
                .children((self.notes.into_iter()).map(|note| render_note(note, timeline, cx)))
        });

        let open_file = self.file.map(|place| {
            let selector = self.id.replacen("tool", "open", 1);
            let button = Button::new(ElementId::Name(format!("{}-open", self.id).into()))
                .icon(IconName::OpenNewTab)
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::XSmall)
                .with_tooltip(Tooltip::new("Open file"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.open_file(place.clone(), cx);
                }));
            div().debug_selector(move || selector).child(button)
        });
        let copy = self.copy.map(|(label, text)| {
            div()
                .ml(px(-2.))
                .flex_none()
                .flex()
                .items_center()
                .opacity(0.)
                .group_hover(group.clone(), |style| style.opacity(1.))
                .children(open_file)
                .child(
                    CopyButton::new(ElementId::Name(format!("{}-copy", self.id).into()), text)
                        .tooltip(label)
                        .size(ButtonSize::XSmall),
                )
        });

        let before = (spot.swapped.filter(|_| !kept)).map(|(words, t)| {
            div()
                .absolute()
                .left(INDENT)
                .top(px(-10.) * t)
                .h_full()
                .flex()
                .items_center()
                .text_color(colors.muted)
                .opacity((1. - t * 1.3).max(0.))
                .child(words)
        });
        let (verb, moves) = match (verb, kept) {
            (Some(verb), true) => (Some(verb), None),
            (verb, _) => (None, verb),
        };
        let words = div()
            .min_w_0()
            .flex_1()
            .flex()
            .items_center()
            .gap(GAP)
            .children(moves)
            .children(target)
            .children(notes)
            .children(copy);

        div()
            .id(ElementId::Name(self.id.clone()))
            .debug_selector({
                let id = self.id.clone();
                move || id.to_string()
            })
            .group(group)
            .relative()
            .h(ROW_HEIGHT * spot.grown.unwrap_or(1.))
            .w_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap(GAP)
            .text_size(TEXT)
            .whitespace_nowrap()
            .when_some(self.toggle, |row, (_, fold)| {
                keep_press(row)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(fold, cx)))
            })
            .child(glyph)
            .children(verb)
            .child(arrival::rise(words, arrived))
            .children(before)
            .into_any_element()
    }
}

fn overshoot(t: f32) -> f32 {
    let left = t - 1.;
    let grown = 1. + 2.7 * left * left * left + 1.7 * left * left;
    0.4 + 0.6 * grown
}

fn open_link(cx: &Context<ThreadView>) -> OpenLink {
    let this = cx.entity().downgrade();
    Rc::new(move |url, _, cx| {
        this.update(cx, |this, cx| this.open_link(url, cx)).ok();
    })
}

fn open_code_file(cx: &Context<ThreadView>) -> OpenLink {
    let this = cx.entity().downgrade();
    Rc::new(move |code, _, cx| {
        this.update(cx, |this, cx| this.open_code_file(code, cx))
            .ok();
    })
}

fn soft(cx: &App) -> gpui::Hsla {
    Color::Soft.hsla(cx)
}

pub(crate) fn faint(cx: &App) -> gpui::Hsla {
    Color::Faint.hsla(cx)
}

fn render_target(
    target: Target,
    // The row's ID while its call runs.
    live: Option<SharedString>,
    group: &SharedString,
    timeline: &Timeline,
    cx: &App,
) -> AnyElement {
    let colors = &cx.theme().colors;
    let text = colors.text;
    let bright = |el: gpui::Div| {
        el.min_w_0()
            .overflow_hidden()
            .text_color(soft(cx))
            .group_hover(group.clone(), |style| style.text_color(text))
    };
    match target {
        Target::Text(label) => bright(div()).truncate().child(label).into_any_element(),
        Target::Call(name, detail) => div()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .gap(px(8.))
            .child(bright(div()).flex_none().child(name))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(colors.muted)
                    .child(detail),
            )
            .into_any_element(),
        Target::Purpose(purpose, command) => {
            let purpose = match live {
                Some(id) => div()
                    .min_w_0()
                    .flex()
                    .child(Shimmer::new(format!("{id}-purpose"), purpose).truncate(true)),
                None => bright(div()).truncate().child(purpose),
            };
            // Gives way long before the purpose does.
            let mut command = div()
                .min_w_0()
                .truncate()
                .font_family(MONOSPACE)
                .text_size(NOTE)
                .text_color(colors.muted)
                .child(command);
            command.style().flex_shrink = Some(1000.);
            div()
                .min_w_0()
                .overflow_hidden()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(purpose)
                .child(command)
                .into_any_element()
        }
        Target::Pattern(pattern) => bright(div())
            .truncate()
            .px(px(5.))
            .rounded(px(5.))
            .bg(colors.raised)
            .font_family(MONOSPACE)
            .text_size(NOTE)
            .line_height(LINE)
            .child(pattern)
            .into_any_element(),
        Target::Soft(label) => div()
            .min_w_0()
            .truncate()
            .text_color(colors.muted)
            .child(label)
            .into_any_element(),
        Target::Path(path) => {
            let (dir, name) = tools::split_path(&path, timeline.root);
            let dir = dir.trim_end_matches('/').to_owned();
            let mut folder = div().min_w_0().truncate().text_color(faint(cx)).child(dir);
            folder.style().flex_shrink = Some(1000.);
            div()
                .min_w_0()
                .overflow_hidden()
                .flex()
                .items_center()
                .gap(px(7.))
                .child(FileIcon::new(&name).icon_size(GLYPH))
                .child(bright(div()).truncate().child(name))
                .child(folder)
                .into_any_element()
        }
        Target::Files(files) => {
            let hidden = files.len().saturating_sub(FILES_SHOWN);
            div()
                .min_w_0()
                .overflow_hidden()
                .flex()
                .items_center()
                .gap(px(14.))
                .children(files.into_iter().take(FILES_SHOWN).map(|(path, change)| {
                    let (_, name) = tools::split_path(&path, timeline.root);
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(FileIcon::new(&name).icon_size(GLYPH))
                        .child(bright(div()).child(name))
                        .when(change != Change::default(), |this| {
                            this.child(counts(change, cx))
                        })
                }))
                .when(hidden > 0, |this| {
                    this.child(
                        div()
                            .flex_none()
                            .text_size(NOTE)
                            .text_color(faint(cx))
                            .child(format!("+{hidden}")),
                    )
                })
                .into_any_element()
        }
    }
}

fn render_note(note: Note, timeline: &Timeline, cx: &App) -> AnyElement {
    let colors = &cx.theme().colors;
    match note {
        Note::Faint(text) => div().child(text).into_any_element(),
        Note::Danger(text) => div()
            .text_color(colors.danger)
            .child(text)
            .into_any_element(),
        Note::Warning(text) => div()
            .text_color(colors.warning)
            .child(text)
            .into_any_element(),
        Note::Counts(change) => counts(change, cx).into_any_element(),
        Note::Sites(homes) => div()
            .flex()
            .gap(px(3.))
            .children(
                homes
                    .iter()
                    .filter_map(|home| site_icon(home, timeline, cx)),
            )
            .into_any_element(),
    }
}

// `None` until it's loaded, and for a site without one.
fn site_icon(home: &str, timeline: &Timeline, cx: &App) -> Option<AnyElement> {
    let icon = timeline.link_previews?.get(home)?.icon.clone()?;
    let colors = &cx.theme().colors;
    let faint = icon.is_faint(colors.bg);
    let tile = div()
        .flex_none()
        .size(GLYPH)
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(3.))
        .when(faint, |this| this.bg(colors.text))
        .child(
            img(icon.image)
                .size(if faint { px(12.) } else { GLYPH })
                .rounded(px(3.)),
        );
    Some(tile.into_any_element())
}

pub(crate) fn counts(change: Change, cx: &App) -> gpui::Div {
    let colors = &cx.theme().colors;
    div()
        .flex_none()
        .flex()
        .gap(px(4.))
        .text_size(NOTE)
        .when(change.added > 0, |this| {
            this.child(
                div()
                    .text_color(colors.success)
                    .child(format!("+{}", change.added)),
            )
        })
        .when(change.removed > 0, |this| {
            this.child(
                div()
                    .text_color(colors.danger)
                    .child(format!("−{}", change.removed)),
            )
        })
}

fn tool_call(
    item: &Item,
    call: &ToolCall,
    markdown: Option<&Markdown>,
    // Not one inside a run, whose own row has the mark.
    marked: bool,
    timeline: &Timeline,
    cx: &Context<ThreadView>,
) -> AnyElement {
    if let Some(image) = tools::shown_image(item) {
        return attachments::shown_image(item.id, image, timeline.thumbnails, timeline.viewing, cx);
    }
    if let Some(state) = subagent_of(item.id, timeline.subagents) {
        return subagent_row(call, state, timeline, cx);
    }
    let fold = Fold::Tool(item.id);
    let openness = timeline.openness(fold);
    let live = item.status == ItemStatus::InProgress;
    let opens = has_body(item, call);
    let running = (live && openness <= 0. && call.tool == ToolKind::Shell)
        .then(|| (call.output.as_deref()).and_then(|output| live_output(output, cx)))
        .flatten();
    let row = Row {
        toggle: opens.then_some((openness, fold)),
        stop: marked.then_some(Stop::Row(item.id)),
        ..tool_row(item, call, timeline)
    };
    let body = opens
        .then(|| {
            timeline.body(fold, || match timeline.diffs.get(&item.id) {
                Some(open) => diff_body(item.id, open, timeline, cx),
                None => tool_body(item, call, markdown, timeline, cx)
                    .unwrap_or_else(|| div().into_any_element()),
            })
        })
        .flatten();
    let well = body.map(|body| {
        div()
            .ml(INDENT)
            .mt(px(2.) * openness)
            .mb(px(8.) * openness)
            .rounded(CARD_RADIUS)
            .bg(cx.theme().colors.surface)
            .overflow_hidden()
            .child(body)
    });
    div()
        .flex()
        .flex_col()
        .child(row.render(timeline, cx))
        .children(running)
        .children(well)
        .into_any_element()
}

// The agent's mark with how it's doing, what it was asked, and the last it said or does. A
// click opens its own timeline.
fn subagent_row(
    call: &ToolCall,
    state: &SubagentState,
    timeline: &Timeline,
    cx: &Context<ThreadView>,
) -> AnyElement {
    let colors = &cx.theme().colors;
    let subagent = state.subagent;
    let id = subagent.call;
    let group: SharedString = format!("subagent-{id}").into();
    let awaiting = (state.items.iter()).any(|item| timeline.awaiting.contains(&item.id));
    let dot = match subagent.status {
        _ if awaiting => Color::Warning,
        ItemStatus::InProgress => Color::Accent,
        ItemStatus::Completed => Color::Success,
        ItemStatus::Failed => Color::Danger,
        ItemStatus::Interrupted | ItemStatus::Unknown => Color::Muted,
    };
    let avatar = div()
        .relative()
        .flex_none()
        .size(AVATAR)
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(colors.raised)
        .child(status::thread_icon(timeline.harness))
        .child(
            div()
                .absolute()
                .right(px(-2.))
                .bottom(px(-2.))
                .size(px(11.))
                .rounded_full()
                .border_2()
                .border_color(colors.bg)
                .bg(dot.hsla(cx)),
        );
    let preview = match awaiting {
        true => "Waiting for you".to_owned(),
        false => tools::subagent_preview(state, timeline.root),
    };
    let about = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .child(
            div()
                .truncate()
                .text_size(TEXT)
                .line_height(px(18.))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(colors.text)
                .child(tools::title(call)),
        )
        .child(
            div()
                .truncate()
                .text_size(NOTE)
                .line_height(px(16.))
                .text_color(colors.muted)
                .child(preview),
        );
    let took = timeline.elapsed.then(|| {
        let end = subagent.completed_at.unwrap_or_else(Timestamp::now);
        div()
            .flex_none()
            .text_size(NOTE)
            .text_color(faint(cx))
            .child(tools::duration(end.0 - subagent.started_at.0))
    });
    let chevron = Icon::new(IconName::ChevronRight)
        .icon_size(IconSize::XSmall)
        .text_color(faint(cx))
        .group_hover(group.clone(), |style| style.text_color(colors.text));
    keep_press(div().id(ElementId::Name(group.clone())))
        .debug_selector({
            let id = group.clone();
            move || id.to_string()
        })
        .group(group)
        .mx(px(-8.))
        .px(px(8.))
        .py(px(5.))
        .rounded(px(8.))
        .flex()
        .items_center()
        .gap(px(10.))
        .whitespace_nowrap()
        .cursor_pointer()
        .hover(|style| style.bg(colors.hover.opacity(0.6)))
        .on_click(cx.listener(move |this, _, _, cx| this.open_subagent(id, cx)))
        .child(avatar)
        .child(about)
        .children(took)
        .child(chevron)
        .into_any_element()
}

fn tool_row(item: &Item, call: &ToolCall, timeline: &Timeline) -> Row {
    let live = item.status == ItemStatus::InProgress;
    let kune = tools::kune_tool(call);
    let icon = match &kune {
        Some(_) if tools::uses_apps(call) => IconName::Pointer,
        Some(_) => IconName::Kune,
        None => call_icon(call),
    };
    let wording = tools::own_wording(call);
    let mcp = mcp::mcp_call(call).filter(|_| wording.is_none());
    let purpose = tools::purpose(call);
    let verb: SharedString = match (&wording, &mcp, &purpose) {
        (Some(wording), ..) => (if live { wording.live } else { wording.done }).into(),
        (_, Some(mcp), _) => (if live { &mcp.live } else { &mcp.done }).clone().into(),
        (.., Some(_)) => SharedString::default(),
        _ => {
            let (live_verb, done_verb) = tools::verbs(call.tool);
            (if live { live_verb } else { done_verb }).into()
        }
    };
    let mut row = Row::new(format!("tool-{}", item.id), icon, verb);
    row.live = live;
    if let Some(mcp) = mcp.as_ref().filter(|_| !mcp::is_github(call)) {
        row.notes.push(Note::Faint(mcp.server.clone().into()));
    }
    let path = tools::path_of(call);
    row.target = match (wording, call.tool) {
        (Some(wording), _) => {
            (!wording.target.is_empty()).then(|| Target::Text(wording.target.into()))
        }
        (None, _) if mcp.is_some() => mcp.and_then(|mcp| {
            let target = SharedString::from(mcp.target);
            match mcp.detail {
                Some(detail) => Some(Target::Call(target, detail.into())),
                None => (!target.is_empty()).then_some(Target::Text(target)),
            }
        }),
        (None, ToolKind::Shell) => {
            let command = tools::command(call).into();
            Some(match purpose {
                Some(purpose) => Target::Purpose(purpose.into(), command),
                None => Target::Text(command),
            })
        }
        (None, ToolKind::Search) => Some(Target::Pattern(tools::title(call).into())),
        (None, ToolKind::Read | ToolKind::Edit | ToolKind::Write) => Some(match &path {
            Some(path) => Target::Path(path.clone()),
            None => Target::Text(tools::title(call).into()),
        }),
        (None, _) => {
            let title = tools::title(call).into();
            Some(match tools::detail(call) {
                Some(detail) => Target::Call(title, detail.into()),
                None => Target::Text(title),
            })
        }
    };
    row.copy = tools::copy_text(call);
    if matches!(call.tool, ToolKind::Read | ToolKind::Edit | ToolKind::Write) {
        let line = tools::read_start(call);
        row.file = (path.as_deref().zip(timeline.root))
            .and_then(|(path, root)| FilePlace::of_path(path, line, root));
    }

    let failed = item.status == ItemStatus::Failed;
    let output = call.output.as_deref();
    match call.tool {
        ToolKind::Read => row
            .notes
            .extend(tools::read_range(call).map(|r| Note::Faint(r.into()))),
        ToolKind::Edit | ToolKind::Write if !failed => {
            row.notes.push(Note::Counts(tools::change(call)))
        }
        ToolKind::Search | ToolKind::Other if !failed => {
            if let Some(found) = tools::web_answer(call) {
                row.notes.push(Note::Sites(shown_sites(&found.pages)));
            }
            let hits = tools::search_hits(call).filter(|_| !live);
            let note = hits.or_else(|| tools::steps_note(call));
            row.notes.extend(note.map(|note| Note::Faint(note.into())))
        }
        _ => {}
    }
    let open = timeline.openness(Fold::Tool(item.id)) > 0.;
    let told_from = match call.tool == ToolKind::Shell && (live || open) {
        true => 1000,
        false => SLOW_MS,
    };
    let slow = item_duration(item).filter(|ms| timeline.elapsed && *ms >= told_from);
    if let Some(ms) = slow {
        row.notes.push(Note::Faint(tools::duration(ms).into()));
    }
    let question = call.tool == ToolKind::Question;
    let secret = tools::asks_for_secret(call);
    if timeline.awaiting.contains(&item.id) && live {
        let note = if question || secret {
            "needs answer"
        } else {
            "needs approval"
        };
        row.notes.push(Note::Warning(note.into()));
    }
    match item.status {
        ItemStatus::Failed if tools::is_denied(output) => {
            let note = match (question, secret) {
                (true, _) => "skipped",
                (_, true) => "declined",
                _ => "denied",
            };
            row.notes.push(Note::Faint(note.into()))
        }
        ItemStatus::Completed if secret => row.notes.push(Note::Faint("saved".into())),
        ItemStatus::Completed if tools::asks_for_approval(call) => {
            row.notes.push(Note::Faint("approved".into()))
        }
        ItemStatus::Failed => row.notes.push(Note::Danger(tools::failure(output).into())),
        ItemStatus::Interrupted => row.notes.push(Note::Faint("stopped".into())),
        _ => {}
    }
    row
}

/// The first few sites a web search found, by their own pages.
pub(crate) fn shown_sites(pages: &[tools::WebPage]) -> Vec<SharedString> {
    let mut homes: Vec<SharedString> = Vec::new();
    for page in pages {
        if homes.len() < SITES_SHOWN && !homes.iter().any(|home| *home == page.home) {
            homes.push(page.home.clone().into());
        }
    }
    homes
}

fn item_duration(item: &Item) -> Option<i64> {
    let end = match item.status {
        ItemStatus::InProgress => Timestamp::now(),
        _ => item.completed_at?,
    };
    Some(end.0 - item.created_at.0)
}

fn call_icon(call: &ToolCall) -> IconName {
    match (call.tool, call.name.as_str()) {
        (ToolKind::Other, "sleep") => IconName::MoonSleep,
        (ToolKind::Other, "TaskStop") => IconName::StopCircle,
        _ if tools::is_generation(call) => IconName::Image,
        _ if tools::web_search(call).is_some() => IconName::ToolFetch,
        _ if mcp::is_github(call) => IconName::Github,
        (ToolKind::Other, name) if tools::is_mcp(name) => IconName::Plug,
        (kind, _) => tool_icon(kind),
    }
}

pub(crate) fn tool_icon(kind: ToolKind) -> IconName {
    match kind {
        ToolKind::Shell => IconName::ToolShell,
        ToolKind::Read => IconName::ToolRead,
        ToolKind::Edit => IconName::ToolEdit,
        ToolKind::Write => IconName::ToolWrite,
        ToolKind::Search => IconName::Search,
        ToolKind::Fetch => IconName::ToolFetch,
        ToolKind::Task => IconName::ToolTask,
        ToolKind::Question => IconName::Question,
        ToolKind::Other => IconName::ToolOther,
    }
}

/// Whether a call's row opens; matches `tool_body` and `diff_body` without building them.
fn has_body(item: &Item, call: &ToolCall) -> bool {
    let output = call.output.as_deref().is_some_and(|o| !o.trim().is_empty());
    match call.tool {
        ToolKind::Shell => true,
        ToolKind::Read | ToolKind::Edit | ToolKind::Write => {
            (output && item.status == ItemStatus::Failed) || tools::has_diff(item, call)
        }
        ToolKind::Question if !tools::asked(call).is_empty() => true,
        _ => output || tools::invocation(call).is_some(),
    }
}

/// What a row opens onto: a command's output, a call's input and output, or why it failed.
/// Reads, edits and writes open onto `diff_body`.
fn tool_body(
    item: &Item,
    call: &ToolCall,
    markdown: Option<&Markdown>,
    timeline: &Timeline,
    cx: &Context<ThreadView>,
) -> Option<AnyElement> {
    let failed = item.status == ItemStatus::Failed;
    let output = call.output.as_deref().filter(|o| !o.trim().is_empty());
    if let Some(facts) = tools::whoami_facts(call).filter(|_| !failed) {
        return Some(facts_body(facts, cx));
    }
    if let Some(threads) = tools::listed_threads(call).filter(|_| !failed) {
        return Some(threads_body(threads, cx));
    }
    if let Some(read) = tools::read_thread(call).filter(|_| !failed) {
        return Some(read_thread_body(read, cx));
    }
    if let Some(waited) = tools::waited(call).filter(|_| !failed) {
        return Some(waited_body(item.id, waited, markdown, timeline, cx));
    }
    if let Some(found) = tools::web_answer(call).filter(|_| !failed) {
        return Some(web_body(item.id, found, markdown, timeline, cx));
    }
    if let Some(agents) = tools::listed_agents(call).filter(|_| !failed) {
        return Some(agents_body(item.id, agents, timeline, cx));
    }
    if let Some(stopped) = tools::stopped(call).filter(|_| !failed) {
        return Some(stopped_body(stopped, cx));
    }
    if let Some(sent) = tools::sent(call) {
        let error = output.filter(|_| failed);
        return Some(sent_body(item.id, sent, error, timeline, cx));
    }
    if let Some(things) = mcp::listed_things(call).filter(|_| !failed) {
        return Some(things_body(item.id, things, timeline, cx));
    }
    if let Some(files) = output::found_files(call).filter(|_| !failed) {
        return Some(found_body(item.id, call, &files, timeline, cx));
    }
    match call.tool {
        ToolKind::Shell => Some(shell_body(item, call, timeline, cx)),
        ToolKind::Read | ToolKind::Edit | ToolKind::Write => {
            let output = output.filter(|_| failed)?;
            Some(output_box(None, Some(output), true, cx))
        }
        ToolKind::Question if !tools::asked(call).is_empty() => {
            let error = output.filter(|_| failed && !tools::is_denied(output));
            Some(question_body(tools::asked(call), error, cx))
        }
        _ => {
            // What Kune's own tools were asked is mostly IDs: noise beside an answer.
            let invocation = tools::invocation(call)
                .filter(|_| output.is_none() || tools::kune_tool(call).is_none());
            if invocation.is_none() && output.is_none() {
                return None;
            }
            let spread = output.and_then(mcp::spread_json);
            let output = spread.as_deref().or(output);
            Some(output_box(invocation.as_deref(), output, failed, cx))
        }
    }
}

fn diff_body(
    id: ItemId,
    open: &OpenDiff,
    timeline: &Timeline,
    cx: &Context<ThreadView>,
) -> AnyElement {
    let mut view = DiffView::new(&open.diff, format!("diff-{id}"))
        .selection(timeline.selection)
        .frameless();
    if !timeline.whole_diffs.contains(&id) {
        let this = cx.entity().downgrade();
        view = view.max_lines(MAX_LINES).on_show_all(move |_, cx| {
            this.update(cx, |this, cx| this.show_whole_diff(id, cx))
                .ok();
        });
    }
    div().child(view.render(cx)).into_any_element()
}

// The whole command, then its output without what says little (`output::digest`).
fn shell_body(
    item: &Item,
    call: &ToolCall,
    timeline: &Timeline,
    cx: &Context<ThreadView>,
) -> AnyElement {
    let colors = &cx.theme().colors;
    let failed = item.status == ItemStatus::Failed && !tools::is_denied(call.output.as_deref());
    let fold = Fold::More(item.id);
    let whole = timeline.open.is_open(&fold);
    let command: Vec<&str> = tools::whole_command(call).lines().collect();
    let left_out = match whole {
        true => 0,
        false => command.len().saturating_sub(MAX_LINES),
    };
    let command = format!("$ {}", command[..command.len() - left_out].join("\n"));

    let output = call.output.as_deref().unwrap_or_default();
    let max = if whole { WHOLE_LINES } else { MAX_LINES };
    let pieces = output::digest(output, failed, whole, max);
    let can_grow = !whole
        && (left_out > 0
            || pieces
                .iter()
                .any(|piece| matches!(piece, Piece::Hidden { .. })));
    let bar = |ix: usize, label: String| {
        let id = SharedString::from(format!("more-{}-{ix}", item.id));
        let (hover, text) = (colors.hover, colors.text);
        keep_press(div().id(ElementId::Name(id.clone())))
            .debug_selector(move || id.to_string())
            .mx(px(-12.))
            .my(px(4.))
            .h(px(24.))
            .px(px(12.))
            .flex()
            .items_center()
            .bg(colors.raised)
            .font_family(ui::SANS)
            .cursor_pointer()
            .hover(move |style| style.bg(hover).text_color(text))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(fold, cx)))
            .child(label)
            .into_any_element()
    };
    let shown = pieces
        .into_iter()
        .enumerate()
        .map(|(ix, piece)| match piece {
            Piece::Lines(block) => div()
                .flex()
                .flex_col()
                .children(block.into_iter().map(|text| toned_line(text, cx)))
                .into_any_element(),
            Piece::Failure(block) => div()
                .mx(px(-12.))
                .my(px(2.))
                .py(px(2.))
                .pl(px(10.))
                .pr(px(12.))
                .flex()
                .flex_col()
                .border_l_2()
                .border_color(colors.danger)
                .bg(colors.danger.opacity(0.09))
                .text_color(colors.text)
                .children(block.into_iter().map(|text| line(text.to_owned())))
                .into_any_element(),
            Piece::Hidden { lines, passes } => {
                let what = match passes {
                    true => tools::plural(lines, "passing test", "passing tests"),
                    false => tools::plural(lines, "more line", "more lines"),
                };
                match whole {
                    true => line(what).into_any_element(),
                    false => bar(ix, format!("Show {what}")),
                }
            }
        });
    let rest = (can_grow && left_out > 0).then(|| {
        let what = tools::plural(left_out, "more line", "more lines");
        bar(usize::MAX, format!("Show {what} of the command"))
    });
    div()
        .child(
            code(cx)
                .child(div().text_color(colors.text).child(command))
                .children(rest)
                .children(shown)
                .when(whole, |this| this.child(bar(0, "Show less".into()))),
        )
        .into_any_element()
}

// Passes and failures in their colors.
fn toned_line(text: &str, cx: &App) -> gpui::Div {
    let colors = &cx.theme().colors;
    line(text.to_owned()).when_some(tools::tone(text), |this, tone| {
        this.text_color(match tone {
            tools::Tone::Pass => colors.success,
            tools::Tone::Fail => colors.danger,
        })
    })
}

// What a search found, by file, with what it matched marked. A click opens the file there.
fn found_body(
    id: ItemId,
    call: &ToolCall,
    files: &[FoundFile],
    timeline: &Timeline,
    cx: &Context<ThreadView>,
) -> AnyElement {
    let colors = &cx.theme().colors;
    let pattern = tools::title(call);
    let any_case = call.input["-i"] == true;
    let mark = HighlightStyle {
        color: Some(colors.text),
        background_color: Some(colors.warning.opacity(0.24)),
        ..HighlightStyle::default()
    };
    let mut row = 0;
    let mut opening = |path: &str, line: Option<u32>| {
        let name = SharedString::from(format!("found-{id}-{row}"));
        row += 1;
        let place = (timeline.root).and_then(|root| FilePlace::of_path(path, line, root));
        let text = colors.text;
        div()
            .id(ElementId::Name(name.clone()))
            .debug_selector(move || name.to_string())
            .flex()
            .items_center()
            .whitespace_nowrap()
            .when_some(place, |this, place| {
                keep_press(this)
                    .cursor_pointer()
                    .hover(move |style| style.text_color(text))
                    .on_click(cx.listener(move |this, _, _, cx| this.open_file(place.clone(), cx)))
            })
    };
    let mut left = FOUND_LINES;
    let mut hidden = 0;
    let mut rows: Vec<AnyElement> = Vec::new();
    for (ix, file) in files.iter().enumerate() {
        let taken = file.hits.len().max(1).min(left);
        hidden += file.hits.len().max(1) - taken;
        left -= taken;
        if taken == 0 {
            continue;
        }
        let (dir, name) = tools::split_path(file.path, timeline.root);
        rows.push(
            opening(file.path, file.hits.first().and_then(|hit| hit.line))
                .when(ix > 0 && !file.hits.is_empty(), |this| this.mt(px(6.)))
                .h(px(22.))
                .gap(px(7.))
                .text_size(TextSize::Medium.px())
                .text_color(soft(cx))
                .child(FileIcon::new(&name).icon_size(GLYPH))
                .child(div().min_w_0().truncate().child(name))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(NOTE)
                        .text_color(faint(cx))
                        .child(dir.trim_end_matches('/').to_owned()),
                )
                .into_any_element(),
        );
        for hit in file.hits.iter().take(taken) {
            let text = hit.text.trim();
            let marks = output::matches(&pattern, text, any_case);
            let text = StyledText::new(text.to_owned())
                .with_highlights(marks.into_iter().map(|range| (range, mark)));
            rows.push(
                opening(file.path, hit.line)
                    .h(px(20.))
                    .gap(px(12.))
                    .font_family(MONOSPACE)
                    .text_size(NOTE)
                    .text_color(colors.muted)
                    .child(
                        div()
                            .flex_none()
                            .w(px(34.))
                            .flex()
                            .justify_end()
                            .text_color(faint(cx))
                            .children(hit.line.map(|line| line.to_string())),
                    )
                    .child(div().min_w_0().truncate().child(text))
                    .into_any_element(),
            );
        }
    }
    let path = output::searched_in(call);
    let asked = (path.is_some() || pattern.chars().count() > LONG_PATTERN).then(|| {
        let asked = match path {
            Some(path) => format!("{pattern} in {path}"),
            None => pattern.clone(),
        };
        div()
            .pb(px(4.))
            .font_family(MONOSPACE)
            .text_size(NOTE)
            .line_height(LINE)
            .text_color(faint(cx))
            .child(asked)
    });
    let more = (hidden > 0).then(|| {
        div()
            .text_size(NOTE)
            .text_color(colors.muted)
            .child(tools::plural(hidden, "more line", "more lines"))
    });
    let body = (div().flex().flex_col())
        .children(asked)
        .children(rows)
        .children(more);
    let (body, more) = cut_card(id, body, timeline, cx);
    div()
        .child(div().px(px(12.)).py(px(8.)).child(body).children(more))
        .into_any_element()
}

// The things an MCP server listed, a row each. One with a page opens it.
fn things_body(
    id: ItemId,
    things: Vec<mcp::ListedThing>,
    timeline: &Timeline,
    cx: &Context<ThreadView>,
) -> AnyElement {
    let colors = &cx.theme().colors;
    let hidden = things.len().saturating_sub(FOUND_LINES);
    let none = things.is_empty().then(|| {
        Text::new("Nothing found")
            .size(TextSize::Medium)
            .color(Color::Muted)
    });
    let note = |text: String| {
        div()
            .flex_none()
            .text_size(NOTE)
            .text_color(colors.muted)
            .child(text)
    };
    let text = colors.text;
    let rows = (things.into_iter().take(FOUND_LINES).enumerate()).map(|(ix, thing)| {
        let name = SharedString::from(format!("listed-{id}-{ix}"));
        div()
            .id(ElementId::Name(name.clone()))
            .debug_selector(move || name.to_string())
            .h(px(24.))
            .flex()
            .items_center()
            .gap(px(10.))
            .whitespace_nowrap()
            .text_color(soft(cx))
            .when_some(thing.url, |this, url| {
                keep_press(this)
                    .cursor_pointer()
                    .hover(move |style| style.text_color(text))
                    .on_click(move |_, _, cx| cx.open_url(&url))
            })
            .children(thing.number.map(note))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(TextSize::Medium.px())
                    .child(thing.title),
            )
            .children(thing.state.map(note))
    });
    let body = (div().flex().flex_col())
        .children(none)
        .children(rows)
        .children((hidden > 0).then(|| note(format!("{hidden} more"))));
    let (body, more) = cut_card(id, body, timeline, cx);
    div()
        .child(div().px(px(12.)).py(px(8.)).child(body).children(more))
        .into_any_element()
}

fn output_box(
    invocation: Option<&str>,
    output: Option<&str>,
    failed: bool,
    cx: &App,
) -> AnyElement {
    let colors = &cx.theme().colors;
    div()
        .child(
            code(cx)
                .gap(px(6.))
                .children(invocation.map(|text| lines(text, false, cx).text_color(colors.text)))
                .children(output.map(|text| lines(text, failed, cx))),
        )
        .into_any_element()
}

// Each question with its options, the picked ones checked; the user's own words after them.
// Unanswered (skipped, or still waiting) leaves nothing checked.
fn question_body(asked: Vec<tools::Asked>, error: Option<&str>, cx: &App) -> AnyElement {
    let choice = |label: String, picked: bool| {
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .min_h(px(20.))
            .child(div().flex_none().size(px(12.)).when(picked, |this| {
                this.child(
                    Icon::new(IconName::Check)
                        .icon_size(IconSize::XSmall)
                        .color(Color::Accent),
                )
            }))
            .child(
                div().flex_1().min_w_0().child(
                    Text::new(label)
                        .size(TextSize::Medium)
                        .color(if picked { Color::Default } else { Color::Muted })
                        .truncate(true),
                ),
            )
    };
    let questions = asked.into_iter().map(|asked| {
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                div().pb(px(2.)).child(
                    Text::new(asked.question)
                        .size(TextSize::Medium)
                        .weight(gpui::FontWeight::MEDIUM),
                ),
            )
            .children((asked.options.into_iter()).map(|(label, picked)| choice(label, picked)))
            .children(asked.own.map(|own| choice(format!("“{own}”"), true)))
    });
    div()
        .child(
            div()
                .px(px(12.))
                .py(px(10.))
                .flex()
                .flex_col()
                .gap(px(12.))
                .children(questions),
        )
        .children(error.map(|error| code(cx).child(lines(error, true, cx))))
        .into_any_element()
}

// A label column and a value each; IDs and paths in mono, cut at the end when too long.
fn facts_body(facts: Vec<tools::Fact>, cx: &App) -> AnyElement {
    let colors = &cx.theme().colors;
    let rows = facts.into_iter().map(|fact| {
        let value = match fact.mono {
            true => div()
                .font_family(MONOSPACE)
                .text_size(NOTE)
                .text_color(colors.muted)
                .whitespace_nowrap()
                .truncate()
                .child(fact.value)
                .into_any_element(),
            false => Text::new(fact.value)
                .size(TextSize::Medium)
                .truncate(true)
                .into_any_element(),
        };
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .min_h(px(22.))
            .child(
                div().flex_none().w(px(72.)).child(
                    Text::new(fact.label)
                        .size(TextSize::Medium)
                        .color(Color::Muted),
                ),
            )
            .child(div().flex_1().min_w_0().child(value))
    });
    div()
        .child(
            div()
                .px(px(12.))
                .py(px(8.))
                .flex()
                .flex_col()
                .children(rows),
        )
        .into_any_element()
}

// A row per thread as the sidebar shows it: its status (or harness) mark and title, then its
// project, model, branch and age, quiet.
fn threads_body(threads: Vec<tools::ListedThread>, cx: &App) -> AnyElement {
    let colors = &cx.theme().colors;
    let now = Timestamp::now().0;
    let note = || {
        div()
            .flex_none()
            .whitespace_nowrap()
            .text_size(NOTE)
            .text_color(colors.muted)
    };
    let rows = threads.into_iter().enumerate().map(|(ix, thread)| {
        let mut icon = ThreadStatusIcon::new(thread.status);
        if let Some(harness) = thread.harness {
            icon = icon.harness(harness);
        }
        let about: Vec<String> = [thread.project, thread.model]
            .into_iter()
            .flatten()
            .chain(thread.updated_at.map(|at| relative_time(at.0, now)))
            .collect();
        div()
            .id(("listed-thread", ix))
            .flex()
            .items_center()
            .gap(px(8.))
            .min_h(px(24.))
            .child(icon)
            .child(
                div().flex_1().min_w_0().child(
                    Text::new(thread.title)
                        .size(TextSize::Medium)
                        .truncate(true),
                ),
            )
            .children(thread.branch.map(|branch| {
                note()
                    .max_w(px(160.))
                    .truncate()
                    .font_family(MONOSPACE)
                    .child(branch)
            }))
            .when(!about.is_empty(), |this| {
                this.child(note().child(about.join(" · ")))
            })
    });
    let body = div().px(px(12.)).py(px(8.)).flex().flex_col();
    let body = match rows.len() {
        0 => body.child(
            Text::new("No other threads")
                .size(TextSize::Medium)
                .color(Color::Muted),
        ),
        _ => body.children(rows),
    };
    div().child(body).into_any_element()
}

// The other thread as a short transcript: messages up to three lines each, a quiet line per tool
// call or edited file, errors in red; what wasn't read summed up at the top.
fn read_thread_body(read: tools::ReadThread, cx: &App) -> AnyElement {
    let colors = &cx.theme().colors;
    let note = || {
        div()
            .flex_none()
            .whitespace_nowrap()
            .text_size(NOTE)
            .text_color(colors.muted)
    };
    let mark = |icon: Icon| {
        div()
            .flex_none()
            .h(px(20.))
            .flex()
            .items_center()
            .child(icon)
    };
    let quiet = |name: IconName| {
        Icon::new(name)
            .icon_size(IconSize::Small)
            .color(Color::Muted)
    };
    let message = |text: String| {
        div()
            .flex_1()
            .min_w_0()
            .text_size(TextSize::Medium.px())
            .line_height(px(20.))
            .text_color(colors.text)
            .text_ellipsis()
            .line_clamp(3)
            .child(text.trim().to_owned())
    };
    let call = |name: String, target: String| {
        div()
            .flex_1()
            .min_w_0()
            .h(px(20.))
            .flex()
            .items_center()
            .gap(px(6.))
            .child(note().child(name))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_family(MONOSPACE)
                    .text_size(NOTE)
                    .text_color(colors.text)
                    .child(target),
            )
    };
    let rows = read.entries.into_iter().enumerate().map(|(ix, entry)| {
        let (icon, content) = match entry.kind {
            tools::ReadKind::User(text) => (quiet(IconName::User), message(text)),
            tools::ReadKind::Assistant(text) => {
                (status::thread_icon(read.harness.as_ref()), message(text))
            }
            tools::ReadKind::Edit(file) => (quiet(IconName::ToolEdit), call("Edited".into(), file)),
            tools::ReadKind::Tool { kind, name, title } => {
                let icon = match tools::is_mcp(&name) {
                    true => IconName::Plug,
                    false => tool_icon(kind),
                };
                (quiet(icon), call(name, title))
            }
            tools::ReadKind::Error(text) => (
                Icon::new(IconName::DangerCircle)
                    .icon_size(IconSize::Small)
                    .color(Color::Danger),
                message(text).text_color(colors.danger),
            ),
        };
        div()
            .id(("read-entry", ix))
            .flex()
            .items_start()
            .gap(px(8.))
            .py(px(2.))
            .child(mark(icon))
            .child(content)
            .children(
                (entry.status).map(|status| note().h(px(20.)).flex().items_center().child(status)),
            )
    });
    let earlier =
        (read.earlier > 0).then(|| note().pb(px(4.)).child(format!("{} earlier", read.earlier)));
    let body = div().px(px(12.)).py(px(8.)).flex().flex_col();
    let body = match rows.len() {
        0 => body.child(
            Text::new("Nothing yet")
                .size(TextSize::Medium)
                .color(Color::Muted),
        ),
        _ => body.children(earlier).children(rows),
    };
    div().child(body).into_any_element()
}

// The other thread's answer as it came back, its mark beside it; while it still works (or waits
// for the user), a quiet line saying so.
fn waited_body(
    id: ItemId,
    waited: tools::Waited,
    markdown: Option<&Markdown>,
    timeline: &Timeline,
    cx: &Context<ThreadView>,
) -> AnyElement {
    let colors = &cx.theme().colors;
    let mut icon = ThreadStatusIcon::new(waited.status);
    if let Some(harness) = waited.harness {
        icon = icon.harness(harness);
    }
    let still = match waited.status {
        protocol::ThreadStatus::Running => Some("Still working"),
        protocol::ThreadStatus::AwaitingApproval => Some("Waiting for you"),
        _ => None,
    };
    let text = |text: String, color| {
        div()
            .flex_1()
            .min_w_0()
            .text_size(TextSize::Medium.px())
            .line_height(px(20.))
            .text_color(color)
            .child(text.trim().to_owned())
    };
    let answer = match (still, waited.answer) {
        (Some(still), _) => text(still.into(), colors.muted),
        (None, None) => text("No answer".into(), colors.muted),
        (None, Some(answer)) => {
            let body = match markdown {
                Some(markdown) => render_markdown_in(
                    markdown,
                    format!("markdown-{id}"),
                    MarkdownStyle::default(),
                    timeline.selection,
                    Embeds {
                        open: Some(&open_link(cx)),
                        ..Embeds::default()
                    },
                    cx,
                ),
                None => text(answer, colors.text).into_any_element(),
            };
            let (body, more) = cut_card(id, body, timeline, cx);
            div()
                .flex_1()
                .min_w_0()
                .text_color(colors.text)
                .child(body)
                .children(more)
        }
    };
    div()
        .child(
            div()
                .px(px(12.))
                .py(px(8.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .flex()
                        .items_start()
                        .gap(px(8.))
                        .child(div().h(px(20.)).flex().items_center().child(icon))
                        .child(answer),
                )
                .children((waited.error).map(|error| text(error, colors.danger).pl(px(22.)))),
        )
        .into_any_element()
}

// Who a thread's message went to, quiet, then the message itself; why it failed, if it did.
fn sent_body(
    id: ItemId,
    sent: tools::Sent,
    error: Option<&str>,
    timeline: &Timeline,
    cx: &Context<ThreadView>,
) -> AnyElement {
    let colors = &cx.theme().colors;
    let text = |text: &str, color| {
        div()
            .text_size(TextSize::Medium.px())
            .line_height(px(20.))
            .text_color(color)
            .child(text.trim().to_owned())
    };
    let to = sent.agent.map(|agent| {
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(20.))
            .child(status::thread_icon(sent.harness.as_ref()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(NOTE)
                    .text_color(colors.muted)
                    .child(agent),
            )
    });
    let (body, more) = cut_card(id, text(&sent.text, colors.text), timeline, cx);
    div()
        .child(
            div()
                .px(px(12.))
                .py(px(8.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .children(to)
                .child(div().child(body).children(more))
                .children(error.map(|error| text(error, colors.danger))),
        )
        .into_any_element()
}

// Each agent's mark and name, then its models with the effort levels they take.
fn agents_body(
    id: ItemId,
    agents: Vec<tools::ListedAgent>,
    timeline: &Timeline,
    cx: &Context<ThreadView>,
) -> AnyElement {
    let colors = &cx.theme().colors;
    let note = |text: String| {
        div()
            .flex_none()
            .whitespace_nowrap()
            .text_size(NOTE)
            .text_color(colors.muted)
            .child(text)
    };
    let row = || div().flex().items_center().gap(px(8.)).h(px(22.));
    let name = |text: Text| {
        div()
            .min_w_0()
            .child(text.size(TextSize::Medium).truncate(true))
    };
    let groups = agents.into_iter().map(|agent| {
        let about = match (agent.installed, agent.models.is_empty()) {
            (false, _) => Some("Not installed"),
            (true, true) => Some("No models listed"),
            (true, false) => None,
        };
        let models = (agent.models.into_iter())
            .filter(|_| agent.installed)
            .map(|model| {
                row()
                    .pl(INDENT)
                    .child(name(Text::new(model.name).color(Color::Muted)))
                    .children(model.default.then(|| note("default".into())))
                    .child(div().flex_1())
                    .children(model.efforts.map(note))
            });
        div()
            .flex()
            .flex_col()
            .child(
                row()
                    .child(status::thread_icon(agent.harness.as_ref()))
                    .child(name(Text::new(agent.name).weight(gpui::FontWeight::MEDIUM)))
                    .child(div().flex_1())
                    .children(about.map(|about| note(about.into()))),
            )
            .children(models)
    });
    let body = match groups.len() {
        0 => note("No agents".into()),
        _ => div().flex().flex_col().gap(px(6.)).children(groups),
    };
    let (body, more) = cut_card(id, body, timeline, cx);
    div()
        .child(div().px(px(12.)).py(px(8.)).child(body).children(more))
        .into_any_element()
}

// What came of stopping a thread, and which agent it runs.
fn stopped_body(stopped: tools::Stopped, cx: &App) -> AnyElement {
    let what = match stopped.outcome {
        tools::StopOutcome::Stopped => "Stopped its turn",
        tools::StopOutcome::Stopping => "Asked to stop, still finishing",
        tools::StopOutcome::NotWorking => "Wasn't working, nothing to stop",
    };
    let agent = stopped.agent.map(|agent| {
        div()
            .flex_none()
            .text_size(NOTE)
            .text_color(cx.theme().colors.muted)
            .child(agent)
    });
    div()
        .child(
            div()
                .px(px(12.))
                .py(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(status::thread_icon(stopped.harness.as_ref()))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Text::new(what).size(TextSize::Medium).truncate(true)),
                )
                .children(agent),
        )
        .into_any_element()
}

fn cut_card(
    id: ItemId,
    body: impl IntoElement,
    timeline: &Timeline,
    cx: &Context<ThreadView>,
) -> (AnyElement, Option<AnyElement>) {
    let cut = Cut {
        id: format!("card-{id}"),
        fold: Fold::More(id),
        height: CARD_HEIGHT,
        fade: px(30.),
        background: cx.theme().colors.surface,
    };
    cut_short(cut, body, timeline, cx)
}

// The pages a web search found, then what the search made of them.
fn web_body(
    id: ItemId,
    found: tools::WebAnswer,
    markdown: Option<&Markdown>,
    timeline: &Timeline,
    cx: &Context<ThreadView>,
) -> AnyElement {
    let colors = &cx.theme().colors;
    let text = colors.text;
    let none = found.pages.is_empty().then(|| {
        Text::new("No results")
            .size(TextSize::Medium)
            .color(Color::Muted)
    });
    let pages = found.pages.into_iter().enumerate().map(|(ix, page)| {
        let icon = timeline.link_previews.map(|_| {
            site_icon(&page.home, timeline, cx).unwrap_or_else(|| {
                Icon::new(IconName::Globe)
                    .icon_size(IconSize::Small)
                    .color(Color::Muted)
                    .into_any_element()
            })
        });
        let name = SharedString::from(format!("web-{id}-{ix}"));
        let url = page.url;
        keep_press(
            div()
                .id(ElementId::Name(name.clone()))
                .debug_selector(|| name.to_string())
                .group(name.clone())
                .h(px(24.))
                .flex()
                .items_center()
                .gap(px(9.))
                .whitespace_nowrap()
                .cursor_pointer()
                .on_click(move |_, _, cx| cx.open_url(&url))
                .children(icon)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(TextSize::Medium.px())
                        .text_color(soft(cx))
                        .group_hover(name, move |style| style.text_color(text))
                        .child(page.title),
                )
                .child(
                    div()
                        .flex_none()
                        .max_w(px(220.))
                        .truncate()
                        .text_size(NOTE)
                        .text_color(colors.muted)
                        .child(page.site),
                ),
        )
    });
    let summary = found.summary.map(|summary| match markdown {
        Some(markdown) => render_markdown_in(
            markdown,
            format!("markdown-{id}"),
            MarkdownStyle::default(),
            timeline.selection,
            Embeds {
                open: Some(&open_link(cx)),
                ..Embeds::default()
            },
            cx,
        ),
        None => div()
            .text_size(TextSize::Medium.px())
            .line_height(px(20.))
            .child(summary)
            .into_any_element(),
    });
    let body = div()
        .flex()
        .flex_col()
        .children(none)
        .children(pages)
        .children(summary.map(|summary| {
            div()
                .mt(px(8.))
                .pt(px(8.))
                .border_t_1()
                .border_color(colors.border)
                .text_color(soft(cx))
                .child(summary)
        }));
    let (body, more) = cut_card(id, body, timeline, cx);
    div()
        .child(div().px(px(12.)).py(px(8.)).child(body).children(more))
        .into_any_element()
}

fn code(cx: &App) -> gpui::Div {
    div()
        .px(px(12.))
        .py(px(8.))
        .flex()
        .flex_col()
        .overflow_hidden()
        .font_family(MONOSPACE)
        .text_size(NOTE)
        .line_height(px(18.))
        .text_color(cx.theme().colors.muted)
}

fn line(text: impl Into<SharedString>) -> gpui::Div {
    div()
        .min_h(px(18.))
        .whitespace_nowrap()
        .truncate()
        .child(text.into())
}

/// Verbatim lines, at most `MAX_LINES`; all in red if `failed`.
fn lines(text: &str, failed: bool, cx: &App) -> gpui::Div {
    let colors = &cx.theme().colors;
    let all: Vec<&str> = text.trim_end().lines().collect();
    let hidden = all.len().saturating_sub(MAX_LINES);
    let more = (hidden > 0)
        .then(|| line(tools::plural(hidden, "more line", "more lines")).text_color(colors.muted));
    div()
        .flex()
        .flex_col()
        .when(failed, |this| this.text_color(colors.danger))
        .children((all.iter().take(MAX_LINES)).map(|text| line(text.to_string())))
        .children(more)
}

/// The last lines of a command still running, under its row: the newest bright, the oldest
/// fading out once there's more above.
fn live_output(output: &str, cx: &App) -> Option<AnyElement> {
    let colors = &cx.theme().colors;
    let all: Vec<&str> = (output.lines())
        .filter(|line| !line.trim().is_empty())
        .collect();
    let (last, _) = all.split_last()?;
    let from = all.len().saturating_sub(LIVE_LINES);
    let fade = (from > 0).then(|| {
        div()
            .absolute()
            .top_0()
            .left_0()
            .w_full()
            .h(LINE * 3.)
            .rounded_t(CARD_RADIUS - px(1.))
            .bg(linear_gradient(
                180.,
                linear_color_stop(colors.surface, 0.),
                linear_color_stop(colors.surface.opacity(0.), 1.),
            ))
    });
    Some(
        div()
            .ml(INDENT)
            .mt(px(2.))
            .mb(px(8.))
            .relative()
            .rounded(CARD_RADIUS)
            .border_1()
            .border_color(colors.border)
            .bg(colors.surface)
            .overflow_hidden()
            .child(
                code(cx)
                    .children(
                        all[from..all.len() - 1]
                            .iter()
                            .map(|text| line(text.to_string())),
                    )
                    .child(line(last.to_string()).text_color(colors.text)),
            )
            .children(fade)
            .into_any_element(),
    )
}

fn run(kind: RunKind, items: &[Item], timeline: &Timeline, cx: &Context<ThreadView>) -> AnyElement {
    let first = &items[0];
    let fold = Fold::Run(first.id);
    let calls: Vec<(&Item, &ToolCall)> = items
        .iter()
        .filter_map(|item| match &item.kind {
            ItemKind::ToolCall(call) if !is_plumbing(call) => Some((item, call)),
            _ => None,
        })
        .collect();
    let live = items
        .iter()
        .any(|item| item.status == ItemStatus::InProgress)
        // Between two of its calls it doesn't end and start again.
        || timeline.trail.is_on(Stop::Row(first.id));

    let mut row = match kind {
        RunKind::Explored => {
            let count = |kinds: &[ToolKind]| {
                calls
                    .iter()
                    .filter(|(_, call)| kinds.contains(&call.tool))
                    .count()
            };
            let mut files: Vec<(String, Change)> = Vec::new();
            for (_, call) in calls.iter().filter(|(_, call)| call.tool == ToolKind::Read) {
                let path = tools::path_of(call).unwrap_or_else(|| tools::title(call));
                if !files.iter().any(|(known, _)| is_same_path(known, &path)) {
                    files.push((path, Change::default()));
                }
            }
            // Named on the row, so not counted beside it.
            let reads = if files.is_empty() {
                count(&[ToolKind::Read])
            } else {
                0
            };
            let summary = [
                (reads, "file", "files"),
                (count(&[ToolKind::Search]), "search", "searches"),
                (count(&[ToolKind::Fetch]), "page", "pages"),
            ]
            .into_iter()
            .filter(|(n, ..)| *n > 0)
            .map(|(n, one, many)| tools::plural(n, one, many))
            .collect::<Vec<_>>()
            .join(", ");
            let mut row = Row::new(
                format!("run-{}", first.id),
                IconName::Binoculars,
                if live { "Exploring" } else { "Explored" },
            );
            row.live = live;
            if files.is_empty() {
                row.target = Some(Target::Soft(summary.into()));
            } else {
                row.target = Some(Target::Files(files));
                if !summary.is_empty() {
                    row.notes.push(Note::Faint(summary.into()));
                }
            }
            row
        }
        RunKind::Edits => {
            let writes = calls.iter().all(|(_, call)| call.tool == ToolKind::Write);
            let verb = match (live, writes) {
                (true, true) => "Writing",
                (true, false) => "Editing",
                (false, true) => "Wrote",
                (false, false) => "Edited",
            };
            let mut files: Vec<(String, Change)> = Vec::new();
            for (item, call) in &calls {
                let path = tools::path_of(call).unwrap_or_else(|| tools::title(call));
                let change = if item.status == ItemStatus::Failed {
                    Change::default()
                } else {
                    tools::change(call)
                };
                match (files.iter_mut()).find(|(known, _)| is_same_path(known, &path)) {
                    Some((_, total)) => *total += change,
                    None => files.push((path, change)),
                }
            }
            let mut row = Row::new(format!("run-{}", first.id), IconName::ToolEdit, verb);
            row.live = live;
            row.target = Some(Target::Files(files));
            row
        }
        RunKind::Commands => {
            let denied = (calls.iter())
                .filter(|(item, call)| {
                    item.status == ItemStatus::Failed && tools::is_denied(call.output.as_deref())
                })
                .count();
            let failed = (calls.iter())
                .filter(|(item, _)| item.status == ItemStatus::Failed)
                .count()
                - denied;
            let mut row = Row::new(format!("run-{}", first.id), IconName::ToolShell, "Ran");
            let mut programs: Vec<String> = Vec::new();
            for program in calls.iter().filter_map(|(_, call)| tools::program(call)) {
                if !programs.contains(&program) {
                    programs.push(program);
                }
            }
            let count = tools::plural(calls.len(), "command", "commands");
            if programs.is_empty() {
                row.target = Some(Target::Soft(count.into()));
            } else {
                if programs.len() > PROGRAMS_SHOWN || programs.len() < calls.len() {
                    row.notes.push(Note::Faint(count.into()));
                }
                programs.truncate(PROGRAMS_SHOWN);
                row.target = Some(Target::Text(programs.join(", ").into()));
            }
            if failed > 0 {
                row.notes
                    .push(Note::Danger(format!("{failed} failed").into()));
            }
            if denied > 0 {
                row.notes
                    .push(Note::Faint(format!("{denied} denied").into()));
            }
            row
        }
    };
    row.toggle = Some((timeline.openness(fold), fold));
    let row = row.marked(first.id);
    let body = timeline.body(fold, || {
        div()
            .pl(INDENT)
            .flex()
            .flex_col()
            .children(calls.iter().map(|(item, call)| {
                let markdown = timeline.markdown.get(&item.id);
                tool_call(item, call, markdown, false, timeline, cx)
            }))
            .into_any_element()
    });
    div()
        .flex()
        .flex_col()
        .child(row.render(timeline, cx))
        .children(body)
        .into_any_element()
}

fn is_same_path(a: &str, b: &str) -> bool {
    a.replace('\\', "/")
        .eq_ignore_ascii_case(&b.replace('\\', "/"))
}

fn worked(
    id: String,
    label: String,
    fold: Fold,
    openness: f32,
    cx: &Context<ThreadView>,
) -> AnyElement {
    let colors = &cx.theme().colors;
    let idle = colors.muted.opacity(0.85);
    let hovered = colors.text.opacity(0.8);
    let group = SharedString::from(id.clone());
    let chevron = Icon::new(IconName::ChevronRight)
        .icon_size(IconSize::XSmall)
        .text_color(idle)
        .group_hover(group.clone(), move |style| style.text_color(hovered))
        .transform(Transformation::rotate(radians(FRAC_PI_2 * openness)));
    div()
        .pb(px(8.))
        .border_b_1()
        .border_color(colors.border)
        .flex()
        .child(
            keep_press(div().id(ElementId::Name(id.into())))
                .group(group)
                .h(px(24.))
                .flex()
                .items_center()
                .gap(px(6.))
                .cursor_pointer()
                .text_size(TEXT)
                .text_color(idle)
                .hover(move |style| style.text_color(hovered))
                .on_click(cx.listener(move |this, _, _, cx| this.toggle(fold, cx)))
                .child(label)
                .child(chevron),
        )
        .into_any_element()
}

fn reasoning(
    item: &Item,
    text: &str,
    markdown: Option<&Markdown>,
    timeline: &Timeline,
    cx: &Context<ThreadView>,
) -> AnyElement {
    let fold = Fold::Item(item.id);
    let openness = timeline.openness(fold);
    let live = item.status == ItemStatus::InProgress;
    let mut row = Row::new(
        format!("thought-{}", item.id),
        IconName::Brain,
        if live { "Thinking" } else { "Thought" },
    )
    .marked(item.id);
    row.live = live;
    if openness <= 0. {
        row.target = tools::thought_preview(text, live).map(|p| Target::Soft(p.into()));
        if row.target.is_some() && !live {
            row.verb = SharedString::default();
        }
    }
    row.toggle = (!text.trim().is_empty()).then_some((openness, fold));
    let body = markdown.and_then(|markdown| {
        timeline.body(fold, || {
            let style = MarkdownStyle {
                text_size: TextSize::Small.px(),
            };
            div()
                .pl(INDENT)
                .pb(px(6.))
                .text_color(cx.theme().colors.muted)
                .child(render_markdown_in(
                    markdown,
                    format!("markdown-{}", item.id),
                    style,
                    timeline.selection,
                    Embeds {
                        open: Some(&open_link(cx)),
                        ..Embeds::default()
                    },
                    cx,
                ))
                .into_any_element()
        })
    });
    div()
        .flex()
        .flex_col()
        .child(row.render(timeline, cx))
        .children(body)
        .into_any_element()
}

pub(crate) fn user_text(content: &[ContentBlock]) -> String {
    message_text(content, |_, _| {})
}

#[derive(Clone, Copy)]
enum Mention {
    File,
    Skill,
    Secret,
}

// `mention` gets each one's range in the text.
fn message_text(
    content: &[ContentBlock],
    mut mention: impl FnMut(std::ops::Range<usize>, Mention),
) -> String {
    let mut text = String::new();
    let mut separate = false;
    for block in content {
        match block {
            ContentBlock::FileRef { path, lines } => {
                let start = text.len();
                text.push_str(&file_mention(path.as_str(), *lines));
                mention(start..text.len(), Mention::File);
                separate = false;
            }
            ContentBlock::Secret { name, .. } => {
                let start = text.len();
                text.push('@');
                text.push_str(name);
                mention(start..text.len(), Mention::Secret);
                separate = false;
            }
            ContentBlock::Skill { name } => {
                let start = text.len();
                text.push('$');
                text.push_str(name);
                mention(start..text.len(), Mention::Skill);
                separate = false;
            }
            ContentBlock::Text { .. } | ContentBlock::Image { .. } => {
                if separate {
                    text.push('\n');
                }
                if let ContentBlock::Text { text: part } = block {
                    text.push_str(part);
                } else {
                    text.push_str("[image]");
                }
                separate = true;
            }
            ContentBlock::Attachment(_) | ContentBlock::Unknown => {}
        }
    }
    text
}

pub(crate) fn message_pills(content: &[ContentBlock]) -> (String, Vec<ui::Pill>) {
    let mut ranges = Vec::new();
    let mut named = Vec::new();
    let text = message_text(content, |range, mention| match mention {
        Mention::File => ranges.push(range),
        Mention::Skill => named.push((range, crate::commands::SKILL_ICON)),
        Mention::Secret => named.push((range, SECRET_ICON)),
    });
    // Older messages stored mentions as plain text with no file boundaries.
    if ranges.is_empty() {
        for (start, _) in text.match_indices('@') {
            if start != 0 && !text[..start].ends_with(char::is_whitespace) {
                continue;
            }
            let path = text[start + 1..]
                .split(char::is_whitespace)
                .next()
                .unwrap()
                .trim_end_matches([',', '.', ';', ':', '!', '?', ')', ']']);
            if path.contains(['.', '/', '\\'])
                && !path.contains(['@', ':'])
                && !path.starts_with("..")
            {
                ranges.push(start..start + 1 + path.len());
            }
        }
    }
    let command = crate::commands::leading(&text)
        .map(|(range, command)| ui::Pill::new(range, command.name, command.icon));
    let named = named.into_iter().map(|(range, icon)| {
        let name = text[range.start + 1..range.end].to_owned();
        ui::Pill::new(range, name, icon)
    });
    let files = ranges.into_iter().filter_map(|range| {
        let path = &text[range.start + 1..range.end];
        let name = path.rsplit(['/', '\\']).next()?;
        if name.is_empty() || path.contains(['\n', '\r']) {
            return None;
        }
        Some(ui::Pill::new(
            range,
            name.to_owned(),
            ui::FileIcon::new(split_mention(name).0),
        ))
    });
    let mut pills: Vec<ui::Pill> = command.into_iter().chain(files).chain(named).collect();
    pills.sort_by_key(|pill| pill.range().start);
    (text, pills)
}

// A user message taller than this many lines shows that many until "Show more".
const MESSAGE_LINES: f32 = 6.;

// User and assistant messages: `settings.chat_font_size`, a step above the rest by default.
fn message_font_size(cx: &App) -> Pixels {
    cx.settings().chat_font_size()
}

fn message_line_height(cx: &App) -> Pixels {
    (message_font_size(cx) * (22. / 14.)).round()
}

struct Cut {
    id: String,
    fold: Fold,
    height: Pixels,
    fade: Pixels,
    // What its end fades into.
    background: Hsla,
}

// `body` cut to a height while it's taller, and the "Show more" that goes under it. It's laid
// out whole and measured each frame; until it's measured it's cut anyway, so a long one never
// draws whole for a frame.
fn cut_short(
    cut: Cut,
    body: impl IntoElement,
    timeline: &Timeline,
    cx: &Context<ThreadView>,
) -> (AnyElement, Option<AnyElement>) {
    let colors = &cx.theme().colors;
    let (fold, collapsed, background) = (cut.fold, cut.height, cut.background);
    let key = Measured::Whole(fold);
    let is_long = move |height: Pixels| height > collapsed + px(1.);
    let natural = timeline.heights.borrow().get(&key).copied();
    let long = natural.filter(|height| is_long(*height));
    let openness = if long.is_some() {
        timeline.openness(fold)
    } else {
        0.
    };

    let heights = timeline.heights.clone();
    let view = cx.entity_id();
    let measure = canvas(
        move |bounds, window, _| {
            let height = bounds.size.height;
            let was = heights.borrow_mut().insert(key, height);
            if was.is_some_and(is_long) != is_long(height) {
                window.on_next_frame(move |_, cx| cx.notify(view));
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full();
    let body = div().relative().flex_none().child(body).child(measure);

    let frame = div().relative().flex().flex_col().overflow_hidden();
    let frame = match long {
        Some(_) if openness >= 1. => frame,
        Some(natural) => frame.h(collapsed + (natural - collapsed) * openness),
        None => frame.max_h(collapsed),
    };
    let fade = (long.is_some() && openness < 1.).then(|| {
        div()
            .absolute()
            .bottom_0()
            .left_0()
            .w_full()
            .h(cut.fade)
            .opacity(1. - openness)
            .bg(linear_gradient(
                180.,
                linear_color_stop(background.opacity(0.), 0.),
                linear_color_stop(background, 1.),
            ))
    });

    let toggle = long.map(|_| {
        let group = SharedString::from(format!("{}-more", cut.id));
        let label = match timeline.open.is_open(&fold) {
            true => "Show less",
            false => "Show more",
        };
        let hovered = colors.text;
        keep_press(
            div()
                .id(ElementId::Name(group.clone()))
                .debug_selector(|| group.to_string())
                .group(group.clone())
                .mt(px(4.))
                .flex()
                .items_center()
                .gap(px(4.))
                .text_size(NOTE)
                .text_color(colors.muted)
                .cursor_pointer()
                .hover(move |style| style.text_color(hovered))
                .on_click(cx.listener(move |this, _, _, cx| this.toggle(fold, cx)))
                .child(label)
                .child(
                    Icon::new(IconName::ChevronDown)
                        .icon_size(IconSize::XSmall)
                        .color(Color::Muted)
                        .group_hover(group, move |style| style.text_color(hovered))
                        .transform(Transformation::rotate(radians(PI * openness))),
                ),
        )
        .into_any_element()
    });
    (frame.child(body).children(fade).into_any_element(), toggle)
}

fn user_message(
    item: &Item,
    content: &[ContentBlock],
    waiting: Option<&Waiting>,
    timeline: &Timeline,
    cx: &Context<ThreadView>,
) -> AnyElement {
    let colors = &cx.theme().colors;
    let id = item.id;
    let key = MessageKey::Message(id);
    let shown = timeline.actions_shown(key);
    let queued = waiting.is_some_and(|waiting| !waiting.steering);
    let beside_waiting = waiting.map(|waiting| {
        div().flex_none().child(fade_in(
            format!("user-{id}-actions"),
            shown,
            waiting_actions(waiting, cx),
        ))
    });
    let (text, pills) = message_pills(content);
    let attached: Vec<&Attachment> = (content.iter())
        .filter_map(|block| match block {
            ContentBlock::Attachment(attachment) => Some(attachment),
            _ => None,
        })
        .collect();
    let attached = (!attached.is_empty()).then(|| {
        div()
            .max_w(relative(0.8))
            .when(queued, |this| this.opacity(0.7))
            .child(attachments::message_attachments(
                &attached,
                timeline.thumbnails,
                timeline.viewing,
                cx,
            ))
    });
    if text.trim().is_empty() {
        return div()
            .flex()
            .justify_end()
            .items_center()
            .gap(px(6.))
            .children(beside_waiting)
            .children(attached)
            .into_any_element();
    }
    let line = message_line_height(cx);
    let raised = colors.raised;
    let cut = Cut {
        id: format!("user-{id}"),
        fold: Fold::Item(id),
        height: line * MESSAGE_LINES,
        fade: line * 1.5,
        background: match waiting {
            Some(waiting) if waiting.steering => colors.surface,
            Some(_) => colors.bg,
            None => raised,
        },
    };
    let body = timeline.selection.text_with_pills(text.clone(), pills);
    let (body, toggle) = cut_short(cut, body, timeline, cx);

    let beside = beside_waiting.unwrap_or_else(|| {
        let copy = copy_button(format!("copy-message-{id}"), key, text, cx);
        let actions = div()
            .flex()
            .items_center()
            .gap(px(2.))
            .child(message_time(item.created_at, cx))
            .child(copy);
        div()
            .flex_none()
            .child(fade_in(format!("user-{id}-actions"), shown, actions))
    });
    let bubble = div()
        .max_w(relative(0.8))
        .rounded(px(18.))
        .text_size(message_font_size(cx))
        .line_height(line)
        .map(|bubble| match waiting {
            // The border takes a pixel of the padding, so it's as big once it's sent.
            Some(waiting) => bubble
                .min_w_0()
                .px(px(14.))
                .py(px(8.))
                .border_1()
                .map(|bubble| match waiting.steering {
                    true => bubble.border_color(colors.border).bg(colors.surface),
                    false => (bubble.border_dashed()).border_color(colors.muted.opacity(0.5)),
                })
                .text_color(if shown { colors.text } else { soft(cx) }),
            None => bubble
                .px(px(15.))
                .py(px(9.))
                .bg(raised)
                .text_color(colors.text),
        })
        .child(body)
        .children(toggle);
    let bubble_row = div()
        .w_full()
        .flex()
        .justify_end()
        .map(|row| match waiting {
            Some(_) => row.items_center().gap(px(6.)),
            None => row.items_end().gap(px(4.)),
        })
        .child(beside)
        .child(bubble);
    div()
        .flex()
        .flex_col()
        .items_end()
        .gap(px(6.))
        .children(attached)
        .child(bubble_row)
        .into_any_element()
}

fn with_keys(title: &'static str, keys: &Option<SharedString>) -> Tooltip {
    match keys {
        Some(keys) => Tooltip::new(title).keybinding(keys.clone()),
        None => Tooltip::new(title),
    }
}

fn waiting_actions(waiting: &Waiting, cx: &Context<ThreadView>) -> impl IntoElement {
    let id = waiting.id;
    div()
        .flex()
        .items_center()
        .gap(px(2.))
        .when(waiting.steer, |this| {
            this.child(row_action(
                format!("message-steer-{id}"),
                IconName::ArrowRight,
                with_keys("Steer", &waiting.steer_keys),
                cx.listener(move |this, _, _, cx| this.steer_queued(id, cx)),
            ))
        })
        .when(waiting.interrupt, |this| {
            this.child(row_action(
                format!("message-interrupt-{id}"),
                IconName::ArrowUp,
                with_keys("Stop and send", &waiting.interrupt_keys),
                cx.listener(move |this, _, _, cx| this.stop_and_send(id, cx)),
            ))
        })
        .when(waiting.remove, |this| {
            this.child(row_action(
                format!("message-remove-{id}"),
                IconName::WindowClose,
                Tooltip::new("Remove"),
                cx.listener(move |this, _, _, cx| this.remove_message(id, cx)),
            ))
        })
}

fn assistant_message(
    item: &Item,
    markdown: Option<&Markdown>,
    timeline: &Timeline,
    cx: &Context<ThreadView>,
) -> AnyElement {
    let draw_image = |number: usize, link: &ImageLink| {
        let (thumbnails, viewing) = (timeline.thumbnails, timeline.viewing);
        attachments::linked_image(item.id, number, link, thumbnails, viewing, cx)
    };
    let draw_diagram = |number: usize, source: &SharedString| {
        let (drawn, viewing) = (timeline.diagrams, timeline.viewing);
        diagrams::diagram(item.id, number, source, drawn, viewing, cx)
    };
    div()
        .debug_selector(|| format!("answer-{}", item.id))
        .flex()
        .flex_col()
        .gap(px(4.))
        .text_color(cx.theme().colors.text)
        .children(markdown.map(|markdown| {
            render_markdown_in(
                markdown,
                format!("markdown-{}", item.id),
                MarkdownStyle {
                    text_size: message_font_size(cx),
                },
                timeline.selection,
                Embeds {
                    image: &draw_image,
                    diagram: &draw_diagram,
                    preview: &|url| timeline.link_previews?.get(url).cloned(),
                    open: Some(&open_link(cx)),
                    files: Some(markdown::CodeFiles {
                        find: &|code| timeline.code_files.find(code),
                        open: &open_code_file(cx),
                    }),
                },
                cx,
            )
        }))
        .when(item.status == ItemStatus::Failed, |this| {
            this.child(
                Text::new("Failed")
                    .size(TextSize::XSmall)
                    .color(Color::Muted),
            )
        })
        .into_any_element()
}

fn error_banner(message: &str, cx: &App) -> AnyElement {
    div()
        .flex()
        .items_start()
        .gap(GAP)
        .py(px(3.))
        .child(
            div().flex_none().pt(px(3.)).child(
                Icon::new(IconName::Danger)
                    .icon_size(IconSize::Small)
                    .color(Color::Danger),
            ),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(TEXT)
                .line_height(px(20.))
                .text_color(soft(cx))
                .child(message.to_owned()),
        )
        .into_any_element()
}
