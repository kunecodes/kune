use std::{
    collections::{HashMap, HashSet},
    f32::consts::{FRAC_PI_2, PI},
    rc::Rc,
    time::Instant,
};

use client::{FilePlace, split_mention};
use diff::DiffView;
use gpui::{
    AnimationExt, AnyElement, App, Context, ElementId, Hsla, InteractiveElement, IntoElement,
    ParentElement, Pixels, SharedString, SpringAnimation, SpringConfig, StatefulInteractiveElement,
    Styled, Transformation, canvas, div, linear_color_stop, linear_gradient,
    prelude::FluentBuilder, px, radians, relative, transparent_black,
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
    LabeledDivider, MONOSPACE, MarkSpinner, MarkSpinnerMode, SANS, Shimmer, Text, TextSelection,
    TextSize, Tooltip, TooltipExt, harness_icon, keep_press, relative_time,
};

use crate::{
    ThreadStatusIcon, ThreadView,
    attachments::{self, Thumbnails},
    blocks::{Block, Fold, Folds, RunKind, is_plumbing},
    changes::{self, Changes},
    code_files::CodeFiles,
    context,
    diagrams::{self, Diagrams},
    goal,
    motion::{self, Heights, Measured, Motion},
    secret::SECRET_ICON,
    status,
    thread_view::OpenDiff,
    tools::{self, Change},
};

const ROW_HEIGHT: Pixels = px(26.);
const GLYPH: Pixels = px(14.);
const GAP: Pixels = px(8.);
const AVATAR: Pixels = px(28.);
// Lines up a row's body with the text after its glyph.
const INDENT: Pixels = px(22.);
const TEXT: Pixels = px(13.);
pub(crate) const NOTE: Pixels = px(12.);
// Output past this folds into a "N more lines" line.
pub(crate) const MAX_LINES: usize = 24;
const PEEK_LINES: usize = 3;
// A card taller than this (about ten lines) shows that much until "Show more".
const CARD_HEIGHT: Pixels = px(200.);
// Calls quicker than this don't say how long they took, unless they're open.
const SLOW_MS: i64 = 3000;
// As wide as "Searching", so what most rows name starts at the same place.
const VERB: Pixels = px(60.);
// How far a hovered row's fill reaches past its text.
const FILL: Pixels = px(8.);
const NAMES_SHOWN: usize = 3;
const SOURCE_CHARS: usize = 32;
const BACKGROUND_CHARS: usize = 48;
const HANDOFF: &str = "Context handoff";

/// What the rows read besides their own item: the thread around them.
pub(crate) struct Timeline<'a> {
    pub items: &'a [Item],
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
    pub copied: Option<MessageKey>,
    pub hovered: Option<MessageKey>,
    pub selection: &'a TextSelection,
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

// The row under a running turn.
pub(crate) struct TurnStatus {
    pub label: &'static str,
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

/// Rows that are one line: tool calls, folds of them and thoughts sit flush, with no gap.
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
        Block::Worked { .. }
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
                ItemKind::UserMessage { content } => user_message(item, content, timeline, cx),
                ItemKind::AssistantMessage { .. } => {
                    assistant_message(item, markdown, timeline, cx)
                }
                ItemKind::Reasoning { text } => reasoning(item, text, markdown, timeline, cx),
                ItemKind::ToolCall(call) => tool_call(item, call, markdown, timeline, cx),
                ItemKind::Error { message } => error_banner(message, cx),
                ItemKind::Compaction(compaction) => compaction_marker(item, compaction),
                ItemKind::Handoff(handoff) => handoff_marker(item, handoff, timeline),
                ItemKind::BackgroundEnded(ended) => background_marker(item, ended, timeline),
                ItemKind::GoalChecked(check) => goal::marker(item, check, timeline.elapsed),
                ItemKind::Unknown => div().into_any_element(),
            }
        }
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
            Some(status) => turn_status(status, timeline.elapsed, cx),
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
    fade_in(
        format!("answer-{turn}-actions"),
        timeline.actions_shown(key),
        actions,
    )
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
    let (mode, color, label) = match status.waiting {
        true => (MarkSpinnerMode::Waiting, Color::Warning, "Waiting for you"),
        false => (MarkSpinnerMode::Working, Color::Muted, status.label),
    };
    let label = match status.waiting {
        true => (div().flex_none())
            .text_color(cx.theme().colors.muted)
            .child(label)
            .into_any_element(),
        false => Shimmer::new("turn-status-label", label).into_any_element(),
    };
    let elapsed = elapsed.then(|| {
        div()
            .flex_none()
            .text_color(faint(cx))
            .child(tools::duration(Timestamp::now().0 - status.since.0))
    });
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
        .children(elapsed)
        .into_any_element()
}

