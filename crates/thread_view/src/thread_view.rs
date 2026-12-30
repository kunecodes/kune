use std::{
    borrow::Cow,
    cell::Cell,
    cmp::Reverse,
    collections::{BTreeMap, HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    mem,
    ops::Range,
    path::PathBuf,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use client::{
    Client, ClientError, ConnectionStatus, FilePlace, HostStore, ProjectRef, SubagentChange,
    ThreadRef, ThreadStore, ThreadStoreEvent, split_mention,
};
use diff::Diff;
use gpui::{
    AnyElement, App, AppContext, AsyncApp, ClipboardEntry, Context, Div, Easing, ElementId, Entity,
    EventEmitter, ExternalPaths, FocusHandle, Focusable, FollowMode, FontWeight, Image,
    InteractiveElement, IntoElement, ListAlignment, ListState, MouseButton, ParentElement,
    PathPromptOptions, Pixels, Render, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Task, TaskExt, TimedTransformation, Transformation, Window, div, ease_out_quint,
    linear_color_stop, linear_gradient, list, prelude::FluentBuilder, px, relative, size,
};
use link_preview::LinkPreview;
use markdown::Markdown;
use mermaid::Diagram;
use model_picker::ModelPicker;
use project_picker::ProjectPicker;
use protocol::{
    Access, Approval, ApprovalDecision, ApprovalId, AttachmentKind, ContentBlock,
    DEFAULT_THREAD_TITLE, DeviceId, Effort, ErrorCode, FileRoot, ForkedFrom, Goal, HarnessId,
    HarnessInfo, HostPath, Item, ItemId, ItemKind, ItemStatus, LineRange, ModelInfo, NewSession,
    ProjectId, RunConfig, SessionId, Skill, SubagentState, Suggestion, Thread, ThreadId,
    ThreadStatus, Timestamp, ToolCall, TurnId, UsageLimit, WorktreeBase, WorktreeOptions,
    file_mention,
};
use settings::{
    BranchNaming, ChatWidth, FollowUp, IdleCompact, ModelDefaults, SendKey, Settings,
    SyncedSettings, WorktreeStart,
};
use theme::{ActiveTheme, Theme};
use ui::{
    Button, ButtonSize, ButtonVariant, Color, FileIcon, Glide, Icon, IconName, IconSize, InputSize,
    Lightbox, LightboxImage, MONOSPACE, Paste, Presence, RowContent, Rows, SHELF_MOTION, Scrollbar,
    Shelf, ShelfCard, ShelfLine, Text, TextInput, TextInputEvent, TextSelection, TextSize, Tooltip,
    TooltipExt, ease_out_cubic, keep_press, relative_time,
};
use voice::Voice;

use crate::{
    AcceptSuggestion, AllowApproval, AllowApprovalForSession, CONTEXT, CycleAccess, DICTATING,
    DenyApproval, FinishDictating, Interrupt, SteerQueued, StopAndSendQueued, StopSession, access,
    action,
    approval::Ask,
    arrival::{self, Arrivals},
    attachments::{self, ImageRef, Pending, PendingState, Thumbnail, Thumbnails},
    background::{self, Running},
    blocks::{self, Block, Fold, Folds},
    changes::Changes,
    code_files::CodeFiles,
    commands::{self, SKILL_ICON, SlashCommand},
    composer::{self, ComposerPlace, SendMode, Shape},
    composer_menu::{ComposerMenu, Entry, Picked},
    context,
    diagrams::{self, Diagrams},
    dictation::{Dictation, Hold, Then},
    drafts::{DraftId, DraftKey, Drafts, Kept, Start},
    goal::{self, Pursuit},
    motion::{self, Heights, Measured, Motion},
    placeholder::{KEEP_HOLDING, LISTENING, Moment, NO_SOUND},
    questions::QuestionForm,
    row_action::row_action,
    secret::{SECRET_ICON, SecretForm, save_error},
    secret_paste::SecretPaste,
    subagent_bar::subagent_bar,
    timeline::{self, MessageKey, Timeline, TurnStatus, Waiting},
    title::{clean_generated, conversation_title_prompt, title_from_message, title_prompt},
    titling::Titling,
    tools,
    trail::{Stop, Trail},
    updates, usage_notice,
};

const SIDE_PADDING: Pixels = px(20.);
// The composer's way between the middle of the start screen and under the timeline.
const COMPOSER_GLIDE: Duration = Duration::from_millis(320);
// How often the pointer on the question about using apps clicks.
const CLICKS: Duration = Duration::from_millis(2600);
// A longer command on an approval scrolls.
const SUBJECT: Pixels = px(152.);
const RECENT_THREADS: usize = 3;
// Kept between the composer's menu and the top of the view.
const MENU_GAP: Pixels = px(8.);
// How long a running turn sits with nothing live before its status says "Thinking": the gap
// between one call ending and the next starting would otherwise blink it in and out.
const IDLE: Duration = Duration::from_secs(2);
// How often writing on keeps the agent started early waiting; the host ends it after 5 minutes.
const PREPARE_AGAIN: Duration = Duration::from_secs(60);

// How long a call that ended keeps the mark, for the next one to take it over: a status row
// between two quick calls would only blink.
const HOLD: Duration = Duration::from_millis(300);

#[derive(Default)]
enum Wait {
    #[default]
    None,
    On(#[allow(dead_code)] Task<()>),
    Over,
}

struct Asking {
    any: bool,
    // The calls it's about, where that's known.
    items: Vec<ItemId>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum ThreadTarget {
    Draft(ProjectRef, DraftId),
    // A draft while there are no projects; it can't be sent until it's moved to one.
    NoProject(DeviceId, DraftId),
    Thread(ThreadRef),
    // A thread's subagent, by the call that started it.
    Subagent(ThreadRef, ItemId),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ThreadViewEvent {
    Created {
        draft: DraftId,
        project: ProjectRef,
        thread: ThreadRef,
    },
    // A draft went to another project, maybe on another host.
    Moved,
    OpenSubagent(ThreadRef, ItemId),
    // The thread of the subagent this view shows, or the one its thread continues.
    OpenThread(ThreadRef),
    // In a new thread, from the end of the turn.
    Continue(ThreadRef, TurnId),
    // One in the folder `ThreadView::files` gives, by its path in there. `line` counts from 1.
    OpenFile {
        path: String,
        line: Option<u32>,
    },
    OpenPage(html_page::Page),
}

#[derive(Clone)]
struct Draft {
    id: DraftId,
    // The thread its next message creates.
    thread_id: ThreadId,
    // `None` while there are no projects.
    project_id: Option<ProjectId>,
    harness: HarnessId,
    // What its worktree starts from, if it gets one.
    worktree: Option<WorktreeBase>,
    config: RunConfig,
    // The thread it goes on from, whose folder it starts in.
    from: Option<ForkedFrom>,
}

// What the host was last asked to start early, and when.
struct Prepared {
    harness: HarnessId,
    config: RunConfig,
    suggest: bool,
    at: Instant,
}

struct Opened {
    thread_id: ThreadId,
    // Set, the view shows this subagent's timeline instead: read-only, without a composer.
    subagent: Option<ItemId>,
    store: Entity<ThreadStore>,
    _subscriptions: [Subscription; 2],
}

// A thread this one's agent started, open while it waits for the user, so its approvals show on
// this thread's card too: the user is watching the thread that delegated, not the delegate.
struct Child {
    store: Entity<ThreadStore>,
    _observing: Subscription,
}

// The approval the card shows: this thread's own first, then its children's.
#[derive(Clone)]
pub(crate) struct Shown {
    pub thread_id: ThreadId,
    pub approval: Approval,
    // The title of the child it's from.
    pub from: Option<SharedString>,
}

type Tail = (usize, Option<(ItemId, ItemStatus)>);

// The images an item shows, each with what the viewer calls it.
fn item_images(item: &Item) -> Vec<(ImageRef, SharedString)> {
    if let ItemKind::UserMessage { content } = &item.kind {
        return (content.iter())
            .filter_map(|block| match block {
                ContentBlock::Attachment(attachment)
                    if attachment.kind == AttachmentKind::Image =>
                {
                    let image = ImageRef::Stored(attachment.path.clone());
                    Some((image, attachment.name.clone().into()))
                }
                _ => None,
            })
            .collect();
    }
    if let ItemKind::AssistantMessage { text } = &item.kind {
        if !text.contains("![") {
            return Vec::new();
        }
        return linked_images(item.id, &markdown::parse(text));
    }
    (tools::shown_image(item).into_iter())
        .map(|shown| (shown.image, shown.caption.unwrap_or(shown.name).into()))
        .collect()
}

fn linked_images<'a>(
    item: ItemId,
    blocks: impl IntoIterator<Item = &'a markdown::Block>,
) -> Vec<(ImageRef, SharedString)> {
    (markdown::images(blocks).into_iter())
        .map(|link| {
            let name = attachments::link_name(&link);
            (ImageRef::Linked(item, link.url), name)
        })
        .collect()
}

struct Viewer {
    images: Vec<ViewerImage>,
    index: usize,
    open: bool,
}

enum ViewerImage {
    // On the host, in `thumbnails` once it's here.
    Remote {
        image: ImageRef,
        name: SharedString,
    },
    Local {
        image: Arc<Image>,
        name: SharedString,
    },
}

// One message on its way, with the IDs every try of it reuses.
struct Attempt {
    thread_id: ThreadId,
    message_id: ItemId,
    // Set while the thread may not exist yet: the draft it's created from.
    draft: Option<Draft>,
    outgoing: Outgoing,
    title: Option<AutoTitle>,
    // Into the running turn (see `SendMessage`).
    steer: bool,
    // Its ID in the queue it was taken from, where it goes back if the agent turns out to be
    // busy.
    queued: Option<usize>,
}

// A message on its way, as the timeline shows it until the thread has it: starting the agent and
// taking a checkpoint come first, which can take seconds.
struct Echo {
    message: Item,
    // The thread it starts gets a worktree.
    worktree: bool,
}

// Sent while the agent works, waiting for its turn to end.
struct Queued {
    id: usize,
    outgoing: Outgoing,
    // Interrupted the turn to go next, ahead of the ones that wait.
    first: bool,
    // How the timeline shows it. The one it's sent as has another ID.
    message: Item,
}

struct Steering {
    message_id: ItemId,
    // The one it had in the queue, if it's from there.
    id: usize,
    message: Item,
    // The host has it, so it can be taken back.
    sent: bool,
}

fn waiting_messages<'a>(
    steering: &'a [Steering],
    queue: &'a [Queued],
) -> impl Iterator<Item = (usize, &'a Item)> {
    let steered = (steering.iter()).map(|steering| (steering.id, &steering.message));
    steered.chain((queue.iter()).map(|queued| (queued.id, &queued.message)))
}

#[derive(Clone, Copy, PartialEq)]
enum ShelfKey {
    Source,
    Usage,
    Goal,
    Background,
    // An approval, or the offer to compact.
    Card,
}

impl ShelfKey {
    fn element_id(self) -> ElementId {
        match self {
            Self::Source => "shelf-source".into(),
            Self::Usage => "shelf-usage".into(),
            Self::Goal => "shelf-goal".into(),
            Self::Background => "shelf-background".into(),
            Self::Card => "shelf-card".into(),
        }
    }
}

// What a row of the shelf is drawn from, all of it here so it can still be once it's gone.
// Background work and approvals are kept apart, in `background_tasks` and `last_approval`.
enum ShelfRow {
    // What a draft continues.
    Source {
        title: String,
        removable: bool,
    },
    Usage {
        harness: HarnessId,
        limit: UsageLimit,
    },
    Goal {
        goal: Goal,
        pursuit: Pursuit,
    },
    Background,
    Approval,
    Compaction {
        expiry: Timestamp,
        tokens: String,
    },
}

// What a send takes out of the composer, and puts back if it fails.
#[derive(Clone)]
pub(crate) struct Outgoing {
    draft: ui::InputSnapshot,
    attachments: Vec<Pending>,
}

impl Outgoing {
    fn message(&self, id: ItemId) -> Item {
        let kind = ItemKind::UserMessage {
            content: self.content(),
        };
        Item {
            id,
            ..Item::new(SessionId::generate(), None, ItemStatus::Completed, kind)
        }
    }

    pub(crate) fn content(&self) -> Vec<ContentBlock> {
        let text = self.draft.value();
        let mut blocks = Vec::new();
        let mut start = text.len() - text.trim_start().len();
        // A command's pill goes as its text, which the harness runs.
        for pill in self.draft.pills() {
            let range = pill.range();
            let name = &text[range.start + 1..range.end];
            let block = match &text[range.start..range.start + 1] {
                "@" if pill.icon() == SECRET_ICON.into() => ContentBlock::Secret {
                    name: name.into(),
                    path: None,
                },
                "@" => {
                    let (path, lines) = split_mention(name);
                    ContentBlock::FileRef {
                        path: path.into(),
                        lines,
                    }
                }
                "$" => ContentBlock::Skill { name: name.into() },
                _ => continue,
            };
            if start < range.start {
                blocks.push(ContentBlock::Text {
                    text: text[start..range.start].to_owned(),
                });
            }
            start = range.end;
            blocks.push(block);
        }
        let tail = text[start..].trim_end();
        if !tail.is_empty() {
            blocks.push(ContentBlock::Text {
                text: tail.to_owned(),
            });
        }
        let attachments = self
            .attachments
            .iter()
            .filter_map(|pending| match &pending.state {
                PendingState::Ready(attachment) => {
                    Some(ContentBlock::Attachment(attachment.clone()))
                }
                _ => None,
            });
        blocks.extend(attachments);
        blocks
    }

    // A sent message as it would be written. `None` for one with parts a composer can't hold.
    pub(crate) fn from_content(
        content: &[ContentBlock],
        next_attachment: &mut usize,
        thumbnails: &Thumbnails,
    ) -> Option<Self> {
        let mut attachments = Vec::new();
        for block in content {
            match block {
                ContentBlock::Attachment(attachment) => {
                    let stored = ImageRef::Stored(attachment.path.clone());
                    attachments.push(Pending {
                        id: *next_attachment,
                        name: attachment.name.clone().into(),
                        size: attachment.size,
                        preview: (thumbnails.get(&stored))
                            .and_then(Thumbnail::image)
                            .cloned(),
                        bytes: None,
                        state: PendingState::Ready(attachment.clone()),
                    });
                    *next_attachment += 1;
                }
                ContentBlock::Image { .. } | ContentBlock::Unknown => return None,
                _ => {}
            }
        }
        let (text, pills) = timeline::message_pills(content);
        Some(Self {
            draft: ui::InputSnapshot::new(text, pills),
            attachments,
        })
    }

    // Commands run as a turn of their own, so they never steer.
    fn is_command(&self) -> bool {
        commands::leading(self.draft.value().trim_start()).is_some()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.attachments.is_empty() && self.draft.value().trim().is_empty()
    }

    pub(crate) fn preview(&self) -> String {
        let text = self.draft.value().trim();
        match text.lines().next() {
            Some(line) => line.to_owned(),
            None => match &self.attachments[..] {
                [one] => one.name.to_string(),
                many => format!("{} attachments", many.len()),
            },
        }
    }

    fn title(&self) -> Option<String> {
        title_from_message(self.draft.value().trim()).or_else(|| {
            let first = self.attachments.first()?;
            title_from_message(&first.name)
        })
    }

    fn auto_title(&self, harness: &HarnessId) -> Option<AutoTitle> {
        let text = self.draft.value().trim();
        if let Some((range, command)) = commands::leading_for(harness, text)
            && text[range.end..].trim().is_empty()
            && self.attachments.is_empty()
        {
            return Some(AutoTitle {
                fallback: command.title.to_owned(),
                prompt: None,
                branch: false,
            });
        }
        Some(AutoTitle {
            fallback: self.title()?,
            prompt: title_prompt(self.draft.value().trim()),
            branch: false,
        })
    }
}

// A thread's first message titles it with the text generation model's title once that's
// back; until then it keeps the default title. Without a generated title, the message's first
// line. Either way only if the thread wasn't renamed meanwhile.
struct AutoTitle {
    fallback: String,
    prompt: Option<String>,
    // The thread got a worktree, whose branch can be named after the generated title too.
    branch: bool,
}

pub(crate) struct OpenDiff {
    pub diff: Diff,
    _highlighting: Option<Task<()>>,
}

enum Mode {
    Draft(Draft),
    Thread(Opened),
}

pub struct ThreadView {
    client: Client,
    mode: Mode,
    host_store: Entity<HostStore>,
    status: Entity<ConnectionStatus>,
    list: ListState,
    pub(crate) composer: Entity<TextInput>,
    menu: Entity<ComposerMenu>,
    // Where the view and the composer's shelf start, which is the menu's room.
    top: Rc<Cell<Pixels>>,
    shelf_top: Rc<Cell<Pixels>>,
    drafts: Entity<Drafts>,
    shape: Shape,
    pub(crate) dictation: Option<Dictation>,
    // Whether it was dictating when the mic button was last pressed.
    pub(crate) mic_was_on: bool,
    pub(crate) mic_hold: Option<Hold>,
    // How far the mic shows what it hears, and how far voice mode's color.
    listens: Presence,
    voiced: Presence,
    filled: f32,
    // The mic button over the send button.
    takeover: Presence,
    place: ComposerPlace,
    folds: Folds,
    // The list's rows, derived from the store's items; the list holds one entry per block.
    pub(crate) blocks: Vec<Block>,
    // The first item whose row must re-render at the next sync, and whether the store reset.
    dirty: Option<usize>,
    reset: bool,
    blocks_stale: bool,
    // Folds opening or closing; a closing one still shows until its motion ends.
    motion: HashMap<Fold, Motion>,
    arrivals: Arrivals,
    heights: Heights,
    turn_status: Option<TurnStatus>,
    trail: Trail,
    hold: Wait,
    // The turn that ran at the last sync.
    ran: Option<TurnId>,
    // The tail (item count, last item and its status) a running turn went idle at, and when.
    idle: Option<(Tail, Instant)>,
    // Re-renders each second while a turn runs, for its elapsed time.
    ticker: Option<Task<()>>,
    // What was just copied, while its button shows a check.
    copied: Option<MessageKey>,
    // The row the mouse is over and its message, whose actions fade in. An answer spans its
    // messages' rows and its footer's, so leaving one row only clears what that row set.
    hovered: Option<(Block, MessageKey)>,
    // Parsed when a row renders, so deltas between frames cost one parse.
    pub(crate) markdown: HashMap<ItemId, Markdown>,
    // Of edits and writes, worked out when their row first shows open.
    diffs: HashMap<ItemId, OpenDiff>,
    whole_diffs: HashSet<ItemId>,
    pub(crate) changes: Changes,
    // Over the whole timeline, a row per block.
    selection: TextSelection,
    // Answers on their way or given: the buttons stay off until the approval is gone.
    answering: HashSet<ApprovalId>,
    // For the shown approval, when it asks questions.
    questions: Option<QuestionForm>,
    // For the shown approval, when it asks for a secret.
    secret: Option<SecretForm>,
    // Kept while its modal fades out.
    pub(crate) secret_paste: Option<SecretPaste>,
    pub(crate) secret_paste_open: bool,
    // The shown approval, kept to draw its card while it leaves.
    last_approval: Option<(Shown, Ask)>,
    shelf: Rows<ShelfKey, ShelfRow>,
    // Off until everything has loaded once, so what's there on opening just shows.
    shelf_ready: bool,
    // By ID, so the oldest child's approvals come first.
    children: BTreeMap<ThreadId, Child>,
    prepared: Option<Prepared>,
    sending: bool,
    // Sent without a reply, so it may or may not be on the host.
    unconfirmed: Option<Attempt>,
    // Sent while the agent worked; the first goes once it's done.
    queue: Vec<Queued>,
    next_queued: usize,
    // A queued message failed: the queue waits for the user.
    queue_held: bool,
    // Steered into the turn, until the agent takes them in.
    steering: Vec<Steering>,
    // Stopped for a message on the shelf. Stopping again could hit the turn that message starts.
    stopped_for_message: Option<TurnId>,
    // The last message sent from here, as it was written, until the agent answers it.
    last_sent: Option<(ItemId, Outgoing)>,
    // A turn being stopped before the agent answered, and its message, which comes back to the
    // composer if the host withdraws it.
    taking_back: Option<(TurnId, Outgoing)>,
    error: Option<SharedString>,
    // In the composer, to go with the next message.
    attachments: Vec<Pending>,
    next_attachment: usize,
    // Sent images' pictures, fetched from the host as their rows show.
    thumbnails: Thumbnails,
    // Of the agent's messages, as their rows show.
    diagrams: Diagrams,
    // Loaded or loading, to highlight code in messages.
    languages: HashSet<SharedString>,
    // Of the links in the agent's messages, by URL, as their rows show.
    link_previews: HashMap<SharedString, LinkPreview>,
    pub(crate) code_files: CodeFiles,
    // Waiting for the selection to go: they change the text it's in.
    arrived_previews: Vec<(SharedString, LinkPreview)>,
    // Kept after closing, with `open` false, so it can animate out.
    viewer: Option<Viewer>,
    // Created from this view's draft: nothing to load, so the start screen stays until the
    // first item arrives instead of flashing a spinner.
    fresh: bool,
    echo: Option<Echo>,
    // The placeholder and the keys after it, as the composer has them.
    prompting: (SharedString, Option<SharedString>),
    // Which of the moment's lines the placeholder is. Starts from the draft's or thread's ID, so
    // chats differ, and goes on to the next whenever the moment changes.
    moment: Moment,
    line_pick: usize,
    // The turn whose suggestion the user dismissed, or answered with a message of their own.
    dismissed_suggestion: Option<TurnId>,
    // The cache expiry that compacting was last offered for, once answered or written past.
    dismissed_compaction: Option<Timestamp>,
    goal_open: bool,
    goal_fold: Presence,
    background_open: bool,
    background_fold: Presence,
    background_tasks: Rows<ItemId, Running>,
    updates_open: bool,
    // Draws the offer when the cache expires with the thread open.
    cache_timer: Option<(Timestamp, Task<()>)>,
    chat_layout: ChatLayout,
    focus_handle: FocusHandle,
    _host_subscriptions: [Subscription; 2],
    _subscriptions: Vec<Subscription>,
}

// The settings the timeline's rows are drawn with; a change re-derives and remeasures them.
#[derive(Clone, Copy, PartialEq)]
struct ChatLayout {
    width: ChatWidth,
    font_size: Pixels,
    expand_tool_calls: bool,
    show_reasoning: bool,
    show_elapsed_time: bool,
}

impl ChatLayout {
    fn read(cx: &App) -> Self {
        let settings = cx.settings();
        Self {
            width: settings.chat_width,
            font_size: settings.chat_font_size(),
            expand_tool_calls: settings.expand_tool_calls,
            show_reasoning: settings.show_reasoning,
            show_elapsed_time: settings.show_elapsed_time,
        }
    }
}

impl EventEmitter<ThreadViewEvent> for ThreadView {}

impl ThreadView {
    pub fn new(
        client: Client,
        thread_id: ThreadId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let opened = Self::open(&client, thread_id, None, cx);
        let mut this = Self::build(client, Mode::Thread(opened), window, cx);
        this.sync_blocks(cx);
        this.sync_children(cx);
        this.load_draft(cx);
        this
    }

    pub fn subagent(
        client: Client,
        thread_id: ThreadId,
        call: ItemId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let opened = Self::open(&client, thread_id, Some(call), cx);
        let mut this = Self::build(client, Mode::Thread(opened), window, cx);
        this.sync_blocks(cx);
        this
    }

    pub fn draft(
        client: Client,
        project_id: ProjectId,
        harness: HarnessId,
        worktree: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let id = DraftId::generate();
        Self::open_draft(client, Some(project_id), id, harness, worktree, window, cx)
    }

    // With what was written on it, if it's kept; `harness` and `worktree` are for a new one.
    pub fn open_draft(
        client: Client,
        project_id: Option<ProjectId>,
        id: DraftId,
        harness: HarnessId,
        worktree: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let settings = cx.settings();
        let defaults = (settings.default_models.get(harness.as_str()).cloned()).unwrap_or_default();
        let config = RunConfig {
            model: defaults.model,
            effort: defaults.effort.as_deref().map(Effort::parse),
            fast_mode: defaults.fast_mode,
            access: settings.default_access.as_deref().map(Access::parse),
        };
        let mut draft = Draft {
            id,
            thread_id: ThreadId::generate(),
            project_id,
            harness,
            worktree: worktree.then(|| default_base(cx)),
            config,
            from: None,
        };
        let drafts = Drafts::global(cx);
        let kept = drafts.read(cx).get(DraftKey::New(id));
        if let Some(start) = kept.and_then(|kept| kept.start.clone()) {
            draft.harness = start.harness;
            draft.worktree = start.worktree;
            draft.config = start.config;
            draft.from = start.from;
        }
        updates::check(&client, cx);
        let mut this = Self::build(client, Mode::Draft(draft), window, cx);
        this.load_draft(cx);
        this
    }

    fn build(client: Client, mode: Mode, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let host_store = client.host_store();
        let status = client.status();
        let _host_subscriptions = Self::observe_host(&host_store, &status, cx);

        let list = ListState::new(0, ListAlignment::Bottom, px(1024.));
        list.set_follow_mode(FollowMode::Tail);
        let view = cx.entity().downgrade();
        list.set_scroll_handler(move |_, _, cx| {
            view.update(cx, |_, cx| cx.notify()).ok();
        });
        let selection = TextSelection::default();
        selection.set_list(list.clone());
        let view = cx.entity().downgrade();
        selection.set_row_text(move |row, cx| view.upgrade()?.read(cx).row_text(row, cx));

        let composer = cx.new(|cx| {
            TextInput::new(window, cx)
                .size(InputSize::Large)
                .padding_x(composer::FIELD_PADDING)
                .multiline(true)
                .min_rows(1)
                .max_rows(12)
                .submit_on_enter(cx.settings().send_key == SendKey::Enter)
                .word_trigger('@')
                .word_trigger('$')
                .start_trigger('/')
                .bordered(false)
                .filled(false)
        });

        let menu = cx.new(|cx| ComposerMenu::new(composer.clone(), window, cx));
        let drafts = Drafts::global(cx);
        let focus_handle = cx.focus_handle();
        let mut _subscriptions = vec![
            cx.observe(&menu, |_, _, cx| cx.notify()),
            // On to another tab, say, but not another app, which can be what it's about.
            cx.on_focus_out(&focus_handle, window, |this, _, window, cx| {
                if window.is_window_active() {
                    this.finish_dictating(Then::Stay, cx);
                }
            }),
            cx.subscribe_in(&menu, window, |this, _, picked: &Picked, window, cx| {
                let range = picked.range.clone();
                this.composer.update(cx, |input, cx| match &picked.entry {
                    Entry::File(path) => {
                        let (text, name, icon) = file_pill(path, false, None);
                        input.replace_with_pill(range, &text, &name, icon, window, cx);
                    }
                    Entry::Secret(name) => {
                        let text = format!("@{name}");
                        input.replace_with_pill(range, &text, name, SECRET_ICON, window, cx);
                    }
                    Entry::Command(command) => {
                        let text = format!("/{}", command.name);
                        let (name, icon) = (command.name, command.icon);
                        input.replace_with_pill(range, &text, name, icon, window, cx);
                    }
                    Entry::Skill(skill) => {
                        let text = format!("${}", skill.name);
                        input.replace_with_pill(range, &text, &skill.name, SKILL_ICON, window, cx);
                    }
                });
            }),
            cx.observe_global::<Theme>(|this, cx| {
                this.diagrams.clear();
                cx.notify();
            }),
            cx.observe_global::<SyncedSettings>(|this, cx| {
                let submit_on_enter = cx.settings().send_key == SendKey::Enter;
                (this.composer).update(cx, |input, _| input.set_submit_on_enter(submit_on_enter));
                let layout = ChatLayout::read(cx);
                if this.chat_layout != layout {
                    this.chat_layout = layout;
                    this.folds.set_tools_open(layout.expand_tool_calls);
                    this.sync_blocks(cx);
                    // The list keeps rows' heights.
                    this.list.remeasure();
                }
                // The composer follows `suggest_prompts` and the shortcut that takes one.
                cx.notify();
            }),
            cx.subscribe_in(
                &composer,
                window,
                |this, _, event, window, cx| match event {
                    TextInputEvent::Submitted if this.dictation.is_some() => this.send_dictated(cx),
                    TextInputEvent::Submitted => this.send(cx),
                    TextInputEvent::WordTriggered { trigger, at } => {
                        this.open_menu(*trigger, *at, cx)
                    }
                    TextInputEvent::Changed => {
                        this.drop_changed_dictation(cx);
                        this.keep_draft(cx);
                        this.prepare(cx);
                        cx.notify()
                    }
                    TextInputEvent::HintClicked => {
                        this.take_suggestion(window, cx);
                    }
                    TextInputEvent::Cancelled => this.dismiss_suggestion(cx),
                    TextInputEvent::Focused | TextInputEvent::Blurred => cx.notify(),
                },
            ),
        ];

        if let Some(voice) = Voice::try_global(cx) {
            _subscriptions.push(cx.observe(&voice, |_, _, cx| cx.notify()));
        }

        let mut hasher = DefaultHasher::new();
        match &mode {
            Mode::Draft(draft) => draft.id.hash(&mut hasher),
            Mode::Thread(opened) => opened.thread_id.hash(&mut hasher),
        }
        let line_pick = hasher.finish() as usize;

        Self {
            client,
            mode,
            host_store,
            status,
            list,
            composer,
            menu,
            top: Rc::default(),
            shelf_top: Rc::default(),
            drafts,
            shape: Shape::default(),
            dictation: None,
            mic_was_on: false,
            mic_hold: None,
            listens: Presence::with_timing(composer::TAKEOVER, composer::TAKEOVER, |t| {
                ease_out_quint()(t)
            }),
            filled: 0.,
            // The hold has filled it already.
            voiced: Presence::with_timing(Duration::ZERO, composer::TAKEOVER, |t| {
                ease_out_quint()(t)
            }),
            takeover: Presence::with_timing(composer::TAKEOVER, composer::TAKEOVER, |t| {
                ease_out_quint()(t)
            }),
            place: ComposerPlace::default(),
            folds: Folds::new(cx.settings().expand_tool_calls),
            blocks: Vec::new(),
            dirty: None,
            reset: true,
            blocks_stale: false,
            motion: HashMap::new(),
            arrivals: Arrivals::default(),
            heights: Heights::default(),
            turn_status: None,
            trail: Trail::default(),
            hold: Wait::default(),
            ran: None,
            idle: None,
            ticker: None,
            copied: None,
            hovered: None,
            markdown: HashMap::new(),
            diffs: HashMap::new(),
            whole_diffs: HashSet::new(),
            changes: Changes::default(),
            selection,
            answering: HashSet::new(),
            questions: None,
            secret: None,
            secret_paste: None,
            secret_paste_open: false,
            last_approval: None,
            shelf: Rows::default(),
            shelf_ready: false,
            children: BTreeMap::new(),
            prepared: None,
            sending: false,
            unconfirmed: None,
            queue: Vec::new(),
            next_queued: 0,
            queue_held: false,
            steering: Vec::new(),
            stopped_for_message: None,
            last_sent: None,
            taking_back: None,
            error: None,
            attachments: Vec::new(),
            next_attachment: 0,
            thumbnails: Thumbnails::default(),
            diagrams: Diagrams::default(),
            languages: HashSet::new(),
            link_previews: HashMap::new(),
            code_files: CodeFiles::default(),
            arrived_previews: Vec::new(),
            viewer: None,
            fresh: false,
            echo: None,
            prompting: (SharedString::default(), None),
            moment: Moment::New,
            line_pick,
            dismissed_suggestion: None,
            dismissed_compaction: None,
            goal_open: false,
            goal_fold: Presence::with_timing(SHELF_MOTION, SHELF_MOTION, ease_out_cubic),
            background_open: false,
            background_fold: Presence::with_timing(SHELF_MOTION, SHELF_MOTION, ease_out_cubic),
            background_tasks: Rows::default(),
            updates_open: false,
            cache_timer: None,
            chat_layout: ChatLayout::read(cx),
            focus_handle,
            _host_subscriptions,
            _subscriptions,
        }
    }

    pub fn share_composer_place(&mut self, place: ComposerPlace) {
        self.place = place;
    }

    fn observe_host(
        host_store: &Entity<HostStore>,
        status: &Entity<ConnectionStatus>,
        cx: &mut Context<Self>,
    ) -> [Subscription; 2] {
        [
            cx.observe(host_store, |this, _, cx| {
                // Whether the thread has a worktree.
                this.blocks_stale = true;
                this.sync_children(cx);
                this.confirm_sent(cx);
                this.drain_queue(cx);
                cx.notify()
            }),
            cx.observe(status, |this, _, cx| {
                if matches!(this.mode, Mode::Draft(_)) {
                    updates::check(&this.client, cx);
                }
                this.drain_queue(cx);
                cx.notify()
            }),
        ]
    }

    pub fn move_draft(&mut self, project: ProjectRef, cx: &mut Context<Self>) {
        if !self.can_move() || self.project() == Some(project) {
            return;
        }
        let Some(client) = Client::for_host(project.host, cx) else {
            return;
        };
        let base = default_base(cx);
        let Mode::Draft(draft) = &mut self.mode else {
            return;
        };
        draft.project_id = Some(project.project);
        draft.from = None;
        // One picked by name was the other project's.
        draft.worktree = draft.worktree.take().map(|_| base);
        let early = self.prepared.take().map(|_| draft.thread_id);
        if project.host != self.client.host_id() {
            // The agent started early there has nothing coming.
            if let Some(thread_id) = early {
                self.client.stop_thread(thread_id, cx).detach();
            }
            self.set_client(client, cx);
        }
        self.error = None;
        self.keep_draft(cx);
        self.prepare(cx);
        cx.emit(ThreadViewEvent::Moved);
        cx.notify();
    }

    // Makes the draft go on from another thread's turn: with its agent and in its folder, until
    // something else is picked.
    pub fn continue_from(&mut self, from: ForkedFrom, cx: &mut Context<Self>) {
        let host = self.host_store.read(cx);
        let Some(source) = host.thread(from.thread_id).filter(|_| self.can_move()) else {
            return;
        };
        let (harness, config) = (source.harness.clone(), source.config.clone());
        if let Mode::Draft(draft) = &mut self.mode {
            draft.from = Some(from);
            draft.harness = harness;
            draft.config = config;
            draft.worktree = None;
        }
        self.source_changed(cx);
    }

    fn drop_source(&mut self, cx: &mut Context<Self>) {
        if self.can_move()
            && let Mode::Draft(draft) = &mut self.mode
        {
            draft.from = None;
            self.source_changed(cx);
        }
    }

    fn source_changed(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        self.keep_draft(cx);
        self.prepare(cx);
        cx.notify();
    }

    // What the draft or thread continues.
    fn source(&self, cx: &App) -> Option<ForkedFrom> {
        match &self.mode {
            Mode::Draft(draft) => draft.from,
            Mode::Thread(opened) if opened.subagent.is_some() => None,
            Mode::Thread(opened) => {
                (self.host_store.read(cx).thread(opened.thread_id))?.forked_from
            }
        }
    }

    // `None` once that thread is deleted.
    fn source_thread<'a>(&self, cx: &'a App) -> Option<&'a Thread> {
        let source = self.source(cx)?;
        self.host_store.read(cx).thread(source.thread_id)
    }

    fn toggle_worktree(&mut self, cx: &mut Context<Self>) {
        if !self.can_move() {
            return;
        }
        let base = default_base(cx);
        let Mode::Draft(draft) = &mut self.mode else {
            return;
        };
        draft.worktree = match draft.worktree {
            Some(_) => None,
            None => Some(base),
        };
        // The agent started early is in the project's folder.
        if draft.worktree.is_some() && self.prepared.take().is_some() {
            self.client.stop_thread(draft.thread_id, cx).detach();
        }
        self.error = None;
        self.keep_draft(cx);
        self.prepare(cx);
        cx.notify();
    }

    fn pick_base(&mut self, name: String, cx: &mut Context<Self>) {
        if self.can_move()
            && let Mode::Draft(draft) = &mut self.mode
        {
            draft.worktree = Some(WorktreeBase::Branch { name });
            self.error = None;
            self.keep_draft(cx);
            cx.notify();
        }
    }

    // The draft's, where one can be made: worktrees may be the default, but not every project is
    // a repository.
    fn draft_worktree(&self, cx: &mut Context<Self>) -> Option<WorktreeBase> {
        let Mode::Draft(draft) = &self.mode else {
            return None;
        };
        let base = draft.worktree.clone()?;
        let (root, _) = self.files(cx)?;
        let git = self.client.watch_git(root, cx);
        (git.read(cx).has_commit() != Some(false)).then_some(base)
    }

    // Not while its thread may be on its way to the host.
    pub fn can_move(&self) -> bool {
        matches!(self.mode, Mode::Draft(_)) && !self.sending && self.unconfirmed.is_none()
    }

    // A new thread nothing was written for yet, and that doesn't continue another.
    pub fn is_blank(&self, cx: &App) -> bool {
        self.can_move() && !self.has_draft(cx) && self.source(cx).is_none()
    }

    fn lacks_project(&self) -> bool {
        matches!(&self.mode, Mode::Draft(draft) if draft.project_id.is_none())
    }

    // The draft's project.
    fn project(&self) -> Option<ProjectRef> {
        match &self.mode {
            Mode::Draft(draft) => Some(self.client.project_ref(draft.project_id?)),
            Mode::Thread(_) => None,
        }
    }

    // Attachments are on the host they were uploaded to, so they go up again.
    fn set_client(&mut self, client: Client, cx: &mut Context<Self>) {
        self.host_store = client.host_store();
        self.status = client.status();
        self._host_subscriptions = Self::observe_host(&self.host_store, &self.status, cx);
        let from = std::mem::replace(&mut self.client, client);
        updates::check(&self.client, cx);
        for pending in self.attachments.clone() {
            let (id, preview) = (pending.id, pending.preview);
            let bytes = match (pending.bytes, pending.state) {
                (Some(bytes), _) => Task::ready(Ok(bytes)),
                // From a draft that was kept: only the old host has the file.
                (None, PendingState::Ready(attachment)) => {
                    let read = from.attachment(attachment.path, cx);
                    cx.spawn(async move |_, _| read.await.map(Arc::new))
                }
                _ => continue,
            };
            if let Some(pending) = self.attachments.iter_mut().find(|p| p.id == id) {
                pending.state = PendingState::Uploading;
            }
            cx.spawn(async move |this, cx| {
                let bytes = bytes.await;
                this.update(cx, |this, cx| match bytes {
                    Ok(bytes) => this.upload(id, bytes, preview, cx),
                    Err(err) => this.attachment_failed(id, err.to_string().into(), cx),
                })
                .ok();
            })
            .detach();
        }
    }

    fn project_picker(&self, cx: &mut Context<Self>) -> Option<ProjectPicker> {
        let (root, _) = self.files(cx)?;
        let view = cx.entity().downgrade();
        let picker = ProjectPicker::new("composer-project", self.client.clone(), root).on_switched(
            move |cx| {
                view.update(cx, |this, cx| {
                    // The host ended the agent it had started on the old branch.
                    this.prepared = None;
                    this.prepare(cx);
                })
                .ok();
            },
        );
        if !self.can_move() {
            return Some(picker);
        }
        let worktree = match &self.mode {
            Mode::Draft(draft) => draft.worktree.clone(),
            Mode::Thread(_) => None,
        };
        let view = cx.entity().downgrade();
        let (toggled, based) = (view.clone(), view.clone());
        let picker = (picker.worktree(worktree))
            .on_toggle_worktree(move |cx| {
                (toggled.update(cx, |this, cx| this.toggle_worktree(cx))).ok();
            })
            .on_base(move |name, cx| {
                (based.update(cx, |this, cx| this.pick_base(name, cx))).ok();
            });
        Some(picker.on_pick(move |project, _, cx| {
            view.update(cx, |this, cx| this.move_draft(project, cx))
                .ok();
        }))
    }

    fn open(
        client: &Client,
        thread_id: ThreadId,
        subagent: Option<ItemId>,
        cx: &mut Context<Self>,
    ) -> Opened {
        let store = client.open_thread(thread_id, cx);
        let _subscriptions = [
            cx.observe(&store, |this, _, cx| {
                this.sync_echo(cx);
                this.prune_answering(cx);
                this.blocks_stale = true;
                this.confirm_sent(cx);
                this.sync_taken_back(cx);
                this.drain_queue(cx);
                cx.notify();
            }),
            cx.subscribe(&store, Self::on_store_event),
        ];
        Opened {
            thread_id,
            subagent,
            store,
            _subscriptions,
        }
    }

    pub fn target(&self) -> ThreadTarget {
        match &self.mode {
            Mode::Draft(draft) => match draft.project_id {
                Some(project) => ThreadTarget::Draft(self.client.project_ref(project), draft.id),
                None => ThreadTarget::NoProject(self.client.host_id(), draft.id),
            },
            Mode::Thread(opened) => {
                let thread = self.client.thread_ref(opened.thread_id);
                match opened.subagent {
                    Some(call) => ThreadTarget::Subagent(thread, call),
                    None => ThreadTarget::Thread(thread),
                }
            }
        }
    }

    // The call that started the subagent this view shows, if it shows one.
    fn subagent_call(&self) -> Option<ItemId> {
        match &self.mode {
            Mode::Draft(_) => None,
            Mode::Thread(opened) => opened.subagent,
        }
    }

    fn shown_subagent<'a>(&self, cx: &'a App) -> Option<&'a SubagentState> {
        self.store()?.read(cx).subagent(self.subagent_call()?)
    }

    // `None` until the thread has loaded.
    pub fn subagent_title(&self, cx: &App) -> Option<SharedString> {
        let call = self.store()?.read(cx).tool_call(self.subagent_call()?)?;
        Some(tools::title(call).into())
    }

    pub fn subagent_status(&self, cx: &App) -> ThreadStatus {
        match self.shown_subagent(cx).map(|state| state.subagent.status) {
            Some(ItemStatus::InProgress) if self.waiting(cx) => ThreadStatus::AwaitingApproval,
            Some(ItemStatus::InProgress) => ThreadStatus::Running,
            Some(ItemStatus::Failed) => ThreadStatus::Errored,
            _ => ThreadStatus::Idle,
        }
    }

    // Whether the host is known to be at it, so the timeline can say so.
    fn echo_in_progress(&self) -> bool {
        self.echo.is_some() && self.unconfirmed.is_none()
    }

    // Of the worktree made for this thread, not one it shares with the thread that started it or
    // the one it continues.
    fn worktree_branch<'a>(&self, cx: &'a App) -> Option<&'a str> {
        if self.subagent_call().is_some() {
            return None;
        }
        let host = self.host_store.read(cx);
        let thread = host.thread(self.thread_id()?)?;
        let tree = thread.worktree.as_ref()?;
        let source = thread.forked_from.map(|from| from.thread_id);
        let shared = (thread.parent.into_iter().chain(source))
            .filter_map(|other| host.thread(other)?.worktree.as_ref())
            .any(|others| others.path == tree.path);
        (!shared).then_some(tree.branch.as_str())
    }

    // What the timeline shows: the thread's items, or its subagent's.
    pub(crate) fn items<'a>(&self, cx: &'a App) -> &'a [Item] {
        match (self.store(), self.subagent_call()) {
            (None, _) => &[],
            (Some(store), None) => store.read(cx).items(),
            (Some(_), Some(_)) => (self.shown_subagent(cx)).map_or(&[], |state| &state.items),
        }
    }

    // The running turn of what the timeline shows, and since when.
    fn active_turn(&self, cx: &App) -> Option<(TurnId, Timestamp)> {
        if self.subagent_call().is_some() {
            let subagent = self.shown_subagent(cx)?.subagent;
            return (subagent.is_running()).then_some((subagent.turn_id, subagent.started_at));
        }
        let turn = self.store()?.read(cx).active_turn()?;
        Some((turn.turn_id, turn.started_at))
    }

    // Whether something the timeline shows waits for the user.
    fn waiting(&self, cx: &App) -> bool {
        let Some(store) = self.store() else {
            return false;
        };
        let approvals = store.read(cx).pending_approvals();
        match self.subagent_call() {
            None => !approvals.is_empty(),
            Some(_) => (self.items(cx).iter())
                .any(|item| approvals.iter().any(|a| a.item_id == Some(item.id))),
        }
    }

    // The calls whose subagents still run.
    fn working(&self, cx: &App) -> HashSet<ItemId> {
        (self.store().into_iter())
            .flat_map(|store| store.read(cx).subagents())
            .filter(|state| state.subagent.is_running())
            .map(|state| state.subagent.call)
            .collect()
    }

    pub(crate) fn open_subagent(&mut self, call: ItemId, cx: &mut Context<Self>) {
        if let Some(thread_id) = self.thread_id() {
            let thread = self.client.thread_ref(thread_id);
            cx.emit(ThreadViewEvent::OpenSubagent(thread, call));
        }
    }

    pub fn client(&self) -> &Client {
        &self.client
    }

    pub fn thread_id(&self) -> Option<ThreadId> {
        match &self.mode {
            Mode::Draft(_) => None,
            Mode::Thread(opened) => Some(opened.thread_id),
        }
    }

    pub fn store(&self) -> Option<&Entity<ThreadStore>> {
        match &self.mode {
            Mode::Draft(_) => None,
            Mode::Thread(opened) => Some(&opened.store),
        }
    }

    pub fn focus_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A subagent's view has no composer, but its shortcuts need the focus in it.
        let handle = match self.subagent_call() {
            Some(_) => self.focus_handle.clone(),
            None => self.composer.focus_handle(cx),
        };
        window.focus(&handle, cx);
    }

    // `path` is from the thread's folder, or absolute.
    pub fn mention_path(
        &mut self,
        path: &str,
        directory: bool,
        lines: Option<LineRange>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.subagent_call().is_some() {
            return;
        }
        self.composer.update(cx, |input, cx| {
            // Agents only see a mention where a word starts.
            let before = input.text_before();
            if !before.is_empty() && !before.ends_with(char::is_whitespace) {
                input.insert_text(" ", window, cx);
            }
            let (text, name, icon) = file_pill(path, directory, lines);
            input.insert_pill(&text, &name, icon, window, cx);
        });
        self.focus_composer(window, cx);
    }

    // The store notifies after its events, so they only note what changed and the observer
    // syncs the list once.
    fn on_store_event(
        &mut self,
        _: Entity<ThreadStore>,
        event: &ThreadStoreEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            ThreadStoreEvent::Reset => {
                self.markdown.clear();
                self.diffs.clear();
                self.arrivals.clear();
                self.trail.clear();
                self.recheck_all_code_files();
                self.reset = true;
            }
            ThreadStoreEvent::ItemsInserted { range } if self.subagent_call().is_none() => {
                self.items_inserted(range.clone(), cx)
            }
            ThreadStoreEvent::ItemChanged { index } if self.subagent_call().is_none() => {
                self.item_changed(*index, cx)
            }
            ThreadStoreEvent::ItemsRemoved { range } if self.subagent_call().is_none() => {
                self.mark_dirty(range.start)
            }
            ThreadStoreEvent::ItemsInserted { .. }
            | ThreadStoreEvent::ItemChanged { .. }
            | ThreadStoreEvent::ItemsRemoved { .. } => {}
            ThreadStoreEvent::Subagent { call, change } if Some(*call) == self.subagent_call() => {
                match change {
                    SubagentChange::ItemsInserted { range } => {
                        self.items_inserted(range.clone(), cx)
                    }
                    SubagentChange::ItemChanged { index } => self.item_changed(*index, cx),
                    SubagentChange::Status => {}
                }
            }
            // Its row is taller than the plain call's it takes the place of; nothing else
            // changes its height.
            ThreadStoreEvent::Subagent { call, change } => {
                if *change == SubagentChange::Status {
                    self.recheck_all_code_files();
                }
                if *change == SubagentChange::Status
                    && let Some(index) = self.items(cx).iter().rposition(|i| i.id == *call)
                {
                    self.mark_dirty(index);
                }
            }
        }
    }

    fn items_inserted(&mut self, range: Range<usize>, cx: &Context<Self>) {
        self.mark_dirty(range.start);
        for index in range.clone() {
            self.recheck_code_files(index, cx);
        }
        if !cx.reduce_motion()
            && let Some(items) = self.items(cx).get(range)
        {
            let shown = self.echo.as_ref().map(|echo| echo.message.id);
            (self.arrivals).inserted(items.iter().filter(|item| Some(item.id) != shown));
        }
    }

    fn item_changed(&mut self, index: usize, cx: &Context<Self>) {
        self.recheck_code_files(index, cx);
        if let Some(item) = self.items(cx).get(index) {
            self.diffs.remove(&item.id);
        }
        self.mark_dirty(index);
    }

    pub(crate) fn open_source(&mut self, cx: &mut Context<Self>) {
        if let Some(source) = self.source_thread(cx) {
            let thread = self.client.thread_ref(source.id);
            cx.emit(ThreadViewEvent::OpenThread(thread));
        }
    }

    pub(crate) fn continue_elsewhere(&mut self, turn: TurnId, cx: &mut Context<Self>) {
        if let Some(thread_id) = self.thread_id() {
            let thread = self.client.thread_ref(thread_id);
            cx.emit(ThreadViewEvent::Continue(thread, turn));
        }
    }

    // From a subagent's view, back to its thread.
    pub(crate) fn open_thread(&mut self, cx: &mut Context<Self>) {
        if let Some(thread_id) = self.thread_id() {
            let thread = self.client.thread_ref(thread_id);
            cx.emit(ThreadViewEvent::OpenThread(thread));
        }
    }

    fn mark_dirty(&mut self, index: usize) {
        self.dirty = Some(self.dirty.map_or(index, |dirty| dirty.min(index)));
    }

    fn sync_blocks(&mut self, cx: &mut Context<Self>) {
        self.blocks_stale = false;
        let dirty = self.dirty.take();
        let active = self.active_turn(cx).map(|(turn, _)| turn);
        if let Some(ended) = std::mem::replace(&mut self.ran, active)
            && active != Some(ended)
            && !self.reset
        {
            self.fold_work(ended, cx);
        }
        let mut shown: HashSet<Fold> = self.folds.open_turns().collect();
        shown.extend(
            (self.motion.iter()).filter_map(|(fold, motion)| (!motion.opening).then_some(*fold)),
        );
        let reasoning = cx.settings().show_reasoning;
        let mut blocks = match self.store() {
            Some(store) => {
                let interrupted = match self.subagent_call() {
                    None => Cow::Borrowed(store.read(cx).interrupted_turns()),
                    Some(_) => Cow::Owned(
                        (self.shown_subagent(cx).into_iter())
                            .map(|state| state.subagent)
                            .filter(|subagent| subagent.status == ItemStatus::Interrupted)
                            .map(|subagent| subagent.turn_id)
                            .collect(),
                    ),
                };
                let working = self.working(cx);
                // A subagent's items can have the turn of the thread's own.
                let changes = match self.subagent_call() {
                    None => Cow::Borrowed(store.read(cx).changes()),
                    Some(_) => Cow::Owned(HashMap::new()),
                };
                blocks::blocks(
                    self.items(cx),
                    active,
                    &interrupted,
                    &shown,
                    &working,
                    &changes,
                    reasoning,
                )
            }
            None => Vec::new(),
        };
        if self.echo.is_some() {
            let at = self.items(cx).len();
            let status = matches!(blocks.last(), Some(Block::Status(_)));
            blocks.insert(blocks.len() - status as usize, Block::Echo(at));
            if !status && self.echo_in_progress() && self.store().is_some() {
                blocks.push(Block::Status(at));
            }
        }
        let making = self.echo_in_progress() && self.echo.as_ref().is_some_and(|e| e.worktree);
        if making || self.worktree_branch(cx).is_some() {
            let items = self.items(cx);
            let first = blocks.iter().position(|block| match block {
                Block::Item(ix) => matches!(items[*ix].kind, ItemKind::UserMessage { .. }),
                Block::Echo(_) => true,
                _ => false,
            });
            if let Some(row) = first {
                let at = blocks[row].items().end;
                blocks.insert(row + 1, Block::Worktree(at));
            }
        }
        if !blocks.is_empty() && self.source(cx).is_some() {
            blocks.insert(0, Block::Source);
        }
        self.move_mark(&mut blocks, active, cx);
        let at = self.items(cx).len();
        blocks.extend(
            self.waiting_messages()
                .map(|(id, _)| Block::Waiting { at, id }),
        );
        if std::mem::take(&mut self.reset) {
            self.list.reset(blocks.len());
            self.selection.clear();
        } else if let Some((range, count)) = blocks::splice(&self.blocks, &blocks, dirty) {
            self.list.splice(range.clone(), count);
            let (old, new) = (&self.blocks, &blocks);
            let replaced = range.start..range.start + count;
            self.selection.remap_rows(|row| match row {
                _ if row < range.start => Some(row),
                _ if row >= range.end => Some(row - range.end + replaced.end),
                _ => replaced.clone().find(|ix| new.get(*ix) == old.get(row)),
            });
        }
        self.blocks = blocks;
    }

    // Which rows the running turn's mark is on. The status row is only there while it's on none.
    fn move_mark(
        &mut self,
        blocks: &mut Vec<Block>,
        active: Option<TurnId>,
        cx: &mut Context<Self>,
    ) {
        // The bar under a subagent's timeline says how it's doing.
        if self.subagent_call().is_some() {
            blocks.retain(|block| !matches!(block, Block::Status(_)));
            return;
        }
        let items = self.items(cx);
        let subagents = (self.store()).map_or(&[][..], |store| store.read(cx).subagents());
        let lines: Vec<Range<usize>> = (blocks.iter().rev())
            .filter(|block| matches!(block, Block::Item(_) | Block::Run { .. }))
            .filter(|block| active.is_some() && items[block.items().start].turn_id == active)
            .filter(|block| timeline::is_line(block, items, subagents))
            .map(Block::items)
            .collect();
        let row_of = |id: ItemId| {
            let index = items.iter().rposition(|item| item.id == id)?;
            let line = lines.iter().find(|line| line.contains(&index))?;
            Some(items[line.start].id)
        };
        let is_live = |item: &Item| item.status == ItemStatus::InProgress;
        let mut stops: Vec<Stop> = (lines.iter().rev())
            .filter(|line| items[(*line).clone()].iter().any(is_live))
            .map(|line| Stop::Row(items[line.start].id))
            .collect();
        let has_status = blocks.iter().any(|b| matches!(b, Block::Status(_)));
        let asks = self.asking(cx);
        let mut held = false;
        if stops.is_empty() && has_status && !asks.any && !items.last().is_some_and(is_live) {
            // The next call may be about to start.
            let last: Vec<Stop> = (self.trail.stops())
                .filter_map(|stop| match stop {
                    Stop::Row(id) => row_of(id).map(Stop::Row),
                    _ => None,
                })
                .collect();
            if !last.is_empty() && !matches!(self.hold, Wait::Over) {
                stops = last;
                held = true;
            }
        }
        let elsewhere = asks.any
            && !(asks.items.iter()).any(|id| {
                row_of(*id)
                    .map(Stop::Row)
                    .is_some_and(|row| stops.contains(&row))
            });
        let shows_status = has_status && (stops.is_empty() || elsewhere);
        if shows_status {
            stops.push(Stop::Status);
        } else {
            blocks.retain(|block| !matches!(block, Block::Status(_)));
        }
        let rows = lines.iter().map(|line| items[line.start].id).collect();
        let words = self.turn_status.as_ref().map(|status| status.label.clone());
        let animate = !self.reset && !cx.reduce_motion();
        (self.trail).go(active, &stops, rows, row_of, words, animate);
        self.hold = match (held, std::mem::take(&mut self.hold)) {
            (false, _) => Wait::None,
            (true, Wait::On(task)) => Wait::On(task),
            (true, _) => Wait::On(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(HOLD).await;
                this.update(cx, |this, cx| {
                    this.hold = Wait::Over;
                    this.blocks_stale = true;
                    cx.notify();
                })
                .ok();
            })),
        };
    }

    fn asking(&self, cx: &App) -> Asking {
        let approvals = (self.store()).map_or(&[][..], |store| store.read(cx).pending_approvals());
        Asking {
            any: self.waiting(cx),
            items: approvals.iter().filter_map(|a| a.item_id).collect(),
        }
    }

    fn mark_asks(&mut self, cx: &App) {
        let asks = self.asking(cx);
        let items = self.items(cx);
        let rows: HashSet<ItemId> = (asks.items.iter())
            .filter_map(|id| items.iter().rposition(|item| item.id == *id))
            .filter_map(|index| {
                let block = (self.blocks.iter().rev()).find(|b| b.items().contains(&index))?;
                Some(items[block.items().start].id)
            })
            .collect();
        self.trail.ask(|stop| match stop {
            Stop::Row(id) => rows.contains(&id),
            _ => asks.any,
        });
    }

    fn fold_work(&mut self, turn: TurnId, cx: &mut Context<Self>) {
        let fold = Fold::Turn(turn);
        if !self.folds.is_open(&fold) {
            self.move_fold(fold, false, cx);
        }
    }

    fn move_fold(&mut self, fold: Fold, opening: bool, cx: &mut Context<Self>) {
        if cx.reduce_motion() {
            return;
        }
        let now = Instant::now();
        let motion = Motion::toward(opening, self.motion.get(&fold).copied(), now);
        self.motion.insert(fold, motion);
        let remaining = motion.remaining(now);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(remaining).await;
            this.update(cx, |this, cx| this.settle(fold, motion, cx))
                .ok();
        })
        .detach();
    }

    pub(crate) fn toggle(&mut self, fold: Fold, cx: &mut Context<Self>) {
        let opening = self.folds.toggle(fold);
        self.move_fold(fold, opening, cx);
        self.mark_fold_dirty(fold, cx);
        self.sync_blocks(cx);
        cx.notify();
    }

    pub(crate) fn show_whole_diff(&mut self, id: ItemId, cx: &mut Context<Self>) {
        self.whole_diffs.insert(id);
        self.mark_fold_dirty(Fold::Tool(id), cx);
        self.sync_blocks(cx);
        cx.notify();
    }

    fn shows(&self, fold: Fold) -> bool {
        self.folds.is_open(&fold) || self.motion.contains_key(&fold)
    }

    // For the diffs a row shows that aren't there yet.
    fn make_diffs(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(block) = self.blocks.get(ix) else {
            return;
        };
        let missing: Vec<(ItemId, Diff)> = (self.open_diffs(block, self.items(cx)))
            .into_iter()
            .filter(|(id, _)| !self.diffs.contains_key(id))
            .map(|(id, call)| (id, tools::diff(call)))
            .collect();
        for (id, mut diff) in missing {
            let highlighting = diff.take_highlighting().map(|highlighting| {
                let highlights = cx.background_spawn(async move { highlighting.run() });
                cx.spawn(async move |this, cx| {
                    let highlights = highlights.await;
                    this.update(cx, |this, cx| {
                        if let Some(open) = this.diffs.get_mut(&id) {
                            open.diff.set_highlights(highlights);
                            cx.notify();
                        }
                    })
                    .ok();
                })
            });
            let open = OpenDiff {
                diff,
                _highlighting: highlighting,
            };
            self.diffs.insert(id, open);
        }
    }

    // The edits and writes whose diffs show in a block.
    fn open_diffs<'a>(&self, block: &Block, items: &'a [Item]) -> Vec<(ItemId, &'a ToolCall)> {
        let items = match block {
            Block::Item(ix) => items.get(*ix..*ix + 1),
            Block::Run { items: run, .. } => (items.get(run.clone()))
                .filter(|items| items.first().is_some_and(|i| self.shows(Fold::Run(i.id)))),
            _ => None,
        };
        (items.unwrap_or_default().iter())
            .filter_map(|item| match &item.kind {
                ItemKind::ToolCall(call)
                    if self.shows(Fold::Tool(item.id)) && tools::has_diff(item, call) =>
                {
                    Some((item.id, call))
                }
                _ => None,
            })
            .collect()
    }

    // Ends a fold's motion, unless a newer click started another.
    fn settle(&mut self, fold: Fold, motion: Motion, cx: &mut Context<Self>) {
        if self.motion.get(&fold) != Some(&motion) {
            return;
        }
        self.motion.remove(&fold);
        let mut heights = self.heights.borrow_mut();
        heights.remove(&Measured::Body(fold));
        if let Fold::Turn(_) = fold {
            heights.retain(|key, _| !matches!(key, Measured::Row(_)));
        }
        drop(heights);
        self.mark_fold_dirty(fold, cx);
        self.sync_blocks(cx);
        cx.notify();
    }

    // The row with what the turn changed has another height now.
    pub(crate) fn changes_resized(&self, turn: TurnId, cx: &mut Context<Self>) {
        self.remeasure_changes(turn);
        cx.notify();
    }

    fn remeasure_changes(&self, turn: TurnId) {
        self.remeasure(|block| matches!(block, Block::Changes { turn: of, .. } if *of == turn));
    }

    fn remeasure(&self, is_it: impl Fn(&Block) -> bool) {
        if let Some(row) = self.blocks.iter().rposition(is_it) {
            self.list.remeasure_items(row..row + 1);
        }
    }

    // Messages at the end of the timeline that the agent hasn't read, by the ID they have here:
    // steered ones, then those that wait for its turn to end.
    fn waiting_messages(&self) -> impl Iterator<Item = (usize, &Item)> {
        waiting_messages(&self.steering, &self.queue)
    }

    fn waiting_message(&self, id: usize) -> Option<&Item> {
        self.waiting_messages()
            .find_map(|(waiting, message)| (waiting == id).then_some(message))
    }

    // Whether the rows have the messages that wait now.
    fn shows_waiting(&self) -> bool {
        let shown = self.blocks.iter().filter_map(|block| match block {
            Block::Waiting { id, .. } => Some(*id),
            _ => None,
        });
        shown.eq(self.waiting_messages().map(|(id, _)| id))
    }

    fn mark_fold_dirty(&mut self, fold: Fold, cx: &App) {
        let mut items = self.items(cx).iter();
        let index = match fold {
            Fold::Item(id) | Fold::Tool(id) | Fold::More(id) | Fold::Run(id) => {
                items.position(|item| item.id == id)
            }
            Fold::Turn(turn) => items.position(|item| item.turn_id == Some(turn)),
            // Its row has no item of its own.
            Fold::Changes(turn) | Fold::File(turn, _) => return self.remeasure_changes(turn),
        };
        match (index, fold) {
            (Some(index), _) => self.mark_dirty(index),
            (None, Fold::Item(id)) => {
                let waiting = (self.waiting_messages()).find(|(_, message)| message.id == id);
                let waiting = waiting.map(|(id, _)| id);
                self.remeasure(|block| match block {
                    Block::Waiting { id, .. } => Some(*id) == waiting,
                    Block::Echo(_) => waiting.is_none(),
                    _ => false,
                });
            }
            _ => {}
        }
    }

    // The motion of the "Worked for" fold around block `ix`, for its rows.
    // Messages show with the fold closed too, so they don't move with it.
    fn worked_motion(&self, ix: usize, items: &[Item], cx: &App) -> Option<Motion> {
        if !self.motion.keys().any(|fold| matches!(fold, Fold::Turn(_))) {
            return None;
        }
        let block = self.blocks.get(ix)?;
        match block {
            Block::Worked { .. } => return None,
            Block::Item(item) if blocks::stays_in_view(&items[*item], &self.working(cx)) => {
                return None;
            }
            _ => {}
        }
        let range = block.items();
        let header = self.blocks[..ix]
            .iter()
            .rev()
            .find_map(|block| match block {
                Block::Worked { turn, items } => Some((*turn, items)),
                _ => None,
            })?;
        let (turn, items) = header;
        let inside = items.start <= range.start && range.end <= items.end;
        self.motion
            .get(&Fold::Turn(turn))
            .filter(|_| inside)
            .copied()
    }

    // The folder the thread runs in, on its host: its worktree, or its project's folder. Only
    // a worktree gets the thread in its root, so a project's threads share one otherwise. A
    // draft that continues a thread starts in that one's.
    pub fn files(&self, cx: &App) -> Option<(FileRoot, HostPath)> {
        let host = self.host_store.read(cx);
        let (project_id, thread) = match &self.mode {
            Mode::Draft(draft) => (draft.project_id?, self.source_thread(cx)),
            Mode::Thread(opened) => {
                let thread = host.thread(opened.thread_id)?;
                (thread.project_id, Some(thread))
            }
        };
        if let Some(thread) = thread
            && let Some(tree) = &thread.worktree
        {
            let root = FileRoot {
                project_id,
                thread_id: Some(thread.id),
            };
            return Some((root, tree.path.clone()));
        }
        let root = FileRoot {
            project_id,
            thread_id: None,
        };
        Some((root, host.project(project_id)?.root.clone()))
    }

    // For showing paths relative to it.
    pub(crate) fn open_file(&mut self, place: FilePlace, cx: &mut Context<Self>) {
        let FilePlace { path, line } = place;
        cx.emit(ThreadViewEvent::OpenFile { path, line });
    }

    pub(crate) fn open_link(&mut self, url: &str, cx: &mut Context<Self>) {
        let root = self.root(cx);
        if let Some(place) = root.and_then(|root| FilePlace::of_link(url, &root)) {
            self.open_file(place, cx);
        }
    }

    fn root(&self, cx: &App) -> Option<String> {
        self.files(cx).map(|(_, path)| path.to_string())
    }

    fn update_turn_status(&mut self, now: Instant, cx: &mut Context<Self>) {
        let running = self.active_turn(cx).map(|(turn, started_at)| {
            let items = self.items(cx);
            let mut live = (items.iter().rev())
                .take_while(|item| item.turn_id == Some(turn))
                .filter(|item| item.status == ItemStatus::InProgress)
                .peekable();
            let is_live = live.peek().is_some();
            let root = self.root(cx);
            // The rows above say it themselves, except a subagent's, which the bar is under.
            let doing = match self.subagent_call() {
                Some(_) => live.find_map(|item| tools::doing(item, root.as_deref())),
                None => (!live.any(|item| !matches!(item.kind, ItemKind::Reasoning { .. })))
                    .then(|| "Thinking".to_owned()),
            };
            let tail = (items.len(), items.last().map(|item| (item.id, item.status)));
            (started_at, tail, self.waiting(cx), is_live, doing)
        });
        // The host has the message, its turn hasn't started yet.
        let starting = (self.echo.as_ref())
            .filter(|_| self.echo_in_progress() && self.store().is_some())
            .map(|echo| echo.message.created_at);
        // A single task shows its time with the list closed too.
        let listed = match (self.store()).map_or(0, |store| store.read(cx).background().len()) {
            0 => false,
            count => count == 1 || self.background_open,
        };
        // Without a turn, only one that waits shows a time.
        let waits = self.goal_row(cx).is_some_and(
            |row| matches!(row, ShelfRow::Goal { pursuit, .. } if pursuit == Pursuit::Waiting),
        );
        let listed = listed || waits;
        if running.is_none() && starting.is_none() && !listed && self.working(cx).is_empty() {
            self.ticker = None;
        } else if self.ticker.is_none() {
            self.ticker = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            }));
        }
        let Some((since, tail, waiting, live, doing)) = running else {
            self.turn_status = starting.map(|since| TurnStatus {
                label: match self.session_open(cx) {
                    true => "Working".into(),
                    false => "Starting".into(),
                },
                since,
                waiting: false,
            });
            self.idle = None;
            return;
        };
        self.idle = match self.idle {
            _ if waiting || live => None,
            Some((at, since)) if at == tail => Some((at, since)),
            _ => Some((tail, now)),
        };
        let thinking = self.idle.is_some_and(|(_, since)| now - since >= IDLE);
        self.turn_status = Some(TurnStatus {
            label: match doing {
                Some(doing) => doing.into(),
                None if thinking => "Thinking".into(),
                None => "Working".into(),
            },
            since,
            waiting,
        });
    }

    fn hover_row(&mut self, block: Block, key: MessageKey, over: bool, cx: &mut Context<Self>) {
        let hovered = match over {
            true => Some((block, key)),
            false if self.hovered.as_ref().is_some_and(|(b, _)| *b == block) => None,
            false => return,
        };
        if self.hovered != hovered {
            self.hovered = hovered;
            cx.notify();
        }
    }

    // The message whose actions a row's hover shows: a user message's own, or for an answer's
    // messages and its footer, the answer's.
    fn message_key(&self, ix: usize, items: &[Item]) -> Option<MessageKey> {
        match self.blocks.get(ix)? {
            Block::Footer { turn, .. } => Some(MessageKey::Answer(*turn)),
            Block::Echo(_) => (self.echo.as_ref()).map(|echo| MessageKey::Message(echo.message.id)),
            Block::Waiting { id, .. } => {
                (self.waiting_message(*id)).map(|message| MessageKey::Message(message.id))
            }
            Block::Changes { turn, .. } => (self.blocks.get(ix + 1))
                .is_some_and(|next| matches!(next, Block::Footer { .. }))
                .then_some(MessageKey::Answer(*turn)),
            Block::Item(item_ix) => {
                let item = items.get(*item_ix)?;
                match item.kind {
                    ItemKind::UserMessage { .. } => Some(MessageKey::Message(item.id)),
                    ItemKind::AssistantMessage { .. } => {
                        match self.blocks[ix + 1..]
                            .iter()
                            .find(|b| !matches!(b, Block::Item(_) | Block::Changes { .. }))
                        {
                            Some(Block::Footer { turn, answer }) if answer.contains(item_ix) => {
                                Some(MessageKey::Answer(*turn))
                            }
                            _ => None,
                        }
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    pub(crate) fn mark_copied(&mut self, key: MessageKey, copied: bool, cx: &mut Context<Self>) {
        match copied {
            true => self.copied = Some(key),
            false if self.copied == Some(key) => self.copied = None,
            false => return,
        }
        cx.notify();
    }

    pub(crate) fn turn_running(&self, cx: &App) -> bool {
        self.store()
            .is_some_and(|store| store.read(cx).active_turn().is_some())
    }

    // A turn runs, or one was asked for and hasn't started yet; the host refuses an ordinary
    // message meanwhile.
    pub(crate) fn agent_working(&self, cx: &App) -> bool {
        let Some(thread_id) = self.thread_id() else {
            return false;
        };
        let status = (self.host_store.read(cx).thread(thread_id)).map(|thread| thread.status);
        self.turn_running(cx)
            || matches!(
                status,
                Some(ThreadStatus::Running | ThreadStatus::AwaitingApproval)
            )
    }

    // What's sent now follows `settings.follow_up` instead of going as the next message.
    fn follows_up(&self, cx: &App) -> bool {
        self.thread_id().is_some() && (!self.queue.is_empty() || self.agent_working(cx))
    }

    pub fn composer_text(&self, cx: &App) -> String {
        self.composer.read(cx).value().to_string()
    }

    // A message was sent, and the thread doesn't have it yet.
    pub(crate) fn on_its_way(&self) -> bool {
        self.sending || self.echo.is_some()
    }

    pub(crate) fn has_draft(&self, cx: &App) -> bool {
        !self.attachments.is_empty() || !self.composer.read(cx).value().trim().is_empty()
    }

    // Every attachment must be uploaded first; one that failed has to go before sending. While
    // the host is away the draft stays, but nothing goes. While the agent works it's sent as
    // `settings.follow_up` says.
    pub fn can_send(&self, cx: &App) -> bool {
        let connected = matches!(self.status.read(cx), ConnectionStatus::Connected { .. });
        let attachments_ready = (self.attachments.iter())
            .all(|pending| matches!(pending.state, PendingState::Ready(_)));
        connected
            && !self.sending
            && self.unconfirmed.is_none()
            && attachments_ready
            && !self.lacks_project()
            && self.has_draft(cx)
    }

    // The agent's guess at the next message, while the composer waits for one.
    fn suggestion<'a>(&self, cx: &'a App) -> Option<&'a Suggestion> {
        let Mode::Thread(opened) = &self.mode else {
            return None;
        };
        let store = opened.store.read(cx);
        let waiting = cx.settings().suggest_prompts
            && !store.is_loading()
            && self.dictation.is_none()
            && !self.sending
            && self.unconfirmed.is_none()
            && self.queue.is_empty()
            && self.attachments.is_empty()
            && self.composer.read(cx).value().is_empty()
            && !self.agent_working(cx)
            && self.shown_approval(cx).is_none();
        (store.suggestion())
            .filter(|suggestion| waiting && self.dismissed_suggestion != Some(suggestion.turn_id))
    }

    // Into the composer, to send or edit. Whether there was one.
    fn take_suggestion(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(text) = self
            .suggestion(cx)
            .map(|suggestion| suggestion.text.clone())
        else {
            return false;
        };
        (self.composer).update(cx, |input, cx| input.insert_text(&text, window, cx));
        true
    }

    fn accept_suggestion(
        &mut self,
        _: &AcceptSuggestion,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let composing = self.composer.focus_handle(cx).is_focused(window);
        if !composing || !self.take_suggestion(window, cx) {
            cx.propagate();
        }
    }

    fn dismiss_suggestion(&mut self, cx: &mut Context<Self>) {
        if let Some(turn_id) = self.suggestion(cx).map(|suggestion| suggestion.turn_id) {
            self.dismissed_suggestion = Some(turn_id);
            cx.notify();
        }
    }

    fn moment(&self, cx: &App) -> Moment {
        // On its way: what comes next isn't known yet.
        if self.sending {
            return self.moment;
        }
        if self.follows_up(cx) {
            return match cx.settings().follow_up {
                FollowUp::Steer if self.queue.is_empty() => Moment::Steer,
                FollowUp::Interrupt if self.agent_working(cx) => Moment::Interrupt,
                _ => Moment::Queue,
            };
        }
        let Some(store) = self.store() else {
            return match self.source(cx) {
                Some(_) => Moment::Reply,
                None => Moment::New,
            };
        };
        let store = store.read(cx);
        let stopped = (store.last_finished_turn())
            .is_some_and(|turn| store.interrupted_turns().contains(&turn));
        match stopped {
            true => Moment::Stopped,
            false => Moment::Reply,
        }
    }

    // Before the composer's shape is worked out, which depends on it.
    fn sync_placeholder(&mut self, cx: &mut Context<Self>) {
        let moment = self.moment(cx);
        if self.moment != moment {
            self.moment = moment;
            self.line_pick = self.line_pick.wrapping_add(1);
        }
        let prompting = match self.suggestion(cx) {
            _ if self.hears_nothing() => (NO_SOUND.into(), None),
            _ if self.held() > 0. => (KEEP_HOLDING.into(), None),
            _ if self.is_dictating() => (LISTENING.into(), None),
            Some(suggestion) => (
                suggestion.text.clone().into(),
                keymap::keys_for(&AcceptSuggestion, cx),
            ),
            None => {
                let line = (self.moment).line(self.line_pick, |sigil| self.opens_menu(sigil, cx));
                (line.into(), None)
            }
        };
        if self.prompting == prompting {
            return;
        }
        self.prompting = prompting.clone();
        self.composer.update(cx, |input, cx| {
            input.set_placeholder(prompting.0, cx);
            input.set_placeholder_hint(prompting.1, cx);
        });
    }

    // Takes the message out of the composer.
    fn take_outgoing(&mut self, cx: &mut Context<Self>) -> Outgoing {
        let outgoing = Outgoing {
            draft: self.composer.read(cx).snapshot(),
            attachments: std::mem::take(&mut self.attachments),
        };
        // The timeline shows the sent files from what the composer already has.
        for pending in &outgoing.attachments {
            if let (PendingState::Ready(attachment), Some(preview)) =
                (&pending.state, &pending.preview)
            {
                let stored = ImageRef::Stored(attachment.path.clone());
                (self.thumbnails).insert(stored, Thumbnail::Ready(preview.clone()));
            }
        }
        self.composer
            .update(cx, |composer, cx| composer.set_text("", cx));
        self.keep_draft(cx);
        self.error = None;
        self.list.set_follow_mode(FollowMode::Tail);
        outgoing
    }

    // While the agent works: queued for after its turn (commands always are), steered into the
    // turn, or put first in the queue and the turn stopped.
    pub(crate) fn send(&mut self, cx: &mut Context<Self>) {
        self.send_as(cx.settings().follow_up, cx);
    }

    pub(crate) fn send_as(&mut self, follow_up: FollowUp, cx: &mut Context<Self>) {
        if !self.can_send(cx) {
            return;
        }
        // As a message it would wait for the turn, which goes on until the goal is met.
        let has_goal = (self.store()).is_some_and(|store| store.read(cx).goal().is_some());
        if has_goal
            && self.attachments.is_empty()
            && commands::clears_goal(self.composer.read(cx).value().trim())
        {
            self.take_outgoing(cx);
            self.clear_goal(cx);
            cx.notify();
            return;
        }
        self.queue_held = false;
        let follow_up = self.follows_up(cx).then_some(follow_up);
        let outgoing = self.take_outgoing(cx);
        let steer = match follow_up {
            None => false,
            Some(FollowUp::Steer) if !outgoing.is_command() && self.queue.is_empty() => true,
            Some(FollowUp::Interrupt) => {
                let index = (self.queue.iter())
                    .take_while(|queued| queued.first)
                    .count();
                let id = self.next_queued();
                self.enqueue(index, id, outgoing, true, cx);
                self.list.set_follow_mode(FollowMode::Tail);
                if self.turn_running(cx) {
                    self.interrupt_turn(false, cx);
                }
                self.drain_queue(cx);
                cx.notify();
                return;
            }
            Some(_) => {
                let id = self.next_queued();
                self.enqueue(self.queue.len(), id, outgoing, false, cx);
                self.list.set_follow_mode(FollowMode::Tail);
                self.drain_queue(cx);
                cx.notify();
                return;
            }
        };
        let title = match &self.mode {
            Mode::Thread(opened) if !steer => self.auto_title(opened, &outgoing, cx),
            _ => None,
        };
        let worktree = self.draft_worktree(cx);
        // A thread that continues another starts with its title.
        let titled =
            (self.source_thread(cx)).is_some_and(|source| source.title != DEFAULT_THREAD_TITLE);
        let attempt = match &mut self.mode {
            Mode::Draft(current) => {
                let draft = Draft {
                    worktree,
                    harness: Self::draft_harness(current, self.host_store.read(cx), cx),
                    ..current.clone()
                };
                // Without a reply this thread may exist, so a message written anew gets another.
                current.thread_id = ThreadId::generate();
                self.prepared = None;
                Attempt {
                    thread_id: draft.thread_id,
                    message_id: ItemId::generate(),
                    title: (outgoing.auto_title(&draft.harness))
                        .filter(|_| !titled)
                        .map(|title| AutoTitle {
                            branch: draft.worktree.is_some(),
                            ..title
                        }),
                    draft: Some(draft),
                    outgoing,
                    steer: false,
                    queued: None,
                }
            }
            Mode::Thread(opened) => Attempt {
                thread_id: opened.thread_id,
                message_id: ItemId::generate(),
                title,
                draft: None,
                outgoing,
                steer,
                queued: None,
            },
        };
        self.try_send(attempt, cx);
    }

    // Has the agent started while the message is still being written: it takes seconds to come
    // up. Not for a worktree, which only exists once the thread does, nor for one that will copy
    // another thread's conversation as it starts.
    fn prepare(&mut self, cx: &mut Context<Self>) {
        let wanted = self.client.is_connected()
            && !self.sending
            && self.unconfirmed.is_none()
            && !self.lacks_project()
            && self.has_draft(cx)
            && !self.agent_working(cx);
        if !wanted {
            return;
        }
        if self.draft_worktree(cx).is_some() {
            return;
        }
        let host = self.host_store.read(cx);
        if let Mode::Draft(draft) = &self.mode
            && let Some(source) = self.source_thread(cx)
        {
            let harness = Self::draft_harness(draft, host, cx);
            let model = |config: &RunConfig| host.harness(&harness)?.fit(config).model;
            let copies = source.harness == harness && model(&source.config) == model(&draft.config);
            if copies || source.worktree.is_some() {
                return;
            }
        }
        let (thread_id, harness, config, project_id) = match &self.mode {
            Mode::Draft(draft) => (
                draft.thread_id,
                Self::draft_harness(draft, host, cx),
                draft.config.clone(),
                draft.project_id,
            ),
            Mode::Thread(opened) => {
                let Some(thread) = host.thread(opened.thread_id) else {
                    return;
                };
                let config = thread.config.clone();
                (thread.id, thread.harness.clone(), config, None)
            }
        };
        let suggest = cx.settings().suggest_prompts;
        let recent = self.prepared.as_ref().is_some_and(|prepared| {
            prepared.harness == harness
                && prepared.config == config
                && prepared.suggest == suggest
                && prepared.at.elapsed() < PREPARE_AGAIN
        });
        if recent {
            return;
        }
        let new = project_id.map(|project_id| NewSession {
            project_id,
            harness: harness.clone(),
            config: config.clone(),
        });
        self.prepared = Some(Prepared {
            harness,
            config,
            suggest,
            at: Instant::now(),
        });
        let prepared = (self.client).prepare_session(thread_id, new, suggest, cx);
        cx.spawn(async move |_, _| {
            // The message starts the agent itself then.
            if let Err(err) = prepared.await {
                tracing::debug!(%thread_id, "couldn't start the agent early: {err}");
            }
        })
        .detach();
    }

    fn next_queued(&mut self) -> usize {
        let id = self.next_queued;
        self.next_queued += 1;
        id
    }

    fn enqueue(&mut self, index: usize, id: usize, outgoing: Outgoing, first: bool, cx: &App) {
        let queued = Queued {
            id,
            message: self.arriving(&outgoing, cx),
            outgoing,
            first,
        };
        self.queue.insert(index, queued);
    }

    fn arriving(&mut self, outgoing: &Outgoing, cx: &App) -> Item {
        let message = outgoing.message(ItemId::generate());
        if !cx.reduce_motion() {
            self.arrivals.inserted([&message]);
        }
        message
    }

    // The first queued message goes once the agent is done and nothing else is on its way.
    fn drain_queue(&mut self, cx: &mut Context<Self>) {
        let Mode::Thread(opened) = &self.mode else {
            return;
        };
        if !self.steering.is_empty() {
            let items = opened.store.read(cx).items();
            let working = self.agent_working(cx);
            (self.steering).retain(|steering| {
                working && !items.iter().any(|item| item.id == steering.message_id)
            });
        }
        let idle = !self.queue_held
            && !opened.store.read(cx).is_loading()
            && self.client.is_connected()
            && !self.sending
            && self.unconfirmed.is_none()
            && !self.agent_working(cx);
        if self.queue.is_empty() || !idle {
            return;
        }
        let thread_id = opened.thread_id;
        let queued = self.queue.remove(0);
        let attempt = Attempt {
            thread_id,
            message_id: ItemId::generate(),
            draft: None,
            outgoing: queued.outgoing,
            title: None,
            steer: false,
            queued: Some(queued.id),
        };
        self.list.set_follow_mode(FollowMode::Tail);
        self.try_send(attempt, cx);
    }

    // How many messages wait for the agent's turn to end.
    pub fn queued(&self) -> usize {
        self.queue.len()
    }

    pub(crate) fn remove_queued(&mut self, id: usize, cx: &mut Context<Self>) {
        self.queue.retain(|queued| queued.id != id);
        self.queue_held = false;
        self.drain_queue(cx);
        cx.notify();
    }

    fn can_stop_for_message(&self, cx: &App) -> bool {
        let turn = (self.store()).and_then(|store| Some(store.read(cx).active_turn()?.turn_id));
        turn.is_some()
            && turn != self.stopped_for_message
            && !self.sending
            && self.unconfirmed.is_none()
    }

    // Stops the turn, so a queued message goes next. A steered one the agent already has, and
    // goes on with by itself.
    pub(crate) fn stop_and_send(&mut self, id: usize, cx: &mut Context<Self>) {
        if !self.can_stop_for_message(cx) {
            return;
        }
        if let Some(index) = self.queue.iter().position(|queued| queued.id == id) {
            let mut queued = self.queue.remove(index);
            queued.first = true;
            self.queue.insert(0, queued);
            self.queue_held = false;
        } else if !self.steering.iter().any(|steering| steering.id == id) {
            return;
        }
        self.stopped_for_message =
            (self.store()).and_then(|store| Some(store.read(cx).active_turn()?.turn_id));
        self.list.set_follow_mode(FollowMode::Tail);
        self.interrupt_turn(false, cx);
        cx.notify();
    }

    pub(crate) fn remove_message(&mut self, id: usize, cx: &mut Context<Self>) {
        match self.steering.iter().find(|steering| steering.id == id) {
            Some(steering) => self.withdraw_steered(steering.message_id, cx),
            None => self.remove_queued(id, cx),
        }
    }

    // If the agent has read it by then, it shows up in the timeline instead.
    fn withdraw_steered(&mut self, message_id: ItemId, cx: &mut Context<Self>) {
        let Some(thread_id) = self.thread_id() else {
            return;
        };
        let withdrawn = self.client.withdraw_message(thread_id, message_id, cx);
        cx.spawn(async move |this, cx| {
            let result = withdrawn.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(()) => (this.steering).retain(|steering| steering.message_id != message_id),
                    Err(err) => {
                        tracing::warn!(%thread_id, "couldn't take back a message: {err}");
                        this.error = Some(err.to_string().into());
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // Whether a message that interrupts goes at once. While a turn is still starting, or another
    // such message waits for one to end, it would only go after the next turn.
    pub(crate) fn can_interrupt(&self, cx: &App) -> bool {
        let settled = self.turn_running(cx) || !self.agent_working(cx);
        let waits = !self.queue_held && self.queue.iter().any(|queued| queued.first);
        settled && !waits && !self.on_its_way()
    }

    // Every message the agent would go on with after a stop: steered ones it hasn't read, and
    // those that interrupted it.
    pub(crate) fn withdraw_unread(&mut self, cx: &mut Context<Self>) {
        let Some(thread_id) = self.thread_id() else {
            return;
        };
        self.queue.retain(|queued| !queued.first);
        for steering in self.steering.iter().filter(|steering| steering.sent) {
            let message_id = steering.message_id;
            let withdrawn = self.client.withdraw_message(thread_id, message_id, cx);
            cx.spawn(async move |this, cx| {
                // It may have been read by now.
                if withdrawn.await.is_ok() {
                    this.update(cx, |this, cx| {
                        (this.steering).retain(|steering| steering.message_id != message_id);
                        cx.notify();
                    })
                    .ok();
                }
            })
            .detach();
        }
    }

    // Into the running turn now, instead of after it.
    pub(crate) fn steer_queued(&mut self, id: usize, cx: &mut Context<Self>) {
        let Some(thread_id) = self.thread_id() else {
            return;
        };
        if self.sending || self.unconfirmed.is_some() || !self.turn_running(cx) {
            return;
        }
        let Some(index) = self.queue.iter().position(|queued| queued.id == id) else {
            return;
        };
        let queued = self.queue.remove(index);
        let attempt = Attempt {
            thread_id,
            message_id: ItemId::generate(),
            draft: None,
            outgoing: queued.outgoing,
            title: None,
            steer: true,
            queued: Some(id),
        };
        // Already, so it stays in the timeline while it's on its way.
        self.steering.push(Steering {
            message_id: attempt.message_id,
            id,
            message: queued.message,
            sent: false,
        });
        self.list.set_follow_mode(FollowMode::Tail);
        self.try_send(attempt, cx);
    }

    // Of an open thread's context, if it's worth compacting.
    fn cache_expiry(&self, cx: &App) -> Option<Timestamp> {
        if self.subagent_call().is_some() {
            return None;
        }
        self.store()?.read(cx).context()?.costly_after()
    }

    // The thread sat until its context was no longer cached: offers to compact it before going on.
    fn compaction_offer(&mut self, cx: &mut Context<Self>) -> Option<ShelfRow> {
        let expiry = self.cache_expiry(cx).filter(|expiry| {
            cx.settings().idle_compact == IdleCompact::OnReturn
                && self.dismissed_compaction != Some(*expiry)
        });
        let Some(expiry) = expiry else {
            self.cache_timer = None;
            return None;
        };
        let left = expiry.0 - Timestamp::now().0;
        if left > 0 {
            if self.cache_timer.as_ref().map(|(at, _)| *at) != Some(expiry) {
                let timer = cx
                    .background_executor()
                    .timer(Duration::from_millis(left as u64));
                let task = cx.spawn(async move |this, cx| {
                    timer.await;
                    this.update(cx, |this, cx| {
                        this.cache_timer = None;
                        cx.notify();
                    })
                    .ok();
                });
                self.cache_timer = Some((expiry, task));
            }
            return None;
        }
        let store = self.store()?.read(cx);
        let tokens = context::tokens(store.context()?.used_tokens);
        let waiting = !store.is_loading()
            && self.client.is_connected()
            && !self.sending
            && self.unconfirmed.is_none()
            && self.queue.is_empty()
            && !self.agent_working(cx)
            && self.shown_approval(cx).is_none();
        waiting.then_some(ShelfRow::Compaction { expiry, tokens })
    }

    fn compaction_item(expiry: Timestamp, tokens: &str, cx: &mut Context<Self>) -> ShelfCard {
        let button = |id: &'static str, label: &'static str, variant| {
            Button::new(id)
                .debug_selector(move || id.into())
                .label(label)
                .size(ButtonSize::Small)
                .variant(variant)
        };
        let dismiss = button("idle-compact-dismiss", "Not now", ButtonVariant::Ghost).on_click(
            cx.listener(move |this, _, window, cx| {
                this.dismissed_compaction = Some(expiry);
                this.focus_composer(window, cx);
                cx.notify();
            }),
        );
        let about = Tooltip::new("Makes the messages after it cheaper").side(ui::Side::Top);
        let compact = button("idle-compact", "Compact", ButtonVariant::Accent)
            .on_click(cx.listener(|this, _, window, cx| {
                this.focus_composer(window, cx);
                this.compact(cx);
            }))
            .with_tooltip(about);
        ShelfCard::new(IconName::Clock, "Compact this idle thread?")
            .detail(format!("{tokens} tokens, no longer cached"))
            .action(dismiss)
            .action(compact)
    }

    // As its own message; what's typed stays in the composer.
    fn compact(&mut self, cx: &mut Context<Self>) {
        let Some(thread_id) = self.thread_id().filter(|_| !self.sending) else {
            return;
        };
        let attempt = Attempt {
            thread_id,
            message_id: ItemId::generate(),
            draft: None,
            outgoing: Outgoing {
                draft: ui::InputSnapshot::new("/compact", Vec::new()),
                attachments: Vec::new(),
            },
            title: None,
            steer: false,
            queued: None,
        };
        self.error = None;
        self.list.set_follow_mode(FollowMode::Tail);
        self.try_send(attempt, cx);
    }

    // What's on the shelf above the composer, from the top down.
    fn shelf_rows(&mut self, cx: &mut Context<Self>) -> Vec<(ShelfKey, ShelfRow)> {
        let card = match self.shown_approval(cx).is_some() {
            true => Some(ShelfRow::Approval),
            false => self.compaction_offer(cx),
        };
        let background =
            (self.store()).is_some_and(|store| !store.read(cx).background().is_empty());
        (self
            .source_row(cx)
            .map(|row| (ShelfKey::Source, row))
            .into_iter())
        .chain(self.usage_row(cx).map(|row| (ShelfKey::Usage, row)))
        .chain(self.goal_row(cx).map(|row| (ShelfKey::Goal, row)))
        .chain(background.then_some((ShelfKey::Background, ShelfRow::Background)))
        .chain(card.map(|row| (ShelfKey::Card, row)))
        .collect()
    }

    fn source_row(&self, cx: &App) -> Option<ShelfRow> {
        if !matches!(self.mode, Mode::Draft(_)) {
            return None;
        }
        self.source(cx)?;
        let title = match self.source_thread(cx) {
            Some(source) => source.title.clone(),
            None if self.host_store.read(cx).is_loaded() => "a deleted thread".to_owned(),
            None => "another thread".to_owned(),
        };
        Some(ShelfRow::Source {
            title,
            removable: self.can_move(),
        })
    }

    fn goal_row(&self, cx: &App) -> Option<ShelfRow> {
        let store = self.store()?.read(cx);
        let goal = store.goal()?.clone();
        let harness = store.sessions().last().map(|session| &session.harness);
        let background = !store.background().is_empty();
        let pursuit = Pursuit::of(self.agent_working(cx), background, harness);
        Some(ShelfRow::Goal { goal, pursuit })
    }

    // Only informs: messages can still be sent.
    fn usage_row(&self, cx: &App) -> Option<ShelfRow> {
        let (info, config) = self.harness_config(cx)?;
        let limit = usage_notice::limit(self.client.host_id(), &info, &config, cx)?;
        Some(ShelfRow::Usage {
            harness: info.id,
            limit,
        })
    }

    // What can be done with one that waits.
    fn waiting_look(&self, id: usize, cx: &App) -> Option<Waiting<'_>> {
        let message = self.waiting_message(id)?;
        let interrupt = self.can_stop_for_message(cx);
        let steering = self.steering.iter().find(|steering| steering.id == id);
        Some(match steering {
            Some(steering) => Waiting {
                id,
                message,
                steering: true,
                steer: false,
                interrupt: steering.sent && interrupt,
                remove: steering.sent,
                steer_keys: None,
                interrupt_keys: None,
            },
            None => {
                let command = (self.queue.iter())
                    .any(|queued| queued.id == id && queued.outgoing.is_command());
                let can_steer =
                    self.turn_running(cx) && !self.sending && self.unconfirmed.is_none();
                Waiting {
                    id,
                    message,
                    steering: false,
                    steer: can_steer && !command,
                    interrupt,
                    remove: true,
                    steer_keys: None,
                    interrupt_keys: None,
                }
            }
        })
    }

    // The messages the shortcuts act on: the first that can.
    fn next_to_steer(&self, cx: &App) -> Option<usize> {
        self.next_waiting(|look| look.steer, cx)
    }

    fn next_to_stop_for(&self, cx: &App) -> Option<usize> {
        self.next_waiting(|look| look.interrupt, cx)
    }

    fn next_waiting(&self, can: impl Fn(&Waiting) -> bool, cx: &App) -> Option<usize> {
        self.waiting_messages()
            .map(|(id, _)| id)
            .find(|id| self.waiting_look(*id, cx).is_some_and(|look| can(&look)))
    }

    fn on_steer_queued(&mut self, _: &SteerQueued, _: &mut Window, cx: &mut Context<Self>) {
        match self.next_to_steer(cx) {
            Some(id) => self.steer_queued(id, cx),
            None => cx.propagate(),
        }
    }

    fn on_stop_and_send_queued(
        &mut self,
        _: &StopAndSendQueued,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.next_to_stop_for(cx) {
            Some(id) => self.stop_and_send(id, cx),
            None => cx.propagate(),
        }
    }

    fn source_item(title: &str, removable: bool, cx: &mut Context<Self>) -> ShelfLine {
        ShelfLine::new("source", IconName::Transfer, "Continuing", title.to_owned()).when(
            removable,
            |line| {
                line.action(row_action(
                    "source-remove",
                    IconName::WindowClose,
                    Tooltip::new("Start without it"),
                    cx.listener(|this, _, window, cx| {
                        this.drop_source(cx);
                        this.focus_composer(window, cx);
                    }),
                ))
            },
        )
    }

    fn usage_item(
        &self,
        harness: HarnessId,
        limit: UsageLimit,
        cx: &mut Context<Self>,
    ) -> ShelfLine {
        let host = self.client.host_id();
        let hint = usage::usage_hint(&limit, Timestamp::now());
        let ring = usage::usage_ring(&limit);
        ShelfLine::with_mark("usage", ring, usage::usage_state(&limit))
            .verb(usage::usage_name(&limit))
            .when(!hint.is_empty(), |line| line.note(hint))
            .action(row_action(
                "usage-dismiss",
                IconName::WindowClose,
                Tooltip::new("Hide"),
                cx.listener(move |this, _, window, cx| {
                    usage_notice::dismiss(host, harness.clone(), &limit, cx);
                    this.focus_composer(window, cx);
                }),
            ))
    }

    pub(crate) fn toggle_goal(&mut self, cx: &mut Context<Self>) {
        self.goal_open = !self.goal_open;
        cx.notify();
    }

    pub(crate) fn clear_goal(&mut self, cx: &mut Context<Self>) {
        let Some(thread_id) = self.thread_id() else {
            return;
        };
        let cleared = self.client.clear_goal(thread_id, cx);
        cx.spawn(async move |this, cx| {
            if let Err(err) = cleared.await {
                this.update(cx, |this, cx| {
                    this.error = Some(format!("Couldn't clear the goal: {err}").into());
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    fn background_item(&mut self, window: &mut Window, cx: &mut Context<Self>) -> ShelfLine {
        let root = self.root(cx);
        let running = self.store().map_or_else(Vec::new, |store| {
            background::running(store.read(cx), root.as_deref())
        });
        // Once none are left the row itself leaves, with the list as it was.
        if !running.is_empty() {
            let animate = self.background_open && !self.background_tasks.is_empty();
            (self.background_tasks).sync(running, animate, window, cx);
        }
        let open = self.background_open && background::opens(&self.background_tasks);
        let shown = self.background_fold.step(open, window, cx);
        let elapsed = self.chat_layout.show_elapsed_time;
        background::item(&self.background_tasks, open, shown, elapsed, cx)
    }

    pub(crate) fn toggle_background(&mut self, cx: &mut Context<Self>) {
        self.background_open = !self.background_open;
        cx.notify();
    }

    pub(crate) fn stop_background(&mut self, call: ItemId, cx: &mut Context<Self>) {
        let Some(thread_id) = self.thread_id() else {
            return;
        };
        let stopped = self.client.stop_background(thread_id, call, cx);
        cx.spawn(async move |_, _| {
            if let Err(err) = stopped.await {
                tracing::warn!(%thread_id, "couldn't stop a background task: {err}");
            }
        })
        .detach();
    }

    fn auto_title(&self, opened: &Opened, outgoing: &Outgoing, cx: &App) -> Option<AutoTitle> {
        let first_message = !opened
            .store
            .read(cx)
            .items()
            .iter()
            .any(|item| matches!(item.kind, ItemKind::UserMessage { .. }));
        let thread = self.host_store.read(cx).thread(opened.thread_id)?;
        let untitled = thread.title == DEFAULT_THREAD_TITLE;
        (first_message && untitled)
            .then(|| outgoing.auto_title(&thread.harness))
            .flatten()
    }

    // Creates the draft's thread first if it may not exist yet. Every try sends the same IDs,
    // so the host can tell a retry from a new message.
    fn try_send(&mut self, mut attempt: Attempt, cx: &mut Context<Self>) {
        self.sending = true;
        // One steered in waits under the timeline until the agent takes it in.
        if !attempt.steer {
            self.show_echo(&attempt, cx);
        }
        cx.notify();
        if let Some(draft) = &attempt.draft
            && let Some(project_id) = draft.project_id
        {
            let settings = cx.settings();
            let source = self.source_thread(cx).map(|source| source.title.clone());
            let worktree = (draft.worktree.clone()).map(|base| WorktreeOptions {
                prefix: settings.branch_prefix(),
                name: (attempt.title.as_ref())
                    .map(|title| title.fallback.clone())
                    .or(source),
                base,
                copy: settings.worktree_files(),
            });
            let (harness, config) = (draft.harness.clone(), draft.config.clone());
            let created = match draft.from {
                Some(from) => (self.client).fork_thread(
                    attempt.thread_id,
                    from,
                    harness,
                    worktree,
                    config,
                    cx,
                ),
                None => (self.client).create_thread(
                    project_id,
                    harness,
                    Some(attempt.thread_id),
                    worktree,
                    config,
                    cx,
                ),
            };
            let client = self.client.clone();
            cx.spawn(async move |this, cx| {
                let result = created.await;
                let Some(this) = this.upgrade() else {
                    match result {
                        Ok(_) => send_unseen(client, attempt, cx).await,
                        Err(err) => tracing::warn!("couldn't create a closed tab's thread: {err}"),
                    }
                    return;
                };
                this.update(cx, |this, cx| match result {
                    Ok(thread) => {
                        if attempt.draft.take().is_some() && matches!(this.mode, Mode::Draft(_)) {
                            this.become_thread(project_id, thread.id, cx);
                        }
                        this.try_send(attempt, cx);
                    }
                    Err(err) => this.failed(err, attempt, cx),
                });
            })
            .detach();
            return;
        }
        // Its turn isn't running yet when the reply comes; the old guess mustn't come back.
        if let Some(store) = self.store() {
            let suggestion = store.read(cx).suggestion();
            self.dismissed_suggestion = suggestion.map(|suggestion| suggestion.turn_id);
            self.dismissed_compaction = self.cache_expiry(cx);
        }
        let content = attempt.outgoing.content();
        let sent = (self.client).send_message(
            attempt.thread_id,
            content,
            Some(attempt.message_id),
            attempt.steer,
            cx.settings().suggest_prompts,
            cx,
        );
        cx.spawn(async move |this, cx| {
            let result = sent.await;
            this.update(cx, |this, cx| match result {
                Ok(()) => this.sent(attempt, cx),
                Err(err) => this.failed(err, attempt, cx),
            })
            .ok();
        })
        .detach();
    }

    // Under the ID the thread will have it by, so it doesn't come in again once it's there.
    fn show_echo(&mut self, attempt: &Attempt, cx: &mut Context<Self>) {
        self.blocks_stale = true;
        // Another step or try of the same message.
        if (self.echo.as_ref()).is_some_and(|echo| echo.message.id == attempt.message_id) {
            return;
        }
        let message = attempt.outgoing.message(attempt.message_id);
        if !cx.reduce_motion() {
            self.arrivals.inserted([&message]);
        }
        let worktree = (attempt.draft.as_ref()).is_some_and(|draft| draft.worktree.is_some());
        self.echo = Some(Echo { message, worktree });
    }

    fn sync_echo(&mut self, cx: &App) {
        let Some((echo, store)) = self.echo.as_ref().zip(self.store()) else {
            return;
        };
        let items = store.read(cx).items();
        if items.iter().rev().any(|item| item.id == echo.message.id) {
            self.drop_echo();
        }
    }

    fn drop_echo(&mut self) {
        self.echo = None;
        self.blocks_stale = true;
    }

    fn become_thread(
        &mut self,
        project_id: ProjectId,
        thread_id: ThreadId,
        cx: &mut Context<Self>,
    ) {
        let Mode::Draft(Draft { id: draft, .. }) = self.mode else {
            return;
        };
        let opened = Self::open(&self.client, thread_id, None, cx);
        self.markdown.clear();
        self.diffs.clear();
        self.drop_draft(cx);
        self.mode = Mode::Thread(opened);
        // What was written since is the thread's.
        self.keep_draft(cx);
        self.reset = true;
        self.sync_blocks(cx);
        self.fresh = true;
        cx.emit(ThreadViewEvent::Created {
            draft,
            project: self.client.project_ref(project_id),
            thread: self.client.thread_ref(thread_id),
        });
        cx.notify();
    }

    fn sent(&mut self, attempt: Attempt, cx: &mut Context<Self>) {
        self.sending = false;
        if attempt.steer {
            let message_id = attempt.message_id;
            let known = (self.steering.iter_mut()).find(|s| s.message_id == message_id);
            if let Some(steering) = known {
                steering.sent = true;
            } else {
                let id = attempt.queued.unwrap_or_else(|| self.next_queued());
                let message = self.arriving(&attempt.outgoing, cx);
                self.steering.push(Steering {
                    message_id,
                    id,
                    message,
                    sent: true,
                });
            }
        } else {
            self.last_sent = Some((attempt.message_id, attempt.outgoing));
        }
        if let Some(title) = attempt.title {
            auto_title(self.client.clone(), attempt.thread_id, title, cx);
        }
        self.drain_queue(cx);
        cx.notify();
    }

    // Without a reply (the connection dropped, or it timed out) the message may or may not
    // have reached the host. It's kept, never resent on its own: it shows as sent once the
    // thread has it, and until then can be retried with the same IDs or taken back.
    fn failed(&mut self, err: ClientError, attempt: Attempt, cx: &mut Context<Self>) {
        self.sending = false;
        (self.steering).retain(|steering| steering.message_id != attempt.message_id);
        if matches!(err, ClientError::Disconnected | ClientError::Timeout) {
            tracing::info!(target = ?self.target(), "the message may not have been sent: {err}");
            self.unconfirmed = Some(attempt);
            self.blocks_stale = true;
            self.confirm_sent(cx);
            cx.notify();
            return;
        }
        self.drop_echo();
        // The agent started again before it got there (its status hadn't caught up): it waits
        // for this turn instead.
        let busy =
            matches!(&err, ClientError::Command(error) if error.code == ErrorCode::InvalidState);
        if let Some(id) = attempt.queued
            && !attempt.steer
            && busy
            && self.agent_working(cx)
        {
            self.enqueue(0, id, attempt.outgoing, true, cx);
            cx.notify();
            return;
        }
        tracing::warn!(target = ?self.target(), "couldn't send the message: {err}");
        // Kept first in the queue, which waits until the user does something about it.
        if let Some(id) = attempt.queued {
            self.error = Some(err.to_string().into());
            self.enqueue(0, id, attempt.outgoing, true, cx);
            self.queue_held = true;
            cx.notify();
            return;
        }
        self.error = Some(err.to_string().into());
        self.restore(attempt.outgoing, cx);
    }

    // Puts a message that didn't go back in the composer, unless something new was typed or
    // attached meanwhile.
    fn restore(&mut self, outgoing: Outgoing, cx: &mut Context<Self>) {
        self.composer.update(cx, |composer, cx| {
            if composer.value().is_empty() {
                composer.set_snapshot(outgoing.draft, cx);
            }
        });
        if self.attachments.is_empty() {
            self.attachments = outgoing.attachments;
        }
        self.keep_draft(cx);
        cx.notify();
    }

    // Watches for an unconfirmed message turning up on the host: first the draft's thread,
    // then the message in it.
    fn confirm_sent(&mut self, cx: &mut Context<Self>) {
        let Some(attempt) = &mut self.unconfirmed else {
            return;
        };
        if let Some(draft) = &attempt.draft
            && let Some(project_id) = draft.project_id
            && self.host_store.read(cx).thread(attempt.thread_id).is_some()
        {
            let thread_id = attempt.thread_id;
            attempt.draft = None;
            if matches!(self.mode, Mode::Draft(_)) {
                self.become_thread(project_id, thread_id, cx);
            }
        }
        let arrived = match (&self.mode, &self.unconfirmed) {
            (Mode::Thread(opened), Some(attempt)) => {
                attempt.draft.is_none()
                    && opened.thread_id == attempt.thread_id
                    && (opened.store.read(cx).items().iter()).any(|i| i.id == attempt.message_id)
            }
            _ => false,
        };
        if arrived && let Some(attempt) = self.unconfirmed.take() {
            self.sent(attempt, cx);
        }
    }

    fn retry(&mut self, cx: &mut Context<Self>) {
        if let Some(attempt) = self.unconfirmed.take() {
            self.try_send(attempt, cx);
        }
    }

    fn take_back(&mut self, cx: &mut Context<Self>) {
        if let Some(attempt) = self.unconfirmed.take() {
            self.drop_echo();
            self.restore(attempt.outgoing, cx);
        }
    }

    fn unconfirmed_notice(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        self.unconfirmed.as_ref()?;
        let connected = self.client.is_connected();
        let text = match connected {
            true => "Your message may not have been sent.",
            false => "Your message may not have been sent. Checking once reconnected…",
        };
        Some(
            notice(Color::Warning, Text::new(text), cx)
                .items_center()
                .child(
                    div()
                        .debug_selector(|| "unconfirmed-take-back".into())
                        .child(
                            Button::new("unconfirmed-take-back")
                                .label("Edit")
                                .size(ButtonSize::Small)
                                .variant(ButtonVariant::Ghost)
                                .on_click(cx.listener(|this, _, _, cx| this.take_back(cx))),
                        ),
                )
                .child(
                    div().debug_selector(|| "unconfirmed-retry".into()).child(
                        Button::new("unconfirmed-retry")
                            .label("Retry")
                            .size(ButtonSize::Small)
                            .disabled(!connected)
                            .on_click(cx.listener(|this, _, _, cx| this.retry(cx))),
                    ),
                ),
        )
    }

    fn pick_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let paths = match paths.await {
                Ok(Ok(Some(paths))) => paths,
                Ok(Err(err)) => {
                    tracing::error!("file picker failed: {err:#}");
                    return;
                }
                _ => return,
            };
            this.update_in(cx, |this, window, cx| this.attach_paths(paths, window, cx))
                .ok();
        })
        .detach();
    }

    // Pasted files attach; so does an image pasted without text (the input takes text).
    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else {
            return;
        };
        let mut paths = Vec::new();
        let mut image = None;
        for entry in item.into_entries() {
            match entry {
                ClipboardEntry::ExternalPaths(external) => paths.extend(external.0),
                ClipboardEntry::Image(pasted) if image.is_none() => image = Some(pasted),
                _ => {}
            }
        }
        if !paths.is_empty() {
            self.attach_paths(paths, window, cx);
        } else if let Some(image) = image {
            self.attach_image(image, window, cx);
        }
    }

    fn drop_files(&mut self, paths: &ExternalPaths, window: &mut Window, cx: &mut Context<Self>) {
        self.attach_paths(paths.paths().to_vec(), window, cx);
    }

    // A file too large to upload is mentioned by its path, if the agent is on this device.
    fn attach_paths(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let local = self.client.is_local();
        for path in paths {
            let name = (path.file_name())
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.to_string_lossy().into_owned());
            let id = self.add_pending(name.clone(), 0, None);
            let mention = path.to_string_lossy().into_owned();
            let read = cx.background_spawn(async move {
                let meta = std::fs::metadata(&path).map_err(|err| (err.to_string(), 0))?;
                if meta.is_dir() {
                    return Err((format!("{name} is a folder"), 0));
                }
                let size = meta.len();
                if attachments::too_large(size) {
                    return match local {
                        true => Ok(None),
                        false => Err((attachments::too_large_error(&name).to_string(), size)),
                    };
                }
                (std::fs::read(&path).map(Some))
                    .map_err(|err| (format!("couldn't read {name}: {err}"), size))
            });
            cx.spawn_in(window, async move |this, cx| {
                let read = read.await;
                this.update_in(cx, |this, window, cx| match read {
                    Ok(None) => {
                        // Unless it was removed meanwhile.
                        if this.attachments.iter().any(|p| p.id == id) {
                            this.remove_attachment(id, cx);
                            this.mention_path(&mention, false, None, window, cx);
                        }
                    }
                    Ok(Some(bytes)) => {
                        let preview = (this.attachments.iter().find(|p| p.id == id))
                            .and_then(|pending| attachments::preview(&pending.name, &bytes));
                        this.upload(id, Arc::new(bytes), preview, cx);
                    }
                    Err((error, size)) => {
                        if let Some(pending) = this.attachments.iter_mut().find(|p| p.id == id) {
                            pending.size = size;
                        }
                        this.attachment_failed(id, error.into(), cx);
                    }
                })
                .ok();
            })
            .detach();
        }
        self.focus_composer(window, cx);
    }

    fn attach_image(&mut self, image: Image, window: &mut Window, cx: &mut Context<Self>) {
        let pasted = (self.attachments.iter())
            .filter(|pending| pending.name.starts_with("Pasted image"))
            .count();
        let (bytes, format) = attachments::pasted_image(&image);
        let name = match pasted {
            0 => format!("Pasted image.{}", format.extension()),
            n => format!("Pasted image {}.{}", n + 1, format.extension()),
        };
        let preview = Arc::new(Image::from_bytes(format, bytes.clone()));
        let id = self.add_pending(name, bytes.len() as u64, Some(preview.clone()));
        self.upload(id, Arc::new(bytes), Some(preview), cx);
        self.focus_composer(window, cx);
    }

    fn add_pending(&mut self, name: String, size: u64, preview: Option<Arc<Image>>) -> usize {
        let id = self.next_attachment;
        self.next_attachment += 1;
        self.attachments.push(Pending {
            id,
            name: name.into(),
            size,
            preview,
            bytes: None,
            state: PendingState::Uploading,
        });
        id
    }

    fn upload(
        &mut self,
        id: usize,
        bytes: Arc<Vec<u8>>,
        preview: Option<Arc<Image>>,
        cx: &mut Context<Self>,
    ) {
        let Some(pending) = self.attachments.iter_mut().find(|p| p.id == id) else {
            return;
        };
        pending.size = bytes.len() as u64;
        pending.preview = preview;
        if attachments::too_large(pending.size) {
            let error = attachments::too_large_error(&pending.name);
            return self.attachment_failed(id, error, cx);
        }
        pending.bytes = Some(bytes.clone());
        let name = pending.name.to_string();
        self.keep_draft(cx);
        let host = self.client.host_id();
        let uploaded = (self.client).upload_attachment(name, bytes.as_ref().clone(), cx);
        cx.spawn(async move |this, cx| {
            let result = uploaded.await;
            this.update(cx, |this, cx| match result {
                // The draft moved meanwhile, and the file went along in another upload.
                _ if this.client.host_id() != host => {}
                Ok(attachment) => {
                    if let Some(pending) = this.attachments.iter_mut().find(|p| p.id == id) {
                        pending.state = PendingState::Ready(attachment);
                        this.keep_draft(cx);
                        cx.notify();
                    }
                }
                Err(err) => this.attachment_failed(id, err.to_string().into(), cx),
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn attachment_failed(&mut self, id: usize, error: SharedString, cx: &mut Context<Self>) {
        if let Some(pending) = self.attachments.iter_mut().find(|p| p.id == id) {
            tracing::warn!(name = %pending.name, "couldn't attach: {error}");
            pending.state = PendingState::Failed(error);
            cx.notify();
        }
    }

    pub(crate) fn remove_attachment(&mut self, id: usize, cx: &mut Context<Self>) {
        self.attachments.retain(|pending| pending.id != id);
        self.keep_draft(cx);
        cx.notify();
    }

    fn load_thumbnails(&mut self, ix: usize, cx: &mut Context<Self>) {
        let item = match self.blocks.get(ix) {
            Some(Block::Item(item_ix)) => self.items(cx).get(*item_ix),
            Some(Block::Echo(_)) => self.echo.as_ref().map(|echo| &echo.message),
            Some(Block::Waiting { id, .. }) => (waiting_messages(&self.steering, &self.queue))
                .find_map(|(waiting, message)| (waiting == *id).then_some(message)),
            _ => None,
        };
        let Some(item) = item else {
            return;
        };
        let images = match &item.kind {
            // Already parsed, which matters for one that's streaming in.
            ItemKind::AssistantMessage { text } => {
                let markdown = self.markdown.entry(item.id).or_default();
                markdown.set_source(text, item.status == ItemStatus::InProgress);
                linked_images(item.id, markdown.blocks())
            }
            _ => item_images(item),
        };
        for (image, _) in images {
            self.load_thumbnail(image, cx);
        }
    }

    fn load_thumbnail(&mut self, image: ImageRef, cx: &mut Context<Self>) {
        if self.thumbnails.contains_key(&image) {
            return;
        }
        let loading = match &image {
            ImageRef::Stored(path) => {
                let loading = self.client.attachment_image(path.clone(), cx);
                cx.spawn(async move |_, _| {
                    let image = loading.await?;
                    Ok(image.map(Thumbnail::Ready))
                })
            }
            ImageRef::Linked(_, url) => {
                let Some((root, _)) = self.files(cx) else {
                    return;
                };
                let loading = self.client.linked_image(root, url.to_string(), cx);
                cx.spawn(async move |_, _| Ok(loading.await?.map(Thumbnail::Linked)))
            }
        };
        self.keep_thumbnail(image, loading, cx);
    }

    fn keep_thumbnail(
        &mut self,
        image: ImageRef,
        loading: Task<Result<Option<Thumbnail>, client::ClientError>>,
        cx: &mut Context<Self>,
    ) {
        self.thumbnails.insert(image.clone(), Thumbnail::Loading);
        cx.spawn(async move |this, cx| {
            let loaded = loading.await;
            let thumbnail = match loaded {
                Ok(thumbnail) => thumbnail.unwrap_or(Thumbnail::Failed),
                Err(err) => {
                    tracing::warn!(?image, "couldn't load an attachment or image: {err}");
                    Thumbnail::Failed
                }
            };
            this.update(cx, |this, cx| {
                this.thumbnails.insert(image, thumbnail);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // After `load_thumbnails`, which parses the message.
    fn load_diagrams(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(Block::Item(item_ix)) = self.blocks.get(ix) else {
            return;
        };
        let Some(item) = self.items(cx).get(*item_ix) else {
            return;
        };
        if !matches!(item.kind, ItemKind::AssistantMessage { .. }) {
            return;
        }
        let Some(markdown) = self.markdown.get(&item.id) else {
            return;
        };
        for source in markdown.diagrams() {
            (self.diagrams.entry(source))
                .or_insert_with_key(|source| diagrams::load(source.clone(), cx));
        }
    }

    pub(crate) fn diagram_drawn(
        &mut self,
        source: &SharedString,
        diagram: Diagram,
        cx: &mut Context<Self>,
    ) {
        if let Some(loading) = self.diagrams.get_mut(source) {
            loading.diagram = Some(diagram);
            cx.notify();
        }
    }

    pub(crate) fn view_diagram(&mut self, source: &SharedString, cx: &mut Context<Self>) {
        let drawn = self.diagrams.get(source).and_then(|d| d.diagram.as_ref());
        if let Some(diagram) = drawn {
            let image = diagram.svg.clone();
            let name = "Diagram".into();
            self.open_viewer(vec![ViewerImage::Local { image, name }], 0, cx);
        }
    }

    // After `load_thumbnails`, which parses the message.
    fn load_link_previews(&mut self, ix: usize, cx: &mut Context<Self>) {
        if !cx.settings().link_previews || self.selection.has_selection() {
            return;
        }
        for url in self.previewed_links(ix, cx) {
            if self.link_previews.contains_key(&url) {
                continue;
            }
            let Some(loading) = link_preview::load(&url, cx) else {
                return;
            };
            if let Some(preview) = link_preview::loaded(&loading) {
                self.link_previews.insert(url, preview);
                continue;
            }
            self.link_previews
                .insert(url.clone(), LinkPreview::default());
            cx.spawn(async move |this, cx| {
                let preview = loading.await;
                this.update(cx, |this, cx| {
                    this.arrived_previews.push((url, preview));
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }

    // The links in a row's message, and the sites its web searches show the icons of.
    fn previewed_links(&self, ix: usize, cx: &App) -> Vec<SharedString> {
        let items = self.items(cx);
        let items = match self.blocks.get(ix) {
            Some(Block::Item(ix)) => items.get(*ix..*ix + 1),
            Some(Block::Run { items: run, .. }) => (items.get(run.clone()))
                .filter(|items| items.first().is_some_and(|i| self.shows(Fold::Run(i.id)))),
            _ => None,
        };
        (items.unwrap_or_default().iter())
            .flat_map(|item| match &item.kind {
                ItemKind::AssistantMessage { .. } => {
                    (self.markdown.get(&item.id)).map_or_else(Vec::new, Markdown::web_links)
                }
                ItemKind::ToolCall(call) => match tools::web_answer(call) {
                    Some(found) if self.shows(Fold::Tool(item.id)) => {
                        (found.pages.into_iter().map(|page| page.home.into())).collect()
                    }
                    Some(found) => timeline::shown_sites(&found.pages),
                    None => Vec::new(),
                },
                _ => Vec::new(),
            })
            .collect()
    }

    pub fn viewed_image(&self) -> Option<usize> {
        (self.viewer.as_ref())
            .filter(|viewer| viewer.open)
            .map(|viewer| viewer.index)
    }

    pub fn view_image(&mut self, path: HostPath, cx: &mut Context<Self>) {
        self.view(&ImageRef::Stored(path), cx);
    }

    // Among every image in the thread, sent or shown by the agent. Files its messages link to
    // are only in it once loaded: they may well be gone by now.
    pub(crate) fn view(&mut self, image: &ImageRef, cx: &mut Context<Self>) {
        let echo = self.echo.as_ref().map(|echo| &echo.message);
        let waiting = self.waiting_messages().map(|(_, message)| message);
        let shown: Vec<(ImageRef, SharedString)> = (self.items(cx).iter().chain(echo))
            .chain(waiting)
            .flat_map(item_images)
            .filter(|(image, _)| match (image, self.thumbnails.get(image)) {
                (ImageRef::Stored(_), thumbnail) => !matches!(thumbnail, Some(Thumbnail::Failed)),
                (ImageRef::Linked(..), thumbnail) => thumbnail.is_some_and(|t| t.image().is_some()),
            })
            .collect();
        let Some(index) = shown.iter().position(|(shown, _)| shown == image) else {
            return;
        };
        for (image, _) in &shown {
            self.load_thumbnail(image.clone(), cx);
        }
        let images = (shown.into_iter())
            .map(|(image, name)| ViewerImage::Remote { image, name })
            .collect();
        self.open_viewer(images, index, cx);
    }

    pub(crate) fn view_pending_image(&mut self, id: usize, cx: &mut Context<Self>) {
        let pending: Vec<(usize, ViewerImage)> = (self.attachments.iter())
            .filter(|pending| pending.kind() == AttachmentKind::Image)
            .filter_map(|pending| {
                let image = pending.preview.clone()?;
                let name = pending.name.clone();
                Some((pending.id, ViewerImage::Local { image, name }))
            })
            .collect();
        let Some(index) = pending.iter().position(|(pending, _)| *pending == id) else {
            return;
        };
        let images = pending.into_iter().map(|(_, image)| image).collect();
        self.open_viewer(images, index, cx);
    }

    fn open_viewer(&mut self, images: Vec<ViewerImage>, index: usize, cx: &mut Context<Self>) {
        self.viewer = Some(Viewer {
            images,
            index,
            open: true,
        });
        cx.notify();
    }

    fn viewer(&self, cx: &Context<Self>) -> Option<Lightbox> {
        let viewer = self.viewer.as_ref()?;
        let images = (viewer.images.iter())
            .map(|image| match image {
                ViewerImage::Remote { image, name } => LightboxImage {
                    image: (self.thumbnails.get(image))
                        .and_then(Thumbnail::image)
                        .cloned(),
                    name: name.clone(),
                },
                ViewerImage::Local { image, name } => LightboxImage {
                    image: Some(image.clone()),
                    name: name.clone(),
                },
            })
            .collect();
        let view = cx.entity().downgrade();
        let lightbox = Lightbox::new("image-viewer", images, viewer.index)
            .open(viewer.open)
            .on_change({
                let view = view.clone();
                move |index, _, cx| {
                    view.update(cx, |this, cx| {
                        if let Some(viewer) = &mut this.viewer {
                            viewer.index = index;
                            cx.notify();
                        }
                    })
                    .ok();
                }
            })
            .on_dismiss(move |_, cx| {
                view.update(cx, |this, cx| {
                    if let Some(viewer) = &mut this.viewer {
                        viewer.open = false;
                        cx.notify();
                    }
                })
                .ok();
            });
        Some(lightbox)
    }

    fn interrupt(&mut self, _: &Interrupt, window: &mut Window, cx: &mut Context<Self>) {
        if self.subagent_call().is_some() || !self.turn_running(cx) {
            cx.propagate();
            return;
        }
        self.stop_turn(window, cx);
    }

    // Before the agent has answered, the message comes back to the composer, unless another one
    // is written there or waits to go next.
    fn stop_turn(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let free = !self.has_draft(cx) && self.queue.is_empty() && self.steering.is_empty();
        if free && self.taking_back.is_none() {
            self.taking_back = self.unanswered(cx);
        }
        let take_back = free && self.taking_back.is_some();
        if take_back {
            self.focus_composer(window, cx);
        }
        self.interrupt_turn(take_back, cx);
    }

    // The running turn and its message, as it was written, if the agent hasn't answered yet.
    fn unanswered(&mut self, cx: &App) -> Option<(TurnId, Outgoing)> {
        let store = self.store()?.read(cx);
        let turn_id = store.active_turn()?.turn_id;
        let item = store.unanswered(turn_id)?;
        let outgoing = match self.last_sent.take() {
            Some((id, outgoing)) if id == item.id => outgoing,
            _ => {
                let ItemKind::UserMessage { content } = &item.kind else {
                    return None;
                };
                Outgoing::from_content(content, &mut self.next_attachment, &self.thumbnails)?
            }
        };
        Some((turn_id, outgoing))
    }

    // The message comes back once its turn is withdrawn. If the turn ended with it still there,
    // the agent answered in time, or the host is too old to withdraw it.
    fn sync_taken_back(&mut self, cx: &mut Context<Self>) {
        let Mode::Thread(opened) = &self.mode else {
            return;
        };
        let store = opened.store.read(cx);
        if store.is_loading() {
            return;
        }
        let answered = |id: ItemId| {
            let sent = store.items().iter().rev().find(|item| item.id == id);
            (sent.and_then(|item| item.turn_id)).is_some_and(|t| store.unanswered(t).is_none())
        };
        if (self.last_sent.as_ref()).is_some_and(|(id, _)| answered(*id)) {
            self.last_sent = None;
        }
        let Some((turn_id, _)) = self.taking_back else {
            return;
        };
        let kept = (store.items().iter().rev()).any(|item| item.turn_id == Some(turn_id));
        let running = (store.active_turn()).is_some_and(|turn| turn.turn_id == turn_id);
        if kept && running {
            return;
        }
        if let Some((_, outgoing)) = self.taking_back.take().filter(|_| !kept) {
            self.put_back(outgoing, cx);
        }
    }

    // Ahead of anything written meanwhile, whose pills then become their text.
    fn put_back(&mut self, outgoing: Outgoing, cx: &mut Context<Self>) {
        self.drop_echo();
        let written = self.composer.read(cx).value().trim().to_owned();
        self.composer.update(cx, |composer, cx| {
            if written.is_empty() {
                composer.set_snapshot(outgoing.draft, cx);
            } else {
                let text = format!("{}\n\n{written}", outgoing.draft.value().trim());
                composer.set_text(text.trim_start().to_owned(), cx);
            }
        });
        self.attachments.splice(0..0, outgoing.attachments);
        self.keep_draft(cx);
        cx.notify();
    }

    // `None` for a subagent's view, which has no composer.
    fn draft_key(&self) -> Option<DraftKey> {
        match &self.mode {
            Mode::Draft(draft) => Some(DraftKey::New(draft.id)),
            Mode::Thread(opened) if opened.subagent.is_none() => {
                let thread = self.client.thread_ref(opened.thread_id);
                Some(DraftKey::Thread(thread))
            }
            Mode::Thread(_) => None,
        }
    }

    // Call after anything that changes what the composer holds, or what a draft starts with.
    fn keep_draft(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.draft_key() else {
            return;
        };
        // Kept once it has a project to be listed under.
        if self.lacks_project() {
            return;
        }
        let project = self.project();
        let start = match &self.mode {
            Mode::Draft(draft) => project.map(|project| Start {
                project,
                harness: draft.harness.clone(),
                worktree: draft.worktree.clone(),
                config: draft.config.clone(),
                from: draft.from,
            }),
            Mode::Thread(_) => None,
        };
        let continues = start.as_ref().is_some_and(|start| start.from.is_some());
        let kept = (self.has_draft(cx) || continues).then(|| Kept {
            outgoing: Outgoing {
                draft: self.composer.read(cx).snapshot(),
                attachments: self.attachments.clone(),
            },
            start,
        });
        self.drafts
            .update(cx, |drafts, cx| drafts.set(key, kept, cx));
    }

    fn drop_draft(&mut self, cx: &mut Context<Self>) {
        if let Some(key) = self.draft_key() {
            self.drafts
                .update(cx, |drafts, cx| drafts.set(key, None, cx));
        }
    }

    pub fn clear_draft(&mut self, cx: &mut Context<Self>) {
        self.attachments.clear();
        (self.composer).update(cx, |composer, cx| composer.set_text("", cx));
        self.keep_draft(cx);
        cx.notify();
    }

    pub fn write_draft(&mut self, text: SharedString, cx: &mut Context<Self>) {
        (self.composer).update(cx, |composer, cx| composer.set_text(text, cx));
        self.keep_draft(cx);
        self.prepare(cx);
        cx.notify();
    }

    // Uploads end with the view that started them, so unfinished ones start over.
    pub fn load_draft(&mut self, cx: &mut Context<Self>) {
        let kept = (self.draft_key()).and_then(|key| self.drafts.read(cx).get(key));
        let Some(mut outgoing) = kept.map(|kept| kept.outgoing.clone()) else {
            return;
        };
        (outgoing.attachments).retain(|pending| {
            matches!(pending.state, PendingState::Ready(_)) || pending.bytes.is_some()
        });
        let mut unfinished = Vec::new();
        for pending in &mut outgoing.attachments {
            pending.id = self.next_attachment;
            self.next_attachment += 1;
            if !matches!(pending.state, PendingState::Ready(_))
                && let Some(bytes) = pending.bytes.clone()
            {
                pending.state = PendingState::Uploading;
                unfinished.push((pending.id, bytes, pending.preview.clone()));
            }
        }
        (self.composer).update(cx, |composer, cx| composer.set_snapshot(outgoing.draft, cx));
        self.attachments = outgoing.attachments;
        for (id, bytes, preview) in unfinished {
            self.upload(id, bytes, preview, cx);
        }
        self.load_previews(cx);
        cx.notify();
    }

    // Of attachments that come from disk, which only says where the host has them.
    fn load_previews(&mut self, cx: &mut Context<Self>) {
        for pending in &self.attachments {
            let PendingState::Ready(attachment) = &pending.state else {
                continue;
            };
            if pending.preview.is_some() || attachment.kind != AttachmentKind::Image {
                continue;
            }
            let id = pending.id;
            let loading = (self.client).attachment_image(attachment.path.clone(), cx);
            cx.spawn(async move |this, cx| {
                let preview = match loading.await {
                    Ok(preview) => preview,
                    Err(err) => {
                        tracing::warn!("couldn't load a draft's attachment: {err}");
                        return;
                    }
                };
                this.update(cx, |this, cx| {
                    if let Some(pending) = this.attachments.iter_mut().find(|p| p.id == id) {
                        pending.preview = preview;
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }
    }

    pub(crate) fn interrupt_turn(&mut self, take_back: bool, cx: &mut Context<Self>) {
        let Some(thread_id) = self.thread_id() else {
            return;
        };
        let interrupted = self.client.interrupt(thread_id, take_back, cx);
        cx.spawn(async move |_, _| {
            if let Err(err) = interrupted.await {
                tracing::warn!(%thread_id, "couldn't interrupt the turn: {err}");
            }
        })
        .detach();
    }

    pub(crate) fn answer(
        &mut self,
        thread_id: ThreadId,
        approval_id: ApprovalId,
        decision: ApprovalDecision,
        answers: Vec<Vec<String>>,
        cx: &mut Context<Self>,
    ) {
        self.send_answer(thread_id, approval_id, cx, |client, cx| {
            client.resolve_approval(thread_id, approval_id, decision, answers, cx)
        });
    }

    // Whether the secret being typed is also saved to the project.
    pub(crate) fn keep_secret(&mut self, cx: &mut Context<Self>) {
        let saved = (self.shown_approval(cx))
            .and_then(|shown| self.saved_secrets(shown.thread_id, cx))
            .map(|(_, saved)| saved);
        if let Some(form) = &mut self.secret {
            form.set_keep(saved.filter(|_| !form.keeps()));
            cx.notify();
        }
    }

    // The names a thread's project has.
    fn saved_secrets(&self, thread_id: ThreadId, cx: &App) -> Option<(ProjectId, Vec<String>)> {
        let host = self.host_store.read(cx);
        let project = host.project(host.thread(thread_id)?.project_id)?;
        Some((project.id, project.secrets.clone()))
    }

    pub(crate) fn submit_secret(&mut self, cx: &mut Context<Self>) {
        let Some((thread_id, form)) = (self.shown_approval(cx))
            .zip(self.secret.as_ref())
            .filter(|(shown, form)| shown.approval.id == form.approval_id)
            .map(|(shown, form)| (shown.thread_id, form))
        else {
            return;
        };
        let Some(secret) = form.value(cx) else {
            return;
        };
        let approval_id = form.approval_id;
        if !form.keeps() {
            self.send_answer(thread_id, approval_id, cx, |client, cx| {
                client.provide_secret(thread_id, approval_id, secret, cx)
            });
            return;
        }
        let Some((name, (project_id, _))) = form.name(cx).zip(self.saved_secrets(thread_id, cx))
        else {
            return;
        };
        self.send_answer(thread_id, approval_id, cx, |client, cx| {
            let client = client.clone();
            // A name that's taken says so on the card.
            let save = client.save_secret(project_id, name.clone(), secret, true, cx);
            cx.spawn(async move |cx| {
                save.await?;
                cx.update(|cx| client.provide_saved_secret(thread_id, approval_id, name, cx))
                    .await
            })
        });
    }

    fn send_answer(
        &mut self,
        thread_id: ThreadId,
        approval_id: ApprovalId,
        cx: &mut Context<Self>,
        send: impl FnOnce(&Client, &App) -> Task<Result<(), ClientError>>,
    ) {
        if !self.answering.insert(approval_id) {
            return;
        }
        self.error = None;
        let resolved = send(&self.client, cx);
        cx.spawn(async move |this, cx| {
            let result = resolved.await;
            this.update(cx, |this, cx| {
                if let Err(err) = result {
                    tracing::warn!(%thread_id, %approval_id, "couldn't answer the approval: {err}");
                    this.answering.remove(&approval_id);
                    this.error = Some(save_error(&err));
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    // Keeps a child open while it waits for the user, and only then.
    fn sync_children(&mut self, cx: &mut Context<Self>) {
        let Some(thread_id) = self.thread_id().filter(|_| self.subagent_call().is_none()) else {
            self.children.clear();
            return;
        };
        let waiting: Vec<ThreadId> = (self.host_store.read(cx).children(thread_id))
            .filter(|child| child.status == ThreadStatus::AwaitingApproval && !child.archived)
            .map(|child| child.id)
            .collect();
        self.children.retain(|id, _| waiting.contains(id));
        for id in waiting {
            if self.children.contains_key(&id) {
                continue;
            }
            let store = self.client.open_thread(id, cx);
            let _observing = cx.observe(&store, |this, _, cx| {
                this.prune_answering(cx);
                cx.notify();
            });
            self.children.insert(id, Child { store, _observing });
        }
    }

    // Answers stay marked until their approval is gone, here or in a child.
    fn prune_answering(&mut self, cx: &App) {
        let own = self.store().map(|store| store.read(cx).pending_approvals());
        let children =
            (self.children.values()).map(|child| child.store.read(cx).pending_approvals());
        let pending: HashSet<ApprovalId> = (own.into_iter().chain(children))
            .flat_map(|approvals| approvals.iter().map(|approval| approval.id))
            .collect();
        self.answering.retain(|id| pending.contains(id));
    }

    fn shown_approval(&self, cx: &App) -> Option<Shown> {
        // A subagent's are asked on its thread's card.
        let thread_id = self
            .thread_id()
            .filter(|_| self.subagent_call().is_none())?;
        if let Some(approval) = self.store()?.read(cx).pending_approvals().first() {
            return Some(Shown {
                thread_id,
                approval: approval.clone(),
                from: None,
            });
        }
        let host = self.host_store.read(cx);
        self.children.iter().find_map(|(id, child)| {
            let approval = child.store.read(cx).pending_approvals().first()?.clone();
            let from = host.thread(*id).map(|thread| thread.title.clone());
            Some(Shown {
                thread_id: *id,
                approval,
                from: Some(from.unwrap_or_else(|| "Another thread".into()).into()),
            })
        })
    }

    fn pending_count(&self, cx: &App) -> usize {
        let own = self
            .store()
            .map_or(0, |store| store.read(cx).pending_approvals().len());
        let children = (self.children.values())
            .map(|child| child.store.read(cx).pending_approvals().len())
            .sum::<usize>();
        own + children
    }

    // The card shows the first pending approval; the actions answer that one. Questions take
    // answers and a secret its value, so only denying (skipping) works on them.
    fn answer_shown(&mut self, decision: ApprovalDecision, cx: &mut Context<Self>) {
        let shown = self.shown_approval(cx).filter(|shown| {
            let approval = &shown.approval;
            match decision {
                ApprovalDecision::Deny => true,
                ApprovalDecision::AllowForSession => approval.can_allow_for_session(),
                _ => approval.questions.is_empty() && approval.secret.is_none(),
            }
        });
        match shown {
            Some(shown) => {
                self.answer(shown.thread_id, shown.approval.id, decision, Vec::new(), cx)
            }
            None => cx.propagate(),
        }
    }

    // The question form, if it's for the approval the card shows.
    fn shown_form(&mut self, cx: &App) -> Option<(ThreadId, &mut QuestionForm)> {
        let shown = self.shown_approval(cx)?;
        (self.questions.as_mut())
            .filter(|form| form.approval_id == shown.approval.id)
            .map(|form| (shown.thread_id, form))
    }

    pub(crate) fn pick_option(&mut self, option: usize, cx: &mut Context<Self>) {
        if let Some((_, form)) = self.shown_form(cx) {
            form.pick(option, cx);
            cx.notify();
        }
    }

    pub(crate) fn typed_answer(&mut self, question: usize, cx: &mut Context<Self>) {
        if let Some((_, form)) = self.shown_form(cx) {
            form.typed(question, cx);
            cx.notify();
        }
    }

    pub(crate) fn previous_question(&mut self, cx: &mut Context<Self>) {
        if let Some((_, form)) = self.shown_form(cx) {
            form.step(false);
            cx.notify();
        }
    }

    // On to the next question once this one has an answer; after the last, sends them all.
    pub(crate) fn next_question(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let Some((thread_id, form)) = self.shown_form(cx) else {
            return;
        };
        if !form.answered(cx) {
            return;
        }
        if !form.is_last() {
            form.step(true);
            cx.notify();
            return;
        }
        let (approval_id, answers) = (form.approval_id, form.answers(cx));
        self.answer(thread_id, approval_id, ApprovalDecision::Allow, answers, cx);
    }

    pub(crate) fn skip_questions(&mut self, cx: &mut Context<Self>) {
        if let Some((thread_id, form)) = self.shown_form(cx) {
            let approval_id = form.approval_id;
            self.answer(
                thread_id,
                approval_id,
                ApprovalDecision::Deny,
                Vec::new(),
                cx,
            );
        }
    }

    fn allow(&mut self, _: &AllowApproval, _: &mut Window, cx: &mut Context<Self>) {
        self.answer_shown(ApprovalDecision::Allow, cx);
    }

    fn allow_for_session(
        &mut self,
        _: &AllowApprovalForSession,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.answer_shown(ApprovalDecision::AllowForSession, cx);
    }

    fn deny(&mut self, _: &DenyApproval, _: &mut Window, cx: &mut Context<Self>) {
        self.answer_shown(ApprovalDecision::Deny, cx);
    }

    // Focus in its field would go with it, and the thread's shortcuts too.
    fn close_secret(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focused = (self.secret.take()).is_some_and(|form| form.is_focused(window, cx));
        if focused {
            cx.defer_in(window, |this, window, cx| this.focus_composer(window, cx));
        }
    }

    // While `leaving`, the card that was shown stays (answered, so its buttons are off) until
    // its motion ends.
    fn approval_card(
        &mut self,
        leaving: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<ShelfCard> {
        if self.thread_id().is_none() {
            self.questions = None;
            self.close_secret(window, cx);
            self.last_approval = None;
            return None;
        }
        let count = self.pending_count(cx);
        let ((shown, ask), busy) = match self.shown_approval(cx) {
            Some(shown) => {
                let busy = self.answering.contains(&shown.approval.id);
                let ask = self.ask(&shown, cx);
                self.last_approval = Some((shown.clone(), ask.clone()));
                ((shown, ask), busy)
            }
            None => match self.last_approval.clone().filter(|_| leaving) {
                Some(last) => (last, true),
                None => {
                    self.questions = None;
                    self.close_secret(window, cx);
                    self.last_approval = None;
                    return None;
                }
            },
        };
        if shown.approval.secret.is_some() {
            self.questions = None;
            if self.secret.as_ref().map(|form| form.approval_id) != Some(shown.approval.id) {
                self.close_secret(window, cx);
                self.secret = Some(SecretForm::new(&shown.approval, window, cx));
            }
            let form = self.secret.as_ref()?;
            return Some(form.card(shown, count, busy, window, cx));
        }
        let Shown {
            thread_id,
            approval,
            from,
        } = shown;
        self.close_secret(window, cx);
        if !approval.questions.is_empty() {
            if self.questions.as_ref().map(|form| form.approval_id) != Some(approval.id) {
                self.questions = Some(QuestionForm::new(&approval, window, cx));
            }
            let form = self.questions.as_ref()?;
            return Some(form.card(busy, cx));
        }
        self.questions = None;
        if approval.computer_use {
            return Some(self.apps_item(thread_id, approval.id, from, busy, cx));
        }
        let id = approval.id;
        let for_session = approval.can_allow_for_session();
        let button = |element_id: &'static str, label: SharedString, decision, variant| {
            Button::new(element_id)
                .debug_selector(move || element_id.into())
                .label(label)
                .size(ButtonSize::Small)
                .variant(variant)
                .disabled(busy)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.answer(thread_id, id, decision, Vec::new(), cx)
                }))
        };
        let muted = |text: String| Text::new(text).color(Color::Muted);
        // The last of them goes beside the buttons.
        let mut notes: Vec<AnyElement> = Vec::new();
        notes.extend(
            approval
                .detail
                .map(|detail| muted(detail).into_any_element()),
        );
        notes.extend(approval.reason.map(|reason| {
            div()
                .debug_selector(|| "approval-reason".into())
                .child(muted(reason))
                .into_any_element()
        }));
        notes.extend(from.map(|from| {
            muted(format!("From {from}"))
                .truncate(true)
                .into_any_element()
        }));
        let action = approval.action.as_ref();
        let facts = action.and_then(|action| action::facts(&action.details, window, cx));
        let warning = action.and_then(|action| action.warning.as_deref());
        let last = match warning {
            Some(warning) => Some(action::warning(warning).into_any_element()),
            None if facts.is_some() => None,
            None => notes.pop(),
        };
        let subject = ask.subject.map(|subject| {
            action::panel(cx)
                .id("approval-subject")
                .debug_selector(|| "approval-subject".into())
                .max_h(SUBJECT)
                .overflow_y_scroll()
                .font_family(MONOSPACE)
                .text_size(TextSize::Small.px())
                .line_height(px(19.))
                .text_color(cx.theme().colors.text)
                .child(subject)
        });
        let card = ShelfCard::new(ask.icon, ask.question)
            .when(count > 1, |card| card.note(format!("1 of {count}")))
            .children(subject)
            .children(notes)
            .children(facts)
            .when_some(last, ShelfCard::last)
            .action(button(
                "approval-deny",
                "Deny".into(),
                ApprovalDecision::Deny,
                ButtonVariant::Ghost,
            ))
            .when(for_session, |card| {
                card.action(button(
                    "approval-allow-session",
                    "Allow for session".into(),
                    ApprovalDecision::AllowForSession,
                    ButtonVariant::Ghost,
                ))
            })
            .action(button(
                "approval-allow",
                (approval.action).map_or_else(|| "Allow".into(), |action| action.label.into()),
                ApprovalDecision::Allow,
                ButtonVariant::Accent,
            ));
        Some(card)
    }

    fn ask(&self, shown: &Shown, cx: &App) -> Ask {
        let store = match self.children.get(&shown.thread_id) {
            Some(child) => Some(&child.store),
            None => self.store(),
        };
        let call = (shown.approval.item_id.zip(store))
            .and_then(|(id, store)| store.read(cx).tool_call(id));
        Ask::new(&shown.approval, call, self.root(cx).as_deref())
    }

    // Whether an agent may use the device's apps.
    fn apps_item(
        &self,
        thread_id: ThreadId,
        id: ApprovalId,
        from: Option<SharedString>,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> ShelfCard {
        let host = self.host_store.read(cx);
        let agent = match host.thread(thread_id).map(|thread| &thread.harness) {
            Some(id) if *id == HarnessId::CLAUDE_CODE => "Claude".to_owned(),
            Some(id) => (host.harness(id)).map_or_else(|| id.to_string(), |h| h.name.clone()),
            None => "this agent".to_owned(),
        };
        let button = |name: &'static str, label: &'static str, decision, variant| {
            Button::new(name)
                .debug_selector(move || name.into())
                .label(label)
                .size(ButtonSize::Small)
                .variant(variant)
                .disabled(busy)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.answer(thread_id, id, decision, Vec::new(), cx);
                    this.focus_composer(window, cx);
                }))
        };
        let pointer = Icon::new(IconName::Pointer)
            .icon_size(IconSize::Small)
            .when(!cx.reduce_motion(), |icon| {
                let click = Transformation::scale(size(0.84, 0.84));
                icon.timed_transform(
                    (TimedTransformation::new(CLICKS).to(click)).with_easing(Easing::Heartbeat),
                )
            });
        let about = Tooltip::new("Works in them with its own cursor")
            .meta("To type, it waits until you pause")
            .side(ui::Side::Top);
        let last = from.map_or_else(
            || "Sees all open windows. Esc twice stops it".into(),
            |from| SharedString::from(format!("From {from}")),
        );
        ShelfCard::with_mark(pointer, format!("Let {agent} use your apps?"))
            .last(Text::new(last).color(Color::Muted))
            .action(button(
                "apps-deny",
                "Not now",
                ApprovalDecision::Deny,
                ButtonVariant::Ghost,
            ))
            .action(
                button(
                    "apps-allow",
                    "Allow",
                    ApprovalDecision::Allow,
                    ButtonVariant::Accent,
                )
                .with_tooltip(about),
            )
    }

    fn open_menu(&mut self, trigger: char, at: usize, cx: &mut Context<Self>) {
        match trigger {
            '@' => {
                let files = (self.files(cx)).map(|(root, _)| (self.client.clone(), root));
                let secrets = (files.as_ref())
                    .and_then(|(_, root)| self.host_store.read(cx).project(root.project_id))
                    .map(|project| project.secrets.clone())
                    .unwrap_or_default();
                (self.menu).update(cx, |menu, cx| menu.open_mentions(at, files, secrets, cx));
            }
            '/' => {
                let commands = self.slash_commands(cx);
                if !commands.is_empty() {
                    (self.menu).update(cx, |menu, cx| menu.open_commands(at, commands, cx));
                }
            }
            '$' => {
                if let Some(skills) = self.list_skills(cx) {
                    (self.menu).update(cx, |menu, cx| menu.open_skills(at, skills, cx));
                }
            }
            _ => {}
        }
    }

    // Whether `open_menu` has something to show for it.
    fn opens_menu(&self, trigger: char, cx: &App) -> bool {
        match trigger {
            '@' => self.files(cx).is_some(),
            '/' => !self.slash_commands(cx).is_empty(),
            '$' => {
                let host = self.host_store.read(cx);
                (self.harness_id(cx))
                    .and_then(|harness| host.harness(&harness))
                    .is_some_and(|harness| harness.skills)
            }
            _ => false,
        }
    }

    fn harness_id(&self, cx: &App) -> Option<HarnessId> {
        let host = self.host_store.read(cx);
        match &self.mode {
            Mode::Draft(draft) => Some(Self::draft_harness(draft, host, cx)),
            Mode::Thread(opened) => {
                (host.thread(opened.thread_id)).map(|thread| thread.harness.clone())
            }
        }
    }

    fn slash_commands(&self, cx: &App) -> Vec<SlashCommand> {
        (self.harness_id(cx)).map_or_else(Vec::new, |harness| {
            commands::commands(&harness, !self.blocks.is_empty())
        })
    }

    // `None` while the harness is unknown or has no skills.
    fn list_skills(&self, cx: &App) -> Option<Task<Result<Vec<Skill>, ClientError>>> {
        let host = self.host_store.read(cx);
        let (harness, project_id) = match &self.mode {
            Mode::Draft(draft) => (Self::draft_harness(draft, host, cx), draft.project_id?),
            Mode::Thread(opened) => {
                let thread = host.thread(opened.thread_id)?;
                (thread.harness.clone(), thread.project_id)
            }
        };
        if !host.harness(&harness)?.skills {
            return None;
        }
        Some(self.client.list_skills(harness, project_id, cx))
    }

    // The harness and the config as picked (unfitted); `None` until the harness is known, and
    // for a subagent, which has no say in them.
    fn harness_config(&self, cx: &App) -> Option<(HarnessInfo, RunConfig)> {
        if self.subagent_call().is_some() {
            return None;
        }
        let host = self.host_store.read(cx);
        let (harness, config) = match &self.mode {
            Mode::Draft(draft) => (Self::draft_harness(draft, host, cx), &draft.config),
            Mode::Thread(opened) => {
                let thread = host.thread(opened.thread_id)?;
                (thread.harness.clone(), &thread.config)
            }
        };
        let mut harness = host.harness(&harness)?.clone();
        // A local model's server is down and was since Kune started. Without a model there would
        // be no picker, so no way to another one either.
        if harness.models.is_empty()
            && harness.id.is_claude_endpoint()
            && let Some(id) = &config.model
        {
            harness.models.push(ModelInfo {
                id: id.clone(),
                label: id.trim_end_matches(":latest").to_owned(),
                description: None,
                efforts: Vec::new(),
                fast_mode: false,
                default_effort: None,
            });
        }
        Some((harness, config.clone()))
    }

    fn access_trigger(&self, radius: Pixels, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (harness, config) = self.harness_config(cx)?;
        let current = harness.fit(&config).access?;
        let next = access::next(&access::levels(&harness), current);
        let keys = keymap::keys_for(&CycleAccess, cx);
        let on_click = cx.listener(|this, _, _, cx| {
            this.cycle_access(cx);
        });
        let trigger = access::trigger(current, next, radius, keys, on_click, cx);
        Some(trigger.into_any_element())
    }

    // Goes to the harness's next access level and makes it the default for new threads.
    // `false` if there's no other level to go to.
    pub fn cycle_access(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((harness, config)) = self.harness_config(cx) else {
            return false;
        };
        let next = (harness.fit(&config).access)
            .and_then(|current| access::next(&access::levels(&harness), current));
        let Some(next) = next else {
            return false;
        };
        cx.update_settings(|settings| settings.default_access = Some(next.as_str().to_owned()));
        self.set_config(
            RunConfig {
                access: Some(next),
                ..config
            },
            cx,
        );
        true
    }

    fn on_cycle_access(&mut self, _: &CycleAccess, _: &mut Window, cx: &mut Context<Self>) {
        if !self.cycle_access(cx) {
            cx.propagate();
        }
    }

    fn model_picker(&self, radius: Pixels, cx: &mut Context<Self>) -> Option<ModelPicker> {
        let (harness, config) = self.harness_config(cx)?;
        let id = harness.id.clone();
        let client = self.client.clone();
        let picker = ModelPicker::new("composer-model", harness, &config)
            .radius(radius)
            .slim(true)
            // Local models come and go with their server, unlike the others.
            .on_open(move |cx| {
                if !cx.settings().harness_enabled(HarnessId::OLLAMA.as_str()) {
                    return;
                }
                (client.refresh_harnesses(Some(HarnessId::OLLAMA), cx)).detach_and_log_err(cx)
            })
            .on_change(cx.listener(move |this, config: &RunConfig, _, cx| {
                this.pick_model(id.clone(), config.clone(), cx)
            }));
        let settings = cx.settings();
        let harnesses = (self.host_store.read(cx).harnesses().iter())
            .filter(|harness| harness.available && settings.harness_enabled(harness.id.as_str()))
            .cloned()
            .collect();
        let on_switch = cx.listener(|this, (harness, config): &(HarnessId, RunConfig), _, cx| {
            this.pick_model(harness.clone(), config.clone(), cx);
        });
        Some(
            picker.switchable(harnesses, move |harness, config, window, cx| {
                on_switch(&(harness.clone(), config.clone()), window, cx)
            }),
        )
    }

    // The draft's harness while the host has it installed and it's on, else Claude Code, else
    // any that is; so a default harness that went missing or was turned off doesn't leave the
    // draft without a picker.
    fn draft_harness(draft: &Draft, host: &HostStore, cx: &App) -> HarnessId {
        let settings = cx.settings();
        let usable = |harness: &HarnessInfo| {
            harness.available && settings.harness_enabled(harness.id.as_str())
        };
        let installed = |id: &HarnessId| host.harness(id).is_some_and(usable);
        if installed(&draft.harness) {
            return draft.harness.clone();
        }
        if installed(&HarnessId::CLAUDE_CODE) {
            return HarnessId::CLAUDE_CODE;
        }
        (host.harnesses().iter())
            .find(|harness| usable(harness))
            .map_or_else(|| draft.harness.clone(), |harness| harness.id.clone())
    }

    // Makes the config's model, effort and fast mode the harness's defaults for new threads. A
    // draft also takes the harness and makes it the default one, even when it only stood in for
    // a missing one: new drafts look their model up by the default harness. A thread's next
    // message goes to the model, along with what it missed.
    pub fn pick_model(&mut self, harness: HarnessId, config: RunConfig, cx: &mut Context<Self>) {
        let id = harness.to_string();
        let defaults = ModelDefaults {
            model: config.model.clone(),
            effort: config.effort.map(|effort| effort.as_str().to_owned()),
            fast_mode: config.fast_mode,
        };
        let draft = match &mut self.mode {
            Mode::Draft(draft) => {
                draft.harness = harness.clone();
                true
            }
            Mode::Thread(_) => false,
        };
        cx.update_settings(|settings| {
            if draft {
                settings.default_harness = id.clone();
            }
            settings.default_models.insert(id, defaults);
        });
        self.configure(Some(harness), config, cx);
    }

    fn set_config(&mut self, config: RunConfig, cx: &mut Context<Self>) {
        self.configure(None, config, cx);
    }

    fn configure(&mut self, harness: Option<HarnessId>, config: RunConfig, cx: &mut Context<Self>) {
        let thread_id = match &mut self.mode {
            Mode::Draft(draft) => {
                draft.config = config;
                self.keep_draft(cx);
                self.prepare(cx);
                cx.notify();
                return;
            }
            Mode::Thread(opened) => opened.thread_id,
        };
        let current = self.host_store.read(cx).thread(thread_id);
        let other = harness.filter(|id| current.is_some_and(|thread| thread.harness != *id));
        let set = match other {
            Some(harness) => (self.client).set_thread_harness(thread_id, harness, config, cx),
            None => self.client.set_thread_config(thread_id, config, cx),
        };
        cx.spawn(async move |this, cx| {
            let result = set.await;
            this.update(cx, |this, cx| match result {
                Ok(_) => this.prepare(cx),
                Err(err) => {
                    tracing::warn!(%thread_id, "couldn't change the thread's config: {err}");
                    this.error = Some(err.to_string().into());
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn session_open(&self, cx: &App) -> bool {
        self.store().is_some_and(|store| {
            (store.read(cx).sessions().iter()).any(|session| session.ended_at.is_none())
        })
    }

    fn stop_session(&mut self, _: &StopSession, _: &mut Window, cx: &mut Context<Self>) {
        let stoppable = self.subagent_call().is_none() && self.session_open(cx);
        let Some(thread_id) = self.thread_id().filter(|_| stoppable) else {
            cx.propagate();
            return;
        };
        let stopped = self.client.stop_thread(thread_id, cx);
        cx.spawn(async move |_, _| {
            if let Err(err) = stopped.await {
                tracing::warn!(%thread_id, "couldn't stop the session: {err}");
            }
        })
        .detach();
    }

    fn loading(&self, cx: &App) -> bool {
        // A new thread has nothing before the message on its way.
        let shows_echo = self.echo.is_some() && (self.fresh || self.store().is_none());
        !shows_echo && self.store().is_none_or(|store| store.read(cx).is_loading())
    }

    fn starting(&self, cx: &App) -> bool {
        if self.echo.is_some() {
            return false;
        }
        match &self.mode {
            Mode::Draft(_) => true,
            Mode::Thread(opened) if opened.subagent.is_some() => false,
            Mode::Thread(opened) => {
                let store = opened.store.read(cx);
                store.items().is_empty() && (self.fresh || !store.is_loading())
            }
        }
    }

    // A block's text as the selection takes it, for copying across blocks the list hasn't
    // drawn.
    fn row_text(&self, row: usize, cx: &App) -> Option<RowContent> {
        let block = self.blocks.get(row)?;
        if let Block::Changes { turn, .. } = block {
            let text = self.changes.text(*turn, |fold| self.shows(fold))?;
            return Some(RowContent::Text(text));
        }
        let items = self.items(cx);
        let diffs: Vec<String> = (self.open_diffs(block, items).into_iter())
            .map(|(id, call)| {
                let max = (!self.whole_diffs.contains(&id)).then_some(timeline::MAX_LINES);
                match self.diffs.get(&id) {
                    Some(open) => open.diff.text(max),
                    None => tools::diff(call).text(max),
                }
            })
            .collect();
        if !diffs.is_empty() {
            return Some(RowContent::Text(diffs.join("\n")));
        }
        let item = match block {
            Block::Item(ix) => items.get(*ix)?,
            Block::Echo(_) => &self.echo.as_ref()?.message,
            Block::Waiting { id, .. } => self.waiting_message(*id)?,
            Block::Run { items: run, .. } => {
                let texts: Vec<_> = (items.get(run.clone())?.iter())
                    .filter_map(|item| self.markdown_text(item))
                    .collect();
                return (!texts.is_empty()).then(|| RowContent::Text(texts.join("\n")));
            }
            _ => return None,
        };
        if let ItemKind::UserMessage { content } = &item.kind {
            return Some(RowContent::Text(timeline::user_text(content)));
        }
        let text = self.markdown_text(item)?;
        let previews =
            matches!(item.kind, ItemKind::AssistantMessage { .. }) && cx.settings().link_previews;
        let find = |url: &str| self.link_previews.get(url).filter(|_| previews).cloned();
        Some(match self.markdown.get(&item.id) {
            Some(markdown) => markdown::row_content(markdown, &find, cx),
            None => markdown::row_content(&Markdown::new(&text, false), &find, cx),
        })
    }

    // What an item shows as markdown: a message, an open thought, or in an open call the answer
    // another thread gave (`wait_thread`) or a web search's summary.
    fn markdown_text<'a>(&self, item: &'a Item) -> Option<std::borrow::Cow<'a, str>> {
        match &item.kind {
            ItemKind::AssistantMessage { text } => Some(text.into()),
            ItemKind::Reasoning { text } if self.shows(Fold::Item(item.id)) => Some(text.into()),
            ItemKind::ToolCall(call) if self.shows(Fold::Tool(item.id)) => {
                let text = match tools::waited(call) {
                    Some(waited) => waited.answer,
                    None => tools::web_answer(call)?.summary,
                };
                text.map(Into::into)
            }
            _ => None,
        }
    }

    fn render_row(&mut self, ix: usize, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.selection.row(ix);
        self.load_thumbnails(ix, cx);
        self.load_diagrams(ix, cx);
        self.load_link_previews(ix, cx);
        self.load_code_files(ix, cx);
        self.make_diffs(ix, cx);
        let root = self.root(cx);
        let store = self.store().map(|store| store.read(cx));
        let subagents = store.map_or(&[][..], |store| store.subagents());
        let branch = self.worktree_branch(cx);
        let items = self.items(cx);
        let Some(block) = self.blocks.get(ix).filter(|b| b.items().end <= items.len()) else {
            return div().into_any_element();
        };
        let host = self.host_store.read(cx);
        let session = (items.get(block.items().start).zip(store))
            .and_then(|(item, store)| {
                (store.sessions().iter()).find(|session| session.id == item.session_id)
            })
            .map(|session| &session.harness);
        let harness = session.or_else(|| Some(&host.thread(self.thread_id()?)?.harness));
        let source = self.source_thread(cx).map(|source| source.title.as_str());
        let continues = self.subagent_call().is_none();
        let parsed = match block {
            Block::Item(item_ix) => *item_ix..item_ix + 1,
            Block::Run { items, .. } => items.clone(),
            _ => 0..0,
        };
        let mut shows_markdown = false;
        for item in &items[parsed] {
            if let Some(text) = self.markdown_text(item) {
                let markdown = self.markdown.entry(item.id).or_default();
                markdown.set_source(&text, item.status == ItemStatus::InProgress);
                shows_markdown = true;
                for (lang, code) in markdown.unloaded() {
                    if self.languages.insert(lang.clone()) {
                        load_language(lang.clone(), code.clone(), cx);
                    }
                }
            }
        }
        let markdown = match block {
            Block::Item(item_ix) if shows_markdown => self.markdown.get(&items[*item_ix].id),
            _ => None,
        };
        let awaiting: HashSet<ItemId> = (store.into_iter())
            .flat_map(|store| store.pending_approvals())
            .filter_map(|approval| approval.item_id)
            .collect();
        let now = Instant::now();
        let echo = self.echo.as_ref().map(|echo| &echo.message);
        let waiting = match block {
            Block::Waiting { id, .. } => self.waiting_look(*id, cx).map(|look| Waiting {
                steer_keys: (self.next_to_steer(cx) == Some(*id))
                    .then(|| keymap::keys_for(&SteerQueued, cx))
                    .flatten(),
                interrupt_keys: (self.next_to_stop_for(cx) == Some(*id))
                    .then(|| keymap::keys_for(&StopAndSendQueued, cx))
                    .flatten(),
                ..look
            }),
            _ => None,
        };
        let timeline = Timeline {
            items,
            echo,
            waiting: waiting.as_ref(),
            subagents,
            sessions: store.map_or(&[][..], |store| store.sessions()),
            harness,
            harnesses: host.harnesses(),
            source,
            continues,
            branch,
            open: &self.folds,
            elapsed: cx.settings().show_elapsed_time,
            awaiting: &awaiting,
            root: root.as_deref(),
            motion: &self.motion,
            heights: &self.heights,
            now,
            status: self.turn_status.as_ref(),
            trail: &self.trail,
            arrivals: &self.arrivals,
            copied: self.copied,
            hovered: self.hovered.as_ref().map(|(_, key)| *key),
            selection: &self.selection,
            markdown: &self.markdown,
            thumbnails: &self.thumbnails,
            diagrams: &self.diagrams,
            code_files: &self.code_files,
            link_previews: (cx.settings().link_previews).then_some(&self.link_previews),
            diffs: &self.diffs,
            whole_diffs: &self.whole_diffs,
            changes: &self.changes,
            viewing: self.viewer.as_ref().is_some_and(|viewer| viewer.open),
        };
        let content = timeline::render_block(block, &timeline, markdown, cx);

        let line = |block: &Block| timeline::is_line(block, items, subagents);
        let between = |above: &Block, below: &Block| match below {
            Block::Footer { .. } => px(4.),
            Block::Waiting { .. } if matches!(above, Block::Waiting { .. }) => px(3.),
            _ if line(above) && line(below) => px(0.),
            _ => px(6.),
        };
        let before = ix.checked_sub(1).and_then(|prev| self.blocks.get(prev));
        let after = self.blocks.get(ix + 1);
        let arrived = match block {
            Block::Item(_) | Block::Pages(_) | Block::Run { .. } => {
                self.arrivals.item(items[block.items().start].id)
            }
            Block::Echo(_) => echo.and_then(|message| self.arrivals.item(message.id)),
            Block::Waiting { id, .. } => {
                (self.waiting_message(*id)).and_then(|message| self.arrivals.item(message.id))
            }
            _ => None,
        };
        // Its words fade in, but the mark was there before it.
        let brought = match block {
            Block::Item(_) | Block::Run { .. } => {
                line(block) && (self.trail).brings(Stop::Row(items[block.items().start].id))
            }
            _ => false,
        };
        let content = match arrived.filter(|_| !brought) {
            Some(_) => arrival::rise(div().child(content), arrived).into_any_element(),
            None => content,
        };
        let row = column(content, cx)
            .pt(before.map_or(px(20.), |before| between(before, block)))
            .pb(after.map_or(px(20.), |after| between(block, after)));
        // On the padded row, so moving between an answer's rows never leaves it.
        let row = match self.message_key(ix, items) {
            Some(key) => {
                let id = match block {
                    Block::Footer { turn, .. } => format!("footer-{turn}"),
                    Block::Changes { turn, .. } => format!("changes-row-{turn}"),
                    _ => match key {
                        MessageKey::Message(id) => format!("row-{id}"),
                        MessageKey::Answer(_) => format!("row-{}", items[block.items().start].id),
                    },
                };
                let block = block.clone();
                row.id(ElementId::Name(id.into()))
                    .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                        this.hover_row(block.clone(), key, *over, cx)
                    }))
                    .into_any_element()
            }
            None => row.into_any_element(),
        };
        match self.worked_motion(ix, items, cx) {
            Some(motion) => {
                let key = Measured::Row(items[block.items().start].id);
                motion::reveal(row, key, motion, now, &self.heights)
            }
            None => row.into_any_element(),
        }
    }

    fn header(&self, cx: &Context<Self>) -> Option<Div> {
        let host = self.host_store.read(cx);
        let (harness, title) = match &self.mode {
            Mode::Draft(draft) => (
                Self::draft_harness(draft, host, cx),
                DEFAULT_THREAD_TITLE.to_owned(),
            ),
            Mode::Thread(opened) => {
                let thread = host.thread(opened.thread_id)?;
                (thread.harness.clone(), thread.title.clone())
            }
        };
        let title = match self.subagent_call() {
            Some(_) => self.breadcrumb(title.into(), cx),
            None => Text::new(title)
                .size(TextSize::Small)
                .weight(FontWeight::MEDIUM)
                .truncate(true)
                .into_any_element(),
        };
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .h(px(40.))
                .px(px(16.))
                .gap(px(8.))
                .child(crate::status::thread_icon(Some(&harness)))
                .child(div().flex_1().min_w_0().child(title)),
        )
    }

    // The thread a subagent is from, which a click opens, then the subagent.
    fn breadcrumb(&self, thread: SharedString, cx: &Context<Self>) -> AnyElement {
        let colors = &cx.theme().colors;
        let text = colors.text;
        let thread = div()
            .id("breadcrumb-thread")
            .debug_selector(|| "breadcrumb-thread".into())
            .min_w_0()
            .truncate()
            .cursor_pointer()
            .text_color(colors.muted)
            .hover(move |style| style.text_color(text))
            .on_click(cx.listener(|this, _, _, cx| this.open_thread(cx)))
            .child(thread);
        let title = self.subagent_title(cx).map(|title| {
            div()
                .min_w_0()
                .truncate()
                .text_color(text)
                .font_weight(FontWeight::MEDIUM)
                .child(title)
        });
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(TextSize::Small.px())
            .child(thread)
            .child(div().flex_none().text_color(colors.muted).child("/"))
            .children(title)
            .into_any_element()
    }

    fn subagent_bar(&self, cx: &Context<Self>) -> AnyElement {
        let all = (self.store()).map_or(&[][..], |store| store.read(cx).subagents());
        let shown = self.shown_subagent(cx).map(|state| state.subagent);
        let elapsed = cx.settings().show_elapsed_time;
        subagent_bar(shown, all, self.turn_status.as_ref(), elapsed, cx)
    }

    fn timeline(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.loading(cx) {
            return skeleton(cx);
        }
        if self.subagent_call().is_some() && self.shown_subagent(cx).is_none() {
            return centered(Text::new("This subagent is gone").color(Color::Muted));
        }
        let away_from_end = self.list.is_scrolled_to_end() == Some(false);
        let top = self.list.logical_scroll_top();
        let bg = cx.theme().colors.bg;
        // So what scrolls under the header fades instead of being cut.
        let fade = (top.item_ix > 0 || top.offset_in_item > px(0.)).then(|| {
            div()
                .absolute()
                .top_0()
                .left_0()
                .w_full()
                .h(px(28.))
                .bg(linear_gradient(
                    180.,
                    linear_color_stop(bg, 0.),
                    linear_color_stop(bg.opacity(0.), 1.),
                ))
        });
        let rows = list(self.list.clone(), cx.processor(Self::render_row)).size_full();
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(
                (self.selection)
                    .area("timeline-selection", cx, |_| rows)
                    .size_full(),
            )
            .children(self.trail.overlay())
            .children(fade)
            .child(Scrollbar::vertical(&self.list))
            .when(away_from_end, |this| {
                let colors = &cx.theme().colors;
                let (raised, text) = (colors.raised, colors.text);
                this.child(
                    div()
                        .absolute()
                        .bottom(px(12.))
                        .w_full()
                        .flex()
                        .justify_center()
                        .child(
                            keep_press(div().id("jump-to-bottom"))
                                .debug_selector(|| "jump-to-bottom".into())
                                .group("jump-to-bottom")
                                .size(px(28.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_full()
                                .border_1()
                                .border_color(colors.border)
                                .bg(colors.surface)
                                .cursor_pointer()
                                .hover(move |style| style.bg(raised))
                                .with_tooltip(Tooltip::new("Jump to bottom"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.list.set_follow_mode(FollowMode::Tail);
                                    cx.notify();
                                }))
                                .child(
                                    Icon::new(IconName::ChevronDown)
                                        .icon_size(IconSize::Small)
                                        .color(Color::Muted)
                                        .group_hover("jump-to-bottom", move |style| {
                                            style.text_color(text)
                                        }),
                                ),
                        ),
                )
            })
            .into_any_element()
    }

    fn start_screen(
        &mut self,
        composer: Glide,
        rest_opacity: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let heading = self.start_heading(cx);
        let toggle = cx.listener(|this, _, window, cx| {
            this.updates_open = !this.updates_open;
            this.focus_composer(window, cx);
            cx.notify();
        });
        let updates = updates::updates(&self.client, self.updates_open, toggle, cx);
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(div().flex_1())
            .child(
                column(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(20.))
                        .child(
                            (div().w_full().text_center())
                                .debug_selector(|| "start-heading".into())
                                .child(
                                    Text::new(heading)
                                        .size(TextSize::XLarge)
                                        .weight(FontWeight::MEDIUM),
                                ),
                        )
                        .child(
                            div()
                                .debug_selector(|| "start-composer".into())
                                .child(composer),
                        ),
                    cx,
                )
                .flex_none(),
            )
            // As tall as the space above, so updates turning up don't move the composer.
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .pt(px(12.))
                    .pb(px(16.))
                    .opacity(rest_opacity)
                    .children(self.recent_threads(cx).map(|recent| column(recent, cx)))
                    .child(div().flex_1().min_h(px(24.)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .px(SIDE_PADDING)
                            .children(updates),
                    ),
            )
            .into_any_element()
    }

    // The project's last few, for going back to one instead.
    fn recent_threads(&self, cx: &Context<Self>) -> Option<Div> {
        let Mode::Draft(draft) = &self.mode else {
            return None;
        };
        let project_id = draft.project_id.filter(|_| draft.from.is_none())?;
        let now = Timestamp::now();
        let mut threads: Vec<&Thread> = (self.host_store.read(cx).all_threads().iter())
            .filter(|thread| thread.project_id == project_id && thread.parent.is_none())
            .filter(|thread| !thread.archived && !thread.is_hidden(now))
            .collect();
        threads.sort_by_key(|thread| Reverse(thread.updated_at));
        let text = cx.theme().colors.text;
        let rows = threads.into_iter().take(RECENT_THREADS).map(|thread| {
            let id = SharedString::from(format!("recent-{}", thread.id));
            let to = self.client.thread_ref(thread.id);
            div()
                .id(ElementId::Name(id.clone()))
                .debug_selector(move || id.to_string())
                .h(px(30.))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(TextSize::Medium.px())
                .text_color(Color::Soft.hsla(cx))
                .cursor_pointer()
                .hover(move |style| style.text_color(text))
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(ThreadViewEvent::OpenThread(to))))
                .child(crate::status::thread_icon(Some(&thread.harness)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(thread.title.clone()),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(TextSize::Small.px())
                        .text_color(Color::Faint.hsla(cx))
                        .child(relative_time(thread.updated_at.0, now.0)),
                )
        });
        Some(div().px(px(16.)).flex().flex_col().children(rows))
    }

    fn start_heading(&self, cx: &App) -> String {
        let store = self.host_store.read(cx);
        let project_id = match &self.mode {
            Mode::Draft(draft) => draft.project_id,
            Mode::Thread(opened) => store
                .thread(opened.thread_id)
                .map(|thread| thread.project_id),
        };
        match project_id.and_then(|id| store.project(id)) {
            Some(project) if self.source(cx).is_some() => {
                format!("What's next in {}?", project.name)
            }
            Some(project) => format!("What should we build in {}?", project.name),
            None => "What should we build?".to_owned(),
        }
    }

    fn connection_banner(&self, cx: &App) -> Option<AnyElement> {
        // The shell shows other devices' as a toast.
        if !self.client.is_local() {
            return None;
        }
        let host = "this device's host";
        let (color, label) = match self.status.read(cx) {
            ConnectionStatus::Connected { .. } => return None,
            ConnectionStatus::Connecting => (Color::Warning, format!("Connecting to {host}…")),
            ConnectionStatus::Reconnecting {
                attempt,
                reason: Some(reason),
            } => (
                Color::Warning,
                format!("Can't reach {host}: {reason}. Retrying (attempt {attempt})…"),
            ),
            ConnectionStatus::Reconnecting {
                attempt,
                reason: None,
            } => (
                Color::Warning,
                format!("Lost the connection to {host}. Reconnecting (attempt {attempt})…"),
            ),
            ConnectionStatus::Disconnected { error } => {
                (Color::Danger, format!("Disconnected from {host}: {error}"))
            }
        };
        Some(notice(color, Text::new(label).truncate(true), cx).into_any_element())
    }

    // Everything on it comes and goes on its own: see `Rows`.
    fn shelf(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Shelf {
        let now = self.shelf_rows(cx);
        let ready = self.shelf_ready;
        self.shelf_ready |= match self.store() {
            Some(store) => !store.read(cx).is_loading(),
            None => self.host_store.read(cx).is_loaded(),
        };
        let mut rows = mem::take(&mut self.shelf);
        rows.sync(now, ready, window, cx);
        let find = |key| rows.iter().find(|row| row.key == key);

        if find(ShelfKey::Goal).is_none() {
            self.goal_open = false;
            self.goal_fold.snap(false);
        }
        if find(ShelfKey::Background).is_none() {
            self.background_tasks = Rows::default();
        }
        let card = find(ShelfKey::Card);
        let asks = card.filter(|card| matches!(card.value, ShelfRow::Approval));
        let leaving = asks.is_some_and(|card| card.leaving);
        // Also without one: it lets go of the last one's form.
        let mut approval = self.approval_card(leaving, window, cx);
        // One that's leaving goes as it was.
        let content = card.filter(|card| !card.leaving).map(|_| {
            let shown = (self.last_approval.as_ref()).map(|(shown, _)| shown.approval.id);
            let step = self.questions.as_ref().map_or(0, |form| form.step);
            (shown, step)
        });
        let opacity = self.arrivals.card(content, ready && !cx.reduce_motion());
        if opacity < 1. {
            window.request_animation_frame();
        }

        let mut shelf = Shelf::new().tuck(composer::SHELF_TUCK);
        for row in rows.iter() {
            let item = match &row.value {
                ShelfRow::Source { title, removable } => {
                    Self::source_item(title, *removable, cx).into_any_element()
                }
                ShelfRow::Usage { harness, limit } => self
                    .usage_item(harness.clone(), limit.clone(), cx)
                    .into_any_element(),
                ShelfRow::Goal { goal, pursuit } => {
                    let shown = self.goal_fold.step(self.goal_open, window, cx);
                    let elapsed = self.chat_layout.show_elapsed_time;
                    goal::item(goal, *pursuit, self.goal_open, shown, elapsed, cx)
                        .into_any_element()
                }
                ShelfRow::Background => self.background_item(window, cx).into_any_element(),
                ShelfRow::Approval => match approval.take() {
                    Some(card) => card.opacity(opacity).into_any_element(),
                    None => continue,
                },
                ShelfRow::Compaction { expiry, tokens } => {
                    (Self::compaction_item(*expiry, tokens, cx).opacity(opacity)).into_any_element()
                }
            };
            shelf = shelf.row(row.key.element_id(), row.shown, row.leaving, item);
        }
        self.shelf = rows;
        shelf
    }

    fn composer_card(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let shelf = self.shelf(window, cx);
        // An approval comes first: the agent waits for it.
        let shown = self.shown_approval(cx).is_none() && self.menu.read(cx).is_visible();
        let room = self.shelf_top.get() - self.top.get() - MENU_GAP;
        let menu = (self.menu).update(cx, |menu, cx| {
            menu.shelf(shown, !self.shelf.is_empty(), room, window, cx)
        });
        let (raised, menu) = menu.unzip();
        let composer = div()
            .relative()
            .flex()
            .flex_col()
            .children(menu)
            .child(self.composer_box(window, cx));
        let composer = match shown {
            true => (self.menu).update(cx, |menu, cx| menu.handle_keys(composer, cx)),
            false => composer,
        };
        let composer = match self.is_dictating() {
            true => div()
                .key_context(DICTATING)
                .on_action(cx.listener(|this, _: &FinishDictating, _, cx| {
                    this.finish_dictating(Then::Stay, cx)
                }))
                .child(composer),
            false => composer,
        };
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .children(self.connection_banner(cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .relative()
                    .child(composer::measure_by(self.shelf_top.clone(), |bounds| {
                        bounds.top()
                    }))
                    // The menu goes over the timeline, between the composer and what's on the
                    // shelf already, so nothing else moves.
                    .child(
                        div()
                            .debug_selector(|| "composer-shelf".into())
                            .relative()
                            .top(-raised.unwrap_or_default())
                            .child(shelf),
                    )
                    .child(composer)
                    .child(self.composer_footer(cx)),
            )
            .children(
                self.error
                    .clone()
                    .map(|error| notice(Color::Danger, Text::new(error), cx)),
            )
            .children(self.unconfirmed_notice(cx))
    }

    fn composer_footer(&mut self, cx: &mut Context<Self>) -> Div {
        let show_percent = cx.settings().show_context_percentage;
        let context = (self.store())
            .and_then(|store| store.read(cx).context())
            .map(|context| context::meter(context, show_percent));
        let picker = self.model_picker(px(8.), cx);
        let access = self.access_trigger(px(8.), cx);
        let add_project = self.lacks_project().then(|| composer::add_project(cx));
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap(px(2.))
            .pt(px(4.))
            .px(px(4.))
            .debug_selector(|| "composer-footer".into())
            .child(
                div()
                    .flex_1()
                    // Less room than this puts the rest on a row of their own.
                    .min_w(px(120.))
                    .flex()
                    .children(self.project_picker(cx))
                    .children(add_project),
            )
            .children(picker)
            .children(access)
            .children(context)
    }

    // A capsule while the text fits on one row beside the controls; past that (or with a
    // newline) the field goes full width above and the controls become a toolbar below.
    fn composer_box(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors.clone();
        let has_attachments = !self.attachments.is_empty();
        self.sync_placeholder(cx);
        let frame = (self.shape).frame(self.composer.read(cx), has_attachments, window, cx);
        let focused = self.composer.focus_handle(cx).is_focused(window);

        // While a turn runs it's Stop until there's something to send, which voice mode does by itself.
        let voice = self.is_in_voice_mode();
        let mode = if self.turn_running(cx) && (voice || !self.has_draft(cx)) {
            SendMode::Stop {
                // Escape ends voice mode first.
                keys: keymap::keys_for(&Interrupt, cx).filter(|_| !voice),
            }
        } else if self.lacks_project() {
            SendMode::Blocked("Add a project to send")
        } else {
            let label = match self.follows_up(cx).then(|| cx.settings().follow_up) {
                None => "Send",
                Some(FollowUp::Queue) => "Queue",
                Some(FollowUp::Steer) => "Steer",
                Some(FollowUp::Interrupt) => "Stop and send",
            };
            SendMode::Send {
                enabled: self.can_send(cx),
                // The timeline says what it waits for then.
                sending: (self.sending && self.echo.is_none()) || self.sends_when_heard(),
                label,
            }
        };
        let stop = matches!(mode, SendMode::Stop { .. });
        let send = composer::send_button(
            mode,
            frame.control_radius,
            cx.listener(move |this, _, window, cx| match stop {
                true => this.stop_turn(window, cx),
                false => this.send(cx),
            }),
            cx,
        );
        let dictating = self.is_dictating();
        let taken = (self.takeover).step(dictating && !(voice && stop), window, cx);
        let held = self.held();
        if self.mic_hold.is_some() {
            window.request_animation_frame();
        }
        if held > 0. || voice {
            self.filled = if voice { 1. } else { held };
        }
        let look = composer::MicLook {
            taken,
            listens: self.listens.step(dictating, window, cx),
            filled: self.filled,
            voiced: self.voiced.step(voice || held > 0., window, cx),
        };
        let mic = self.mic_mode(cx).map(|mode| {
            composer::mic_button(
                mode,
                look,
                frame.control_radius,
                cx.listener(|this, _, window, cx| this.press_mic(window, cx)),
                cx.listener(|this, _, _, cx| this.release_mic(cx)),
                cx.listener(|this, _, window, cx| this.click_mic(window, cx)),
                cx,
            )
        });
        let send = match mic {
            Some(_) => composer::beside_mic(send, taken).into_any_element(),
            None => send.into_any_element(),
        };
        let controls = div()
            .relative()
            .flex_none()
            .h(composer::ROW)
            .pl(composer::SEND_GAP)
            .flex()
            .items_center()
            .children(mic)
            .child(send)
            .child(self.shape.measure_controls());
        let attach = composer::attach_button(
            frame.control_radius,
            cx.listener(|this, _, window, cx| this.pick_files(window, cx)),
            cx,
        );
        let strip = (has_attachments && frame.tall).then(|| {
            div()
                .relative()
                .px(composer::FIELD_PADDING)
                .pt(px(4.))
                .child(attachments::composer_strip(&self.attachments, cx))
                .child(self.shape.measure_strip())
        });
        let field = div()
            .relative()
            .left(frame.field_offset.x)
            .top(frame.field_offset.y)
            .w_full()
            .min_w_0()
            .capture_action(cx.listener(Self::catch_secrets))
            .child(self.composer.clone());

        let deck = if frame.tall {
            div()
                .flex()
                .flex_col()
                .gap(composer::GAP)
                .children(strip)
                .child(field)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(attach)
                        .child(controls),
                )
        } else {
            div()
                .flex()
                .items_end()
                .gap(composer::GAP)
                .child(attach)
                .child(field.flex_1().px(composer::ROW_FIELD_INSET))
                .child(controls)
        };

        let composer = self.composer.clone();
        div()
            .relative()
            .flex()
            .flex_col()
            .p(composer::PADDING)
            .rounded(frame.radius)
            .bg(colors.surface)
            .border_1()
            .border_color(if focused {
                colors.muted.opacity(0.6)
            } else {
                colors.border
            })
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                window.focus(&composer.focus_handle(cx), cx);
            })
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .justify_end()
                    .when_some(frame.height, |this, height| {
                        this.h(height).overflow_hidden()
                    })
                    .child(deck.flex_none())
                    .child(self.shape.measure_deck()),
            )
            .child(drop_hint(frame.radius, cx))
            .into_any_element()
    }
}

impl Focusable for ThreadView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ThreadView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.blocks_stale || !self.shows_waiting() {
            self.sync_blocks(cx);
        }
        if !self.selection.has_selection() {
            self.link_previews.extend(self.arrived_previews.drain(..));
        }
        let now = Instant::now();
        self.update_turn_status(now, cx);
        let arriving = self.arrivals.tick();
        self.mark_asks(cx);
        let running = self.trail.tick() && !cx.reduce_motion();
        if arriving || running || self.motion.values().any(|motion| !motion.done(now)) {
            window.request_animation_frame();
        }
        let root = div()
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::interrupt))
            .on_action(cx.listener(Self::on_steer_queued))
            .on_action(cx.listener(Self::on_stop_and_send_queued))
            .on_action(cx.listener(Self::stop_session))
            .on_action(cx.listener(Self::allow))
            .on_action(cx.listener(Self::allow_for_session))
            .on_action(cx.listener(Self::deny))
            .on_action(cx.listener(Self::on_cycle_access))
            .on_action(cx.listener(Self::accept_suggestion))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .child(composer::measure_by(self.top.clone(), |bounds| {
                bounds.top()
            }));
        if self.subagent_call().is_some() {
            self.place.clear();
            return root
                .children(self.header(cx))
                .child(self.timeline(cx))
                .child(column(self.subagent_bar(cx), cx).flex_none().pb(px(16.)))
                .children(self.viewer(cx));
        }
        let root = root
            .on_action(cx.listener(Self::paste))
            .on_drop(cx.listener(Self::drop_files))
            .group(DROP_GROUP);
        let starting = self.starting(cx);
        let loading = !starting && self.loading(cx);
        let moved = self.place.go(starting, loading);
        let moving = moved || self.place.glide.is_moving();
        let bg = cx.theme().colors.bg;
        // Opaque on its way, as it passes over the timeline.
        let card = (self.composer_card(window, cx)).when(moving, |card| card.bg(bg));
        let composer = Glide::from_place(&self.place.glide, card)
            .animate(moved)
            .duration(COMPOSER_GLIDE)
            .easing(ease_out_cubic);
        let rest_opacity = self.place.rest_opacity(window, cx);
        let root = if starting {
            root.child(self.start_screen(composer, rest_opacity, cx))
        } else {
            let timeline = div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .opacity(rest_opacity)
                .child(self.timeline(cx));
            root.children(self.header(cx))
                .child(timeline)
                .child(column(composer, cx).flex_none().pb(px(16.)))
        };
        root.children(self.viewer(cx)).child(self.paste_dialog(cx))
    }
}

const DROP_GROUP: &str = "thread-view-drop";

// Over the composer while files are dragged over the view. It takes no input, so the drop lands
// on the view itself.
fn drop_hint(radius: Pixels, cx: &App) -> impl IntoElement {
    let colors = &cx.theme().colors;
    div()
        .absolute()
        .top(px(-1.))
        .left(px(-1.))
        .right(px(-1.))
        .bottom(px(-1.))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(8.))
        // No border: the composer's own is painted over its children, and one under it shows
        // through at the corners.
        .rounded(radius)
        .bg(colors.raised)
        .opacity(0.)
        // GPUI only looks at `group_drag_over` on what has a hitbox, which this alone doesn't give.
        .group("drop-hint")
        .group_drag_over::<ExternalPaths>(DROP_GROUP, |style| style.opacity(1.))
        .child(
            Icon::new(IconName::Paperclip)
                .icon_size(IconSize::Small)
                .color(Color::Muted),
        )
        .child(Text::new("Drop to attach"))
}

// A line by the composer about something that's wrong.
fn notice(color: Color, text: Text, cx: &App) -> Div {
    let line = px(20.);
    div()
        .flex()
        .items_start()
        .gap(px(8.))
        .px(px(4.))
        .line_height(line)
        .child(
            div()
                .flex_none()
                .h(line)
                .flex()
                .items_center()
                .child(div().size(px(7.)).rounded_full().bg(color.hsla(cx))),
        )
        .child(div().flex_1().min_w_0().child(text.color(Color::Soft)))
}

// A message and an answer to come, while a thread loads.
fn skeleton(cx: &App) -> AnyElement {
    let raised = cx.theme().colors.raised;
    let bar = |width: f32| {
        div()
            .w(relative(width))
            .h(px(12.))
            .rounded(px(6.))
            .bg(raised)
    };
    let lines = div()
        .debug_selector(|| "timeline-loading".into())
        .pt(px(20.))
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(bar(0.44).h(px(36.)).rounded(px(18.)).ml_auto().mb(px(10.)))
        .children([0.92, 0.84, 0.56].map(bar));
    div()
        .flex_1()
        .min_h_0()
        .child(column(lines, cx))
        .into_any_element()
}

// A mentioned file's text, label and icon.
fn file_pill(path: &str, directory: bool, lines: Option<LineRange>) -> (String, String, FileIcon) {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let label = match lines {
        Some(lines) => format!("{name}:{lines}"),
        None => name.to_owned(),
    };
    let icon = match directory {
        true => FileIcon::folder(false),
        false => FileIcon::new(name),
    };
    (file_mention(path, lines), label, icon)
}

fn column(content: impl IntoElement, cx: &App) -> Div {
    let max_width = cx.settings().chat_width.max_width();
    div()
        .w_full()
        .flex()
        .justify_center()
        .px(SIDE_PADDING)
        .child(
            div()
                .w_full()
                .when_some(max_width, |this, width| this.max_w(width))
                .child(content),
        )
}

fn centered(content: impl IntoElement) -> AnyElement {
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .items_center()
        .justify_center()
        .p(px(24.))
        .child(content)
        .into_any_element()
}

// The code shows plain until then; the next render highlights it.
fn load_language(lang: SharedString, code: SharedString, cx: &Context<ThreadView>) {
    let loading =
        cx.background_spawn(async move { markdown::load_language(lang.as_ref(), code.as_ref()) });
    cx.spawn(async move |this, cx| {
        loading.await;
        this.update(cx, |_, cx| cx.notify()).ok();
    })
    .detach();
}

fn default_base(cx: &App) -> WorktreeBase {
    match cx.settings().worktree_base {
        WorktreeStart::CurrentBranch => WorktreeBase::Current,
        WorktreeStart::DefaultBranch => WorktreeBase::Default,
    }
}

// The first message of a thread whose tab was closed while its worktree was made.
async fn send_unseen(client: Client, attempt: Attempt, cx: &mut AsyncApp) {
    let thread_id = attempt.thread_id;
    let sent = cx.update(|cx| {
        client.send_message(
            thread_id,
            attempt.outgoing.content(),
            Some(attempt.message_id),
            attempt.steer,
            cx.settings().suggest_prompts,
            cx,
        )
    });
    match sent.await {
        Ok(()) => {
            if let Some(title) = attempt.title {
                cx.update(|cx| auto_title(client, thread_id, title, cx));
            }
        }
        Err(err) => tracing::warn!(%thread_id, "couldn't send a closed tab's message: {err}"),
    }
}

// Not tied to the view: closing the tab doesn't stop the title from arriving.
fn auto_title(client: Client, thread_id: ThreadId, title: AutoTitle, cx: &mut App) {
    let settings = cx.settings();
    let titles = settings.generate_titles;
    let prefix = (title.branch && settings.branch_naming == BranchNaming::Title)
        .then(|| settings.branch_prefix());
    let prompt = title.prompt.filter(|_| titles || prefix.is_some());
    let generated = (prompt.zip(text_generation_model(&client, cx)))
        .map(|(prompt, (harness, model))| client.generate_text(harness, model, prompt, cx));
    let thread = client.thread_ref(thread_id);
    if titles && generated.is_some() {
        Titling::start(thread, cx);
    }
    cx.spawn(async move |cx| {
        let generated = match generated {
            Some(generated) => match generated.await {
                Ok(text) => clean_generated(&text),
                Err(err) => {
                    tracing::warn!(%thread_id, "couldn't generate the thread's title: {err}");
                    None
                }
            },
            None => None,
        };
        let branch = prefix.zip(generated.clone());
        let title = generated.filter(|_| titles).unwrap_or(title.fallback);
        let renamed = cx.update(|cx| {
            if let Some((prefix, name)) = branch {
                let renamed = client.rename_worktree_branch(thread_id, prefix, name, cx);
                cx.spawn(async move |_| {
                    if let Err(err) = renamed.await {
                        tracing::warn!(%thread_id, "couldn't name the worktree's branch: {err}");
                    }
                })
                .detach();
            }
            let host_store = client.host_store();
            let untitled = (host_store.read(cx).thread(thread_id))
                .is_some_and(|thread| thread.title == DEFAULT_THREAD_TITLE);
            untitled.then(|| client.rename_thread(thread_id, title, cx))
        });
        if let Some(renamed) = renamed
            && let Err(err) = renamed.await
        {
            tracing::warn!(%thread_id, "couldn't title the thread: {err}");
        }
        cx.update(|cx| Titling::stop(thread, cx));
    })
    .detach();
}

// Titles the thread anew from its conversation with the text generation model, replacing
// whatever title it has. Does nothing while it's already getting one; failures are logged.
pub fn generate_title(thread: ThreadRef, cx: &mut App) {
    if Titling::contains(thread, cx) {
        return;
    }
    let Some(client) = Client::for_host(thread.host, cx) else {
        tracing::warn!(%thread, "the thread's host is gone");
        return;
    };
    Titling::start(thread, cx);
    let titled = retitle(client, thread.thread, cx);
    cx.spawn(async move |cx| {
        titled.await;
        cx.update(|cx| Titling::stop(thread, cx));
    })
    .detach();
}

fn retitle(client: Client, thread_id: ThreadId, cx: &mut App) -> Task<()> {
    let loaded = client.load_thread(thread_id, cx);
    cx.spawn(async move |cx| {
        let store = match loaded.await {
            Ok(store) => store,
            Err(err) => {
                tracing::warn!(%thread_id, "couldn't load the thread to title it: {err}");
                return;
            }
        };
        let generated = cx.update(|cx| {
            let prompt = conversation_title_prompt(store.read(cx).items())?;
            let (harness, model) = text_generation_model(&client, cx)?;
            Some(client.generate_text(harness, model, prompt, cx))
        });
        drop(store);
        let Some(generated) = generated else {
            tracing::warn!(%thread_id, "nothing to title the thread with");
            return;
        };
        let title = match generated.await {
            Ok(text) => clean_generated(&text),
            Err(err) => {
                tracing::warn!(%thread_id, "couldn't generate the thread's title: {err}");
                return;
            }
        };
        let Some(title) = title else {
            tracing::warn!(%thread_id, "the generated title was empty");
            return;
        };
        let renamed = cx.update(|cx| client.rename_thread(thread_id, title, cx));
        if let Err(err) = renamed.await {
            tracing::warn!(%thread_id, "couldn't title the thread: {err}");
        }
    })
}

// The setting's harness and model while the host has that harness, else the default
// harness's default model, as the settings show it.
fn text_generation_model(client: &Client, cx: &App) -> Option<(HarnessId, Option<String>)> {
    let host_store = client.host_store();
    let host = host_store.read(cx);
    let settings = cx.settings();
    let available = |id: &str| {
        (host.harness(&HarnessId::new(id.to_owned())))
            .filter(|harness| harness.available && settings.harness_enabled(id))
            .map(|harness| harness.id.clone())
    };
    if let Some(saved) = &settings.text_generation_model
        && let Some(harness) = available(&saved.harness)
    {
        return Some((harness, Some(saved.model.clone())));
    }
    Some((available(&settings.default_harness)?, None))
}