enum Target {
    Text(SharedString),
    Code(SharedString),
    Soft(SharedString),
    // By its name alone.
    File(String),
    Files(Vec<(String, Change)>),
    Commands(Vec<Command>),
}

// Commands of a run that go by the same name.
struct Command {
    name: String,
    times: usize,
    failed: bool,
}

enum Note {
    Faint(SharedString),
    Danger(SharedString),
    Warning(SharedString),
    Counts(Change),
}

struct Row {
    id: SharedString,
    icon: IconName,
    verb: SharedString,
    live: bool,
    // The icon's, when the call failed or waits for the user.
    tint: Option<Color>,
    target: Option<Target>,
    // What was found or changed, right after the target; then where, or with what.
    details: Vec<Note>,
    aside: Option<SharedString>,
    // How it went, at the row's end.
    notes: Vec<Note>,
    // How open it is, and what a click does, for a row that opens.
    toggle: Option<(f32, Fold)>,
    copy: Option<(&'static str, String)>,
    file: Option<FilePlace>,
}

impl Row {
    fn new(id: impl Into<SharedString>, icon: IconName, verb: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            icon,
            verb: verb.into(),
            live: false,
            tint: None,
            target: None,
            details: Vec::new(),
            aside: None,
            notes: Vec::new(),
            toggle: None,
            copy: None,
            file: None,
        }
    }

    fn render(self, timeline: &Timeline, cx: &Context<ThreadView>) -> AnyElement {
        let colors = &cx.theme().colors;
        let group: SharedString = format!("row-{}", self.id).into();
        let openness = self.toggle.map(|(openness, _)| openness);
        let open = openness.is_some_and(|openness| openness > 0.);

        let icon = Icon::new(self.icon)
            .icon_size(IconSize::Small)
            .color(self.tint.unwrap_or(Color::Muted))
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
            .child(icon)
            .children(caret);

        let verb = if self.live {
            Shimmer::new(format!("{}-verb", self.id), self.verb).into_any_element()
        } else {
            self.verb.into_any_element()
        };
        let verb = div()
            .flex_none()
            .min_w(VERB)
            .text_color(colors.muted)
            .child(verb);

        let target = self
            .target
            .map(|target| render_target(target, &group, timeline, cx));
        let details = self.details.into_iter().map(|note| {
            div()
                .flex_none()
                .text_size(NOTE)
                .text_color(faint(cx))
                .child(render_note(note, cx))
        });
        let aside = self.aside.map(|aside| {
            let mut aside = div()
                .min_w_0()
                .truncate()
                .text_size(NOTE)
                .text_color(faint(cx))
                .child(aside);
            // It's cut before the target is.
            aside.style().flex_shrink = Some(1000.);
            aside
        });
        let opens = self.toggle.is_some();
        let notes = div()
            .ml_auto()
            .pl(px(10.))
            .flex_none()
            .flex()
            .items_center()
            .gap(GAP)
            .text_size(NOTE)
            .text_color(faint(cx))
            .children(self.notes.into_iter().map(|note| render_note(note, cx)));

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
            let bg = if opens { colors.raised } else { colors.bg };
            div()
                .absolute()
                .top_0()
                .right(if opens { FILL / 2. } else { px(0.) })
                .h(ROW_HEIGHT)
                .flex()
                .items_center()
                .pl(px(28.))
                .bg(linear_gradient(
                    90.,
                    linear_color_stop(bg.opacity(0.), 0.),
                    linear_color_stop(bg, 0.45),
                ))
                .opacity(0.)
                .group_hover(group.clone(), |style| style.opacity(1.))
                .children(open_file)
                .child(
                    CopyButton::new(ElementId::Name(format!("{}-copy", self.id).into()), text)
                        .tooltip(label)
                        .size(ButtonSize::XSmall),
                )
        });

        div()
            .id(ElementId::Name(self.id.clone()))
            .debug_selector({
                let id = self.id.clone();
                move || id.to_string()
            })
            .group(group)
            .relative()
            .h(ROW_HEIGHT)
            .min_w_0()
            .flex()
            .items_center()
            .gap(GAP)
            .text_size(TEXT)
            .whitespace_nowrap()
            .when_some(self.toggle, |row, (_, fold)| {
                let fill = colors.raised;
                keep_press(row)
                    .mx(-FILL)
                    .px(FILL)
                    .rounded(px(6.))
                    .hover(move |style| style.bg(fill))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(fold, cx)))
            })
            .child(glyph)
            .child(verb)
            .children(target)
            .children(details)
            .children(aside)
            .child(notes)
            .children(copy)
            .into_any_element()
    }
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
    cx.theme().colors.text.opacity(0.82)
}

pub(crate) fn faint(cx: &App) -> gpui::Hsla {
    cx.theme().colors.muted.opacity(0.7)
}

fn render_target(
    target: Target,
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
    let icon = |name: &str| FileIcon::new(name).icon_size(GLYPH);
    match target {
        Target::Text(label) => bright(div()).truncate().child(label).into_any_element(),
        Target::Code(code) => bright(div())
            .truncate()
            .font_family(MONOSPACE)
            .text_size(NOTE)
            .child(code)
            .into_any_element(),
        Target::Soft(label) => div()
            .min_w_0()
            .truncate()
            .text_color(colors.muted)
            .child(label)
            .into_any_element(),
        Target::File(name) => bright(div())
            .flex()
            .items_center()
            .gap(px(6.))
            .child(icon(&name))
            .child(div().min_w_0().truncate().child(name))
            .into_any_element(),
        Target::Files(files) => names(files, cx, |(path, change)| {
            let (_, name) = tools::split_path(&path, timeline.root);
            div()
                .child(icon(&name))
                .child(bright(div()).child(name))
                .when(change != Change::default(), |this| {
                    this.child(counts(change, cx))
                })
        }),
        Target::Commands(commands) => names(commands, cx, |command| {
            let name = match command.failed {
                true => div().text_color(colors.danger),
                false => bright(div()),
            };
            div()
                .child(
                    name.font_family(MONOSPACE)
                        .text_size(NOTE)
                        .child(command.name),
                )
                .when(command.times > 1, |this| {
                    this.child(
                        div()
                            .text_size(NOTE)
                            .text_color(faint(cx))
                            .child(format!("×{}", command.times)),
                    )
                })
        }),
    }
}

// The first few side by side, and how many more there are.
fn names<T>(all: Vec<T>, cx: &App, draw: impl Fn(T) -> gpui::Div) -> AnyElement {
    let hidden = all.len().saturating_sub(NAMES_SHOWN);
    div()
        .min_w_0()
        .overflow_hidden()
        .flex()
        .items_center()
        .gap(px(14.))
        .children(
            (all.into_iter().take(NAMES_SHOWN))
                .map(|one| draw(one).flex_none().flex().items_center().gap(px(6.))),
        )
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

fn render_note(note: Note, cx: &App) -> AnyElement {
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
    }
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
    let peek = (live && openness <= 0. && call.tool == ToolKind::Shell)
        .then(|| call.output.as_deref().and_then(|output| peek(output, cx)))
        .flatten();
    let row = Row {
        toggle: opens.then_some((openness, fold)),
        ..tool_row(item, call, timeline)
    };
    let body = opens
        .then(|| {
            timeline.body(fold, || {
                let body = match timeline.diffs.get(&item.id) {
                    Some(open) => diff_body(item.id, open, timeline, cx),
                    None => tool_body(item, call, markdown, timeline, cx)
                        .unwrap_or_else(|| div().into_any_element()),
                };
                div().pl(INDENT).child(body).into_any_element()
            })
        })
        .flatten();
    div()
        .flex()
        .flex_col()
        .child(row.render(timeline, cx))
        .children(peek)
        .children(body)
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
        Some(_) => IconName::Kune,
        None => call_icon(call),
    };
    let wording = kune.or_else(|| tools::codex_step(call));
    let (live_verb, done_verb) = match &wording {
        Some(wording) => (wording.live, wording.done),
        None => tools::verbs(call.tool),
    };
    let mut row = Row::new(
        format!("tool-{}", item.id),
        icon,
        if live { live_verb } else { done_verb },
    );
    row.live = live;
    let path = tools::path_of(call);
    row.target = match (wording, call.tool) {
        (Some(wording), _) => {
            (!wording.target.is_empty()).then(|| Target::Text(wording.target.into()))
        }
        (None, ToolKind::Read | ToolKind::Edit | ToolKind::Write) => Some(match &path {
            Some(path) => {
                let (dir, name) = tools::split_path(path, timeline.root);
                let dir = dir.trim_end_matches('/');
                row.aside = (!dir.is_empty()).then(|| dir.to_owned().into());
                Target::File(name)
            }
            None => Target::Text(tools::title(call).into()),
        }),
        (None, ToolKind::Shell) => Some(Target::Code(tools::title(call).into())),
        (None, ToolKind::Search) => {
            row.aside = tools::search_scope(call, timeline.root).map(Into::into);
            Some(Target::Code(tools::title(call).into()))
        }
        (None, _) => {
            row.aside = tools::argument(call).map(Into::into);
            Some(Target::Text(tools::title(call).into()))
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
            .details
            .extend(tools::read_range(call).map(|r| Note::Faint(r.into()))),
        ToolKind::Edit | ToolKind::Write if !failed => {
            let change = tools::change(call);
            row.details
                .extend((change != Change::default()).then_some(Note::Counts(change)))
        }
        ToolKind::Search if !live && !failed => row.details.extend(
            output
                .and_then(tools::search_hits)
                .map(|h| Note::Faint(h.into())),
        ),
        _ => {}
    }
    let open = call.tool == ToolKind::Shell && timeline.openness(Fold::Tool(item.id)) > 0.;
    // How long it slept is what the row names.
    let sleeps = call.tool == ToolKind::Other && call.name == "sleep";
    let took = item_duration(item).filter(|_| timeline.elapsed && !sleeps);
    row.notes.extend(match took {
        Some(ms) if ms >= SLOW_MS => Some(Note::Faint(tools::duration(ms).into())),
        Some(ms) if open => Some(Note::Faint(format!("{:.1}s", ms as f64 / 1000.).into())),
        _ => None,
    });
    let question = call.tool == ToolKind::Question;
    let secret = tools::asks_for_secret(call);
    if timeline.awaiting.contains(&item.id) && live {
        let note = if question || secret {
            "needs answer"
        } else {
            "needs approval"
        };
        row.notes.push(Note::Warning(note.into()));
        row.tint = Some(Color::Warning);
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
        ItemStatus::Failed => {
            row.notes.push(Note::Danger(tools::failure(output).into()));
            row.tint = Some(Color::Danger);
        }
        ItemStatus::Interrupted => row.notes.push(Note::Faint("stopped".into())),
        _ => {}
    }
    row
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
/// Reads open nothing (the file is the user's); edits and writes open onto `diff_body`.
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
    match call.tool {
        ToolKind::Shell => Some(shell_body(item, call, timeline, cx)),
        ToolKind::Read | ToolKind::Edit | ToolKind::Write => {
            let output = output.filter(|_| failed)?;
            Some(call_body(None, Some(output), true, cx))
        }
        ToolKind::Question if !tools::asked(call).is_empty() => {
            let error = output.filter(|_| failed && !tools::is_denied(output));
            Some(question_body(tools::asked(call), error, cx))
        }
        _ => {
            // What Kune's own tools were asked is mostly IDs: noise beside an answer.
            let asked = output.is_none() || tools::kune_tool(call).is_none();
            let input = match tools::fields(call).filter(|_| asked) {
                Some(fields) => Some(fields_input(item.id, fields, timeline, cx)),
                None => (tools::invocation(call).filter(|_| asked))
                    .map(|text| text_input(item.id, None, text, timeline, cx)),
            };
            if input.is_none() && output.is_none() {
                return None;
            }
            Some(call_body(input, output, failed, cx))
        }
    }
}

fn diff_body(
    id: ItemId,
    open: &OpenDiff,
    timeline: &Timeline,
    cx: &Context<ThreadView>,
) -> AnyElement {
    let mut view = DiffView::new(&open.diff, format!("diff-{id}")).selection(timeline.selection);
    if !timeline.whole_diffs.contains(&id) {
        let this = cx.entity().downgrade();
        view = view.max_lines(MAX_LINES).on_show_all(move |_, cx| {
            this.update(cx, |this, cx| this.show_whole_diff(id, cx))
                .ok();
        });
    }
    div()
        .mt(px(2.))
        .mb(px(8.))
        .child(view.render(cx))
        .into_any_element()
}

// The whole command, then what it printed. How it went is on the row.
fn shell_body(
    item: &Item,
    call: &ToolCall,
    timeline: &Timeline,
    cx: &Context<ThreadView>,
) -> AnyElement {
    let failed = item.status == ItemStatus::Failed && !tools::is_denied(call.output.as_deref());
    let output = call.output.as_deref().filter(|o| !o.trim().is_empty());
    let command = tools::full_command(call).to_owned();
    boxed(cx)
        .child(text_input(item.id, Some("$"), command, timeline, cx))
        .children(
            output.map(|output| under_input(cx).child(lines(output, true, !failed, failed, cx))),
        )
        .into_any_element()
}

fn call_body(
    input: Option<AnyElement>,
    output: Option<&str>,
    failed: bool,
    cx: &App,
) -> AnyElement {
    let section = match input {
        Some(_) => under_input(cx),
        None => code(cx),
    };
    boxed(cx)
        .children(input)
        .children(output.map(|text| section.child(lines(text, false, false, failed, cx))))
        .into_any_element()
}

fn under_input(cx: &App) -> gpui::Div {
    code(cx).border_t_1().border_color(cx.theme().colors.border)
}

// What a call was given, as it was written, after a mark if it has one.
fn text_input(
    id: ItemId,
    mark: Option<&'static str>,
    text: String,
    timeline: &Timeline,
    cx: &Context<ThreadView>,
) -> AnyElement {
    let (body, more) = cut_card(id, div().child(text), timeline, cx);
    code(cx)
        .child(
            div()
                .flex()
                .children(mark.map(|mark| div().flex_none().w(px(16.)).child(mark)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(cx.theme().colors.text)
                        .child(body)
                        .children(more.map(|more| div().font_family(SANS).child(more))),
                ),
        )
        .into_any_element()
}

// A call's inputs, a name and a value each, the names in a column as wide as they need.
fn fields_input(
    id: ItemId,
    fields: Vec<(String, String)>,
    timeline: &Timeline,
    cx: &Context<ThreadView>,
) -> AnyElement {
    let colors = &cx.theme().colors;
    let longest = (fields.iter()).map(|(name, _)| name.chars().count()).max();
    let names = px((longest.unwrap_or_default() as f32 * 7.5).clamp(56., 160.));
    let rows = fields.into_iter().map(|(name, value)| {
        div()
            .flex()
            .gap(px(12.))
            .child(
                div()
                    .flex_none()
                    .w(names)
                    .truncate()
                    .text_color(colors.muted)
                    .child(name),
            )
            .child(div().flex_1().min_w_0().child(value))
    });
    let body = div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .text_size(TextSize::Medium.px())
        .line_height(px(20.))
        .text_color(colors.text)
        .children(rows);
    let (body, more) = cut_card(id, body, timeline, cx);
    div()
        .px(px(12.))
        .py(px(8.))
        .child(body)
        .children(more)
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
    boxed(cx)
        .child(
            div()
                .px(px(12.))
                .py(px(10.))
                .flex()
                .flex_col()
                .gap(px(12.))
                .children(questions),
        )
        .children(error.map(|error| code(cx).child(lines(error, false, false, true, cx))))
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
    boxed(cx)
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
    boxed(cx).child(body).into_any_element()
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
                (quiet(tool_icon(kind)), call(name, title))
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
    boxed(cx).child(body).into_any_element()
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
    boxed(cx)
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
    boxed(cx)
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
    boxed(cx)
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
    boxed(cx)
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

fn boxed(cx: &App) -> gpui::Div {
    let colors = &cx.theme().colors;
    div()
        .mt(px(2.))
        .mb(px(8.))
        .rounded(px(9.))
        .border_1()
        .border_color(colors.border)
        .bg(colors.surface)
        .overflow_hidden()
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

/// Verbatim lines, at most `MAX_LINES`: the last ones for a command (its errors come at the
/// end), else the first. `toned` colours passes and failures; `failed` shows it all in red.
fn lines(text: &str, tail: bool, toned: bool, failed: bool, cx: &App) -> gpui::Div {
    let colors = &cx.theme().colors;
    let all: Vec<&str> = text.trim_end().lines().collect();
    let hidden = all.len().saturating_sub(MAX_LINES);
    let shown = if tail {
        &all[hidden..]
    } else {
        &all[..all.len() - hidden]
    };
    let more = (hidden > 0).then(|| {
        let what = if tail { "earlier" } else { "more" };
        let noun = if hidden == 1 { "line" } else { "lines" };
        line(format!("{hidden} {what} {noun}")).text_color(colors.muted)
    });
    let (before, after) = if tail { (more, None) } else { (None, more) };
    div()
        .flex()
        .flex_col()
        .when(failed, |this| this.text_color(colors.danger))
        .children(before)
        .children(shown.iter().map(|text| {
            let tone = toned.then(|| tools::tone(text)).flatten();
            line(text.to_string()).when_some(tone, |this, tone| {
                this.text_color(match tone {
                    tools::Tone::Pass => colors.success,
                    tools::Tone::Fail => colors.danger,
                })
            })
        }))
        .children(after)
}

/// The last lines of a command still running, under its row.
fn peek(output: &str, cx: &App) -> Option<AnyElement> {
    let colors = &cx.theme().colors;
    let all: Vec<&str> = output.trim_end().lines().collect();
    if all.is_empty() {
        return None;
    }
    let shown = &all[all.len().saturating_sub(PEEK_LINES)..];
    Some(
        div()
            .ml(INDENT)
            .mb(px(4.))
            .pl(px(10.))
            .border_l_1()
            .border_color(colors.border)
            .h(px(17. * PEEK_LINES as f32))
            .overflow_hidden()
            .flex()
            .flex_col()
            .justify_end()
            .font_family(MONOSPACE)
            .text_size(px(11.5))
            .line_height(px(17.))
            .text_color(faint(cx))
            .children(
                shown
                    .iter()
                    .map(|text| line(text.to_string()).min_h(px(17.))),
            )
            .into_any_element(),
    )
}

// Each file once, however it was written, with its changes added up.
fn add_file(files: &mut Vec<(String, Change)>, call: &ToolCall, change: Change) {
    let path = tools::path_of(call).unwrap_or_else(|| tools::title(call));
    let key = |path: &str| path.replace('\\', "/").to_lowercase();
    match files.iter_mut().find(|(known, _)| key(known) == key(&path)) {
        Some((_, total)) => *total += change,
        None => files.push((path, change)),
    }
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
        .any(|item| item.status == ItemStatus::InProgress);

    let mut row = match kind {
        RunKind::Explored => {
            let count = |kinds: &[ToolKind]| {
                calls
                    .iter()
                    .filter(|(_, call)| kinds.contains(&call.tool))
                    .count()
            };
            let summary = [
                (count(&[ToolKind::Search]), "search", "searches"),
                (count(&[ToolKind::Fetch]), "page", "pages"),
            ]
            .into_iter()
            .filter(|(n, ..)| *n > 0)
            .map(|(n, one, many)| tools::plural(n, one, many))
            .collect::<Vec<_>>()
            .join(", ");
            let mut files = Vec::new();
            for (_, call) in calls.iter().filter(|(_, call)| call.tool == ToolKind::Read) {
                add_file(&mut files, call, Change::default());
            }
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
                row.details
                    .extend((!summary.is_empty()).then(|| Note::Faint(summary.into())));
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
            let mut files = Vec::new();
            for (item, call) in &calls {
                let change = if item.status == ItemStatus::Failed {
                    Change::default()
                } else {
                    tools::change(call)
                };
                add_file(&mut files, call, change);
            }
            let mut row = Row::new(format!("run-{}", first.id), IconName::ToolEdit, verb);
            row.live = live;
            row.target = Some(Target::Files(files));
            row
        }
        RunKind::Commands => {
            let (mut failed, mut denied) = (0, 0);
            let mut commands: Vec<Command> = Vec::new();
            for (item, call) in &calls {
                let fails = item.status == ItemStatus::Failed;
                let refused = fails && tools::is_denied(call.output.as_deref());
                let fails = fails && !refused;
                failed += usize::from(fails);
                denied += usize::from(refused);
                let name = tools::command_name(call);
                match commands.iter_mut().find(|command| command.name == name) {
                    Some(command) => {
                        command.times += 1;
                        command.failed |= fails;
                    }
                    None => commands.push(Command {
                        name,
                        times: 1,
                        failed: fails,
                    }),
                }
            }
            let mut row = Row::new(format!("run-{}", first.id), IconName::ToolShell, "Ran");
            row.target = Some(Target::Commands(commands));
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
    let body = timeline.body(fold, || {
        div()
            .ml(px(6.))
            .pl(px(15.))
            .border_l_1()
            .border_color(cx.theme().colors.border)
            .flex()
            .flex_col()
            .children(
                calls
                    .iter()
                    .map(|(item, call)| tool_call(item, call, None, timeline, cx)),
            )
            .into_any_element()
    });
    div()
        .flex()
        .flex_col()
        .child(row.render(timeline, cx))
        .children(body)
        .into_any_element()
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
    );
    row.live = live;
    if openness <= 0. {
        row.target = tools::thought_preview(text, live).map(|p| Target::Soft(p.into()));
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
    timeline: &Timeline,
    cx: &Context<ThreadView>,
) -> AnyElement {
    let colors = &cx.theme().colors;
    let id = item.id;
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
        background: raised,
    };
    let body = timeline.selection.text_with_pills(text.clone(), pills);
    let (body, toggle) = cut_short(cut, body, timeline, cx);

    let key = MessageKey::Message(id);
    let copy = copy_button(format!("copy-message-{id}"), key, text, cx);
    let actions = div()
        .flex()
        .items_center()
        .gap(px(2.))
        .child(message_time(item.created_at, cx))
        .child(copy);
    let bubble_row = div()
        .w_full()
        .flex()
        .justify_end()
        .items_end()
        .gap(px(4.))
        .child(fade_in(
            format!("user-{id}-actions"),
            timeline.actions_shown(key),
            actions,
        ))
        .child(
            div()
                .max_w(relative(0.8))
                .px(px(12.))
                .py(px(8.))
                .rounded(px(12.))
                .bg(raised)
                .text_size(message_font_size(cx))
                .line_height(line)
                .text_color(colors.text)
                .child(body)
                .children(toggle),
        );
    div()
        .flex()
        .flex_col()
        .items_end()
        .gap(px(6.))
        .children(attached)
        .child(bubble_row)
        .into_any_element()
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
    let danger = cx.theme().colors.danger;
    div()
        .flex()
        .items_start()
        .gap(px(8.))
        .px(px(12.))
        .py(px(10.))
        .rounded(px(8.))
        .bg(danger.opacity(0.1))
        .border_1()
        .border_color(danger.opacity(0.4))
        .child(
            Icon::new(IconName::Danger)
                .icon_size(IconSize::Small)
                .color(Color::Danger),
        )
        .child(
            div().flex_1().min_w_0().child(
                Text::new(message.to_owned())
                    .size(TextSize::Small)
                    .color(Color::Danger),
            ),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use protocol::LineRange;

    use super::*;

    #[test]
    fn clock_adds_the_date_only_when_it_is_not_today() {
        let at = |s: &str| Timestamp(s.parse::<jiff::Timestamp>().unwrap().as_millisecond());
        let now = at("2026-12-16T18:00:00Z");
        let clock = |s: &str, format| clock_in(&jiff::tz::TimeZone::UTC, at(s), now, format);
        let (h24, h12) = (TimeFormat::TwentyFourHour, TimeFormat::TwelveHour);
        assert_eq!(clock("2026-12-16T09:05:00Z", h24), "09:05");
        assert_eq!(clock("2026-12-16T09:05:00Z", h12), "9:05 AM");
        assert_eq!(clock("2026-12-16T00:30:00Z", h12), "12:30 AM");
        assert_eq!(clock("2026-12-04T23:59:00Z", h24), "Dec 4, 23:59");
        assert_eq!(clock("2026-12-04T23:59:00Z", h12), "Dec 4, 11:59 PM");
        assert_eq!(clock("2025-03-01T14:32:00Z", h24), "Mar 1 2025, 14:32");
    }

    #[test]
    fn old_file_mentions_keep_their_copy_text_and_skip_email_addresses() {
        let original = "@.gitignore just testing file mentions\nEmail dev@example.org about @src/main.rs, @team";
        let content = [ContentBlock::Text {
            text: original.into(),
        }];
        let (text, pills) = message_pills(&content);
        assert_eq!(text, original);
        assert_eq!(pills.len(), 2);
    }

    #[test]
    fn file_refs_keep_spaces_and_punctuation_inline() {
        let content = [
            ContentBlock::Text {
                text: "Check ".into(),
            },
            ContentBlock::FileRef {
                path: "my project/README".into(),
                lines: None,
            },
            ContentBlock::Text {
                text: ", then ".into(),
            },
            ContentBlock::FileRef {
                path: "lib.rs".into(),
                lines: Some(LineRange { start: 4, end: 9 }),
            },
            ContentBlock::Text { text: ".".into() },
        ];
        let (text, pills) = message_pills(&content);
        assert_eq!(text, "Check @my project/README, then @lib.rs:4-9.");
        assert_eq!(user_text(&content), text);
        assert_eq!(pills.len(), 2);
    }

    #[test]
    fn a_secret_is_a_pill_with_a_key() {
        let content = [
            ContentBlock::Text {
                text: "Deploy with ".into(),
            },
            ContentBlock::Secret {
                name: "TOKEN".into(),
                path: Some("/data/secret-TOKEN".into()),
            },
        ];
        let (text, pills) = message_pills(&content);
        assert_eq!(text, "Deploy with @TOKEN");
        assert_eq!(pills.len(), 1);
        assert_eq!(pills[0].icon(), SECRET_ICON.into());
    }

    #[test]
    fn a_leading_command_is_a_pill_with_the_files_after_it() {
        let pills = |text: &str| {
            let content = [ContentBlock::Text { text: text.into() }];
            message_pills(&content).1.len()
        };
        assert_eq!(pills("/compact"), 1);
        assert_eq!(pills("/compact but keep @src/main.rs"), 2);
        assert_eq!(pills("/usr/bin is missing"), 0);
        assert_eq!(pills("run /compact"), 0);
    }

    #[test]
    fn skills_are_pills_in_order_with_the_files() {
        let content = [
            ContentBlock::Text {
                text: "/compact then ".into(),
            },
            ContentBlock::Skill {
                name: "deploy".into(),
            },
            ContentBlock::Text {
                text: " with ".into(),
            },
            ContentBlock::FileRef {
                path: "a.rs".into(),
                lines: None,
            },
        ];
        let (text, pills) = message_pills(&content);
        assert_eq!(text, "/compact then $deploy with @a.rs");
        assert_eq!(user_text(&content), text);
        let ranges: Vec<_> = pills.iter().map(ui::Pill::range).collect();
        assert_eq!(ranges, [0..8, 14..21, 27..32]);
    }
}
