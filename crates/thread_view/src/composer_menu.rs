use std::{
    ops::Range,
    time::{Duration, Instant},
};

use client::{Client, ClientError, FileMatches};
use gpui::{
    AnyElement, App, Context, Div, Entity, EventEmitter, Focusable, InteractiveElement,
    IntoElement, KeyBinding, MouseButton, ParentElement, Pixels, ScrollStrategy, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, UniformListScrollHandle, Window,
    actions, div, prelude::FluentBuilder, px, relative, uniform_list,
};
use protocol::{FileRoot, Skill, SkillScope};
use theme::ActiveTheme;
use ui::{
    Color, FileIcon, Icon, IconName, IconSize, SHELF_MOTION, Scrollbar, Shelf, Text, TextInput,
    TextInputEvent, TextSize, ease_out_cubic, inert,
};

use crate::{
    action::text_width,
    commands::{SKILL_ICON, SlashCommand},
    composer::SHELF_TUCK,
    secret::SECRET_ICON,
};

const TABS: [&str; 3] = ["All", "Files", "Secrets"];
const ALL: usize = 0;
const FILES: usize = 1;
const SECRETS: usize = 2;
// Typing pauses this long before a search goes to the host; an empty one goes at once.
const SEARCH_DELAY: Duration = Duration::from_millis(140);
const ROW: Pixels = px(28.);
const ROWS: usize = 8;
const HEADING: Pixels = px(26.);
const PADDING: Pixels = px(4.);
const TABS_HEIGHT: Pixels = px(32.);
const BORDER: Pixels = px(1.);
// A longer command or skill name is cut, so descriptions stay in a column.
const NAMES: Pixels = px(200.);

const MENTIONS: &str = "MentionMenu";
const COMMANDS: &str = "CommandMenu";
const GROUP: &str = "composer-menu-entry";

actions!(
    composer_menu,
    [
        NextEntry,
        PreviousEntry,
        PickEntry,
        NextTab,
        PreviousTab,
        CloseMenu
    ]
);

pub(crate) fn init(cx: &mut App) {
    for menu in [MENTIONS, COMMANDS] {
        let context = format!("{menu} > TextInput");
        let context = Some(context.as_str());
        cx.bind_keys([
            KeyBinding::new("down", NextEntry, context),
            KeyBinding::new("up", PreviousEntry, context),
            KeyBinding::new("enter", PickEntry, context),
            KeyBinding::new("escape", CloseMenu, context),
        ]);
    }
    let mentions = Some("MentionMenu > TextInput");
    cx.bind_keys([
        KeyBinding::new("tab", NextTab, mentions),
        KeyBinding::new("shift-tab", PreviousTab, mentions),
        KeyBinding::new("tab", PickEntry, Some("CommandMenu > TextInput")),
    ]);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Mentions,
    Commands,
    Skills,
}

impl Kind {
    fn sigil(self) -> char {
        match self {
            Kind::Mentions => '@',
            Kind::Commands => '/',
            Kind::Skills => '$',
        }
    }

    fn noun(self) -> &'static str {
        match self {
            Kind::Mentions => "files",
            Kind::Commands => "commands",
            Kind::Skills => "skills",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Entry {
    File(String),
    Secret(String),
    Command(SlashCommand),
    Skill(Skill),
}

impl Entry {
    fn name(&self) -> &str {
        match self {
            Entry::File(path) => path.rsplit('/').next().unwrap_or(path),
            Entry::Secret(name) => name,
            Entry::Command(command) => command.name,
            Entry::Skill(skill) => &skill.name,
        }
    }

    // After the name: a file's folder, or what a command or skill does.
    fn about(&self) -> Option<&str> {
        match self {
            Entry::File(path) => path.rsplit_once('/').map(|(folder, _)| folder),
            Entry::Secret(_) => None,
            Entry::Command(command) => Some(command.description),
            Entry::Skill(skill) => skill.description.as_deref(),
        }
    }

    // At the row's end: where a skill is from.
    fn origin(&self) -> Option<&'static str> {
        match self {
            Entry::Skill(skill) => match skill.scope {
                SkillScope::User => Some("personal"),
                SkillScope::Project => Some("project"),
                SkillScope::Unknown => None,
            },
            _ => None,
        }
    }

    // As it's typed.
    fn label(&self) -> String {
        match self {
            Entry::File(_) | Entry::Secret(_) => self.name().to_owned(),
            Entry::Command(_) => format!("/{}", self.name()),
            Entry::Skill(_) => format!("${}", self.name()),
        }
    }

    fn is_called(&self, name: &str) -> bool {
        self.name() == name || matches!(self, Entry::File(path) if path == name)
    }
}

// Names starting with the query first, then ones containing it.
fn matching(entries: &[Entry], query: &str) -> Vec<Entry> {
    let query = query.to_lowercase();
    let (mut starts, contains): (Vec<_>, Vec<_>) = (entries.iter())
        .filter(|entry| entry.name().to_lowercase().contains(&query))
        .partition(|entry| entry.name().to_lowercase().starts_with(&query));
    starts.extend(contains);
    starts.into_iter().cloned().collect()
}

// Only at the start of the name or one of its words: a file is usually what's searched for, and
// secrets come before those.
fn matching_secrets(secrets: &[String], query: &str) -> Vec<Entry> {
    let query = query.to_uppercase();
    let (mut starts, words): (Vec<_>, Vec<_>) = (secrets.iter())
        .filter(|name| {
            name.starts_with(&query) || name.split('_').any(|word| word.starts_with(&query))
        })
        .partition(|name| name.starts_with(&query));
    starts.extend(words);
    starts.into_iter().cloned().map(Entry::Secret).collect()
}

// Put `entry` in place of `range`, which is what was typed for it.
pub(crate) struct Picked {
    pub entry: Entry,
    pub range: Range<usize>,
}

impl EventEmitter<Picked> for ComposerMenu {}

enum Load {
    Loading,
    Ready,
    Failed(SharedString),
}

// The list on the composer's shelf for the `@`, `/` or `$` being typed. What's typed after it
// is the search, so the composer keeps the focus.
pub(crate) struct ComposerMenu {
    input: Entity<TextInput>,
    kind: Kind,
    // Where the sigil is in the composer, while open.
    start: Option<usize>,
    query: String,
    files: Option<(Client, FileRoot)>,
    // Every command or skill; files are searched on the host.
    all: Vec<Entry>,
    // The names of the project's.
    secrets: Vec<String>,
    // The files the last search found, on whichever tab.
    found: Vec<Entry>,
    // What's listed; secrets come before files.
    matches: Vec<Entry>,
    load: Load,
    truncated: bool,
    incomplete: bool,
    // A search that found nothing. Writing on can't find more, so it isn't sent.
    fruitless: Option<String>,
    task: Option<Task<()>>,
    tab: usize,
    selected: usize,
    pending_steps: isize,
    pending_pick: bool,
    scroll: UniformListScrollHandle,
    height: Resize,
    // How wide the names' column is, for commands and skills.
    names: Pixels,
    _subscriptions: [Subscription; 2],
}

impl ComposerMenu {
    pub(crate) fn new(
        input: Entity<TextInput>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let _subscriptions = [
            cx.observe(&input, |this, _, cx| this.sync(cx)),
            cx.subscribe_in(&input, window, |this, input, event, window, cx| {
                // It also blurs when the window goes to the background, but keeps the focus.
                let left = matches!(event, TextInputEvent::Blurred)
                    && !input.focus_handle(cx).is_focused(window);
                if left {
                    this.close(cx);
                }
            }),
        ];
        Self {
            input,
            kind: Kind::Mentions,
            start: None,
            query: String::new(),
            files: None,
            all: Vec::new(),
            secrets: Vec::new(),
            found: Vec::new(),
            matches: Vec::new(),
            load: Load::Ready,
            truncated: false,
            incomplete: false,
            fruitless: None,
            task: None,
            tab: 0,
            selected: 0,
            pending_steps: 0,
            pending_pick: false,
            scroll: UniformListScrollHandle::new(),
            height: Resize::default(),
            names: px(0.),
            _subscriptions,
        }
    }

    pub(crate) fn open_mentions(
        &mut self,
        at: usize,
        files: Option<(Client, FileRoot)>,
        secrets: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        self.open(Kind::Mentions, at);
        self.files = files;
        self.secrets = secrets;
        if self.files.is_none() {
            self.load = Load::Failed("Project unavailable".into());
        }
        self.search(cx);
        self.sync(cx);
    }

    pub(crate) fn open_commands(
        &mut self,
        at: usize,
        commands: Vec<SlashCommand>,
        cx: &mut Context<Self>,
    ) {
        self.open(Kind::Commands, at);
        self.all = commands.into_iter().map(Entry::Command).collect();
        self.load = Load::Ready;
        self.filter(cx);
        self.sync(cx);
    }

    pub(crate) fn open_skills(
        &mut self,
        at: usize,
        skills: Task<Result<Vec<Skill>, ClientError>>,
        cx: &mut Context<Self>,
    ) {
        self.open(Kind::Skills, at);
        self.task = Some(cx.spawn(async move |this, cx| {
            let loaded = skills.await;
            this.update(cx, |this, cx| {
                this.load = match loaded {
                    Ok(skills) => {
                        this.all = skills.into_iter().map(Entry::Skill).collect();
                        Load::Ready
                    }
                    Err(error) => {
                        tracing::warn!(%error, "couldn't list the skills");
                        Load::Failed("Couldn’t load skills".into())
                    }
                };
                this.matches = matching(&this.all, &this.query);
                this.arrived(cx);
            })
            .ok();
        }));
        self.sync(cx);
    }

    fn open(&mut self, kind: Kind, at: usize) {
        self.kind = kind;
        self.start = Some(at);
        self.query.clear();
        self.files = None;
        self.all.clear();
        self.secrets.clear();
        self.found.clear();
        self.matches.clear();
        self.load = Load::Loading;
        self.truncated = false;
        self.incomplete = false;
        self.fruitless = None;
        self.task = None;
        self.tab = ALL;
        self.rewind();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.start.take().is_some() {
            self.task = None;
            cx.notify();
        }
    }

    // Only files are searched with spaces, which hide the list once nothing is found: by then
    // it's the message being written on.
    pub(crate) fn is_visible(&self) -> bool {
        let spaced = self.query.contains(char::is_whitespace);
        let searching = match self.kind {
            Kind::Mentions => {
                !self.query.starts_with(char::is_whitespace) && !(spaced && self.matches.is_empty())
            }
            Kind::Commands | Kind::Skills => !spaced,
        };
        self.start.is_some() && searching
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let Some(start) = self.start else {
            return;
        };
        let typed = (self.input.read(cx).typed_since(start))
            .and_then(|typed| typed.strip_prefix(self.kind.sigil()));
        let Some(query) = typed else {
            self.close(cx);
            return;
        };
        if query == self.query {
            return;
        }
        // Written out in full, it needs no picking.
        let finished = (query.strip_prefix(&self.query))
            .filter(|rest| rest.chars().count() == 1 && rest.trim().is_empty())
            .and_then(|_| self.called(&self.query));
        self.query = query.to_owned();
        match finished {
            Some(entry) => self.pick(entry, cx),
            None if self.kind == Kind::Mentions => self.search(cx),
            None => self.filter(cx),
        }
    }

    fn called(&self, name: &str) -> Option<Entry> {
        if self.secrets.iter().any(|secret| secret == name) {
            return Some(Entry::Secret(name.to_owned()));
        }
        let mut called = (self.matches.iter()).filter(|entry| entry.is_called(name));
        let entry = called.next()?;
        (called.next().is_none() && !self.truncated).then(|| entry.clone())
    }

    fn rewind(&mut self) {
        self.selected = 0;
        self.pending_steps = 0;
        self.pending_pick = false;
        self.scroll = UniformListScrollHandle::new();
    }

    fn filter(&mut self, cx: &mut Context<Self>) {
        self.matches = matching(&self.all, &self.query);
        self.rewind();
        cx.notify();
    }

    fn show_mentions(&mut self) {
        self.matches = match self.tab {
            FILES => Vec::new(),
            _ => matching_secrets(&self.secrets, &self.query),
        };
        if self.tab != SECRETS {
            self.matches.extend(self.found.iter().cloned());
        }
    }

    // Secrets are here already, so only the tabs with files wait for the search.
    fn is_waiting(&self) -> bool {
        self.task.is_some() && !(self.kind == Kind::Mentions && self.tab == SECRETS)
    }

    // How many of the listed are secrets, when files can follow them: both get a heading then.
    fn headed_secrets(&self) -> Option<usize> {
        let secrets = (self.matches.iter())
            .take_while(|entry| matches!(entry, Entry::Secret(_)))
            .count();
        (self.tab == ALL && secrets > 0).then_some(secrets)
    }

    // Where an entry is in the list, among the headings.
    fn line_of(&self, ix: usize) -> usize {
        match self.headed_secrets() {
            Some(secrets) if ix >= secrets => ix + 2,
            Some(_) => ix + 1,
            None => ix,
        }
    }

    fn line_count(&self) -> usize {
        match self.matches.len() {
            0 => 0,
            count => self.line_of(count - 1) + 1,
        }
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        self.show_mentions();
        self.rewind();
        cx.notify();
        let Some((client, root)) = self.files.clone() else {
            return;
        };
        let query = self.query.clone();
        if (self.fruitless.as_ref()).is_some_and(|fruitless| query.starts_with(fruitless)) {
            self.task = None;
            return;
        }
        self.task = Some(cx.spawn(async move |this, cx| {
            if !query.is_empty() {
                cx.background_executor().timer(SEARCH_DELAY).await;
            }
            let search = cx.update(|cx| client.search_files(root, query.clone(), true, cx));
            let found = search.await.unwrap_or_else(|error| {
                tracing::debug!(%error, "couldn't search the project's files");
                FileMatches {
                    incomplete: true,
                    ..FileMatches::default()
                }
            });
            this.update(cx, |this, cx| {
                this.load = Load::Ready;
                this.truncated = found.truncated;
                this.incomplete = found.incomplete;
                this.fruitless = (found.matches.is_empty() && !found.incomplete).then_some(query);
                this.found = (found.matches.into_iter())
                    .map(|file| Entry::File(file.path))
                    .collect();
                if this.tab == SECRETS {
                    this.task = None;
                    cx.notify();
                    return;
                }
                this.show_mentions();
                this.arrived(cx);
            })
            .ok();
        }));
    }

    // What was pressed while it loaded applies to what it found.
    fn arrived(&mut self, cx: &mut Context<Self>) {
        let (steps, pick) = (self.pending_steps, self.pending_pick);
        self.task = None;
        self.rewind();
        if steps != 0 {
            self.step(steps, cx);
        }
        if pick {
            self.pick_selected(cx);
        }
        cx.notify();
    }

    // Like `pick_selected`, `false` with nothing to do it to: the key is the composer's then.
    fn step(&mut self, direction: isize, cx: &mut Context<Self>) -> bool {
        if self.is_waiting() {
            self.pending_steps += direction;
            return true;
        }
        let count = self.matches.len();
        if count == 0 {
            return false;
        }
        self.selected = (self.selected as isize + direction).rem_euclid(count as isize) as usize;
        // The first one brings its heading along.
        let line = match self.selected {
            0 => 0,
            selected => self.line_of(selected),
        };
        self.scroll.scroll_to_item(line, ScrollStrategy::Nearest);
        cx.notify();
        true
    }

    fn pick_selected(&mut self, cx: &mut Context<Self>) -> bool {
        if self.is_waiting() {
            self.pending_pick = true;
            return true;
        }
        let entry = self.matches.get(self.selected).cloned();
        let picked = entry.is_some();
        if let Some(entry) = entry {
            self.pick(entry, cx);
        }
        picked
    }

    fn pick(&mut self, entry: Entry, cx: &mut Context<Self>) {
        let Some(start) = self.start else {
            return;
        };
        let range = start..start + self.kind.sigil().len_utf8() + self.query.len();
        self.close(cx);
        cx.emit(Picked { entry, range });
    }

    fn switch_tab(&mut self, direction: isize, cx: &mut Context<Self>) {
        let tab = (self.tab as isize + direction).rem_euclid(TABS.len() as isize) as usize;
        self.show_tab(tab, cx);
    }

    fn show_tab(&mut self, tab: usize, cx: &mut Context<Self>) {
        if self.tab != tab {
            self.tab = tab;
            self.show_mentions();
            self.rewind();
            cx.notify();
        }
    }

    // Around the composer while the menu shows.
    pub(crate) fn handle_keys(&self, element: Div, cx: &mut Context<Self>) -> Div {
        let context = match self.kind {
            Kind::Mentions => MENTIONS,
            Kind::Commands | Kind::Skills => COMMANDS,
        };
        element
            .key_context(context)
            .on_action(cx.listener(|this, _: &NextEntry, _, cx| {
                if !this.step(1, cx) {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &PreviousEntry, _, cx| {
                if !this.step(-1, cx) {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &PickEntry, _, cx| {
                if !this.pick_selected(cx) {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &NextTab, _, cx| this.switch_tab(1, cx)))
            .on_action(cx.listener(|this, _: &PreviousTab, _, cx| this.switch_tab(-1, cx)))
            .on_action(cx.listener(|this, _: &CloseMenu, _, cx| this.close(cx)))
    }

    fn hint(&self) -> Option<SharedString> {
        let noun = self.kind.noun();
        if self.kind == Kind::Mentions && self.tab == SECRETS {
            return match (self.secrets.is_empty(), self.matches.is_empty()) {
                (true, _) => Some("No secrets yet, add them in the project’s settings".into()),
                (false, true) => Some("No matching secrets".into()),
                (false, false) => None,
            };
        }
        match &self.load {
            Load::Loading if self.kind == Kind::Mentions => Some("Searching…".into()),
            Load::Loading => Some(format!("Loading {noun}…").into()),
            Load::Failed(error) => Some(error.clone()),
            Load::Ready if self.incomplete => Some("Couldn’t search all folders".into()),
            Load::Ready if !self.matches.is_empty() => None,
            Load::Ready if self.kind != Kind::Mentions && self.all.is_empty() => {
                Some(format!("No {noun}").into())
            }
            Load::Ready => Some(format!("No matching {noun}").into()),
        }
    }

    // Over the composer's top edge, in up to `room`, with how much of it shows. Closing, it
    // shrinks away with what it last had.
    pub(crate) fn shelf(
        &mut self,
        shown: bool,
        joined: bool,
        room: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(Pixels, AnyElement)> {
        let hint = self.hint();
        let mentions = self.kind == Kind::Mentions;
        let headed = mentions && self.headed_secrets().is_some();
        let heading = mentions && self.tab == ALL && !headed && !self.matches.is_empty();
        let mut around = PADDING * 2.;
        if mentions {
            around += BORDER + TABS_HEIGHT;
        }
        if hint.is_some() {
            around += ROW;
        }
        if heading {
            around += HEADING;
        }
        let rows = ROW * self.line_count().min(ROWS) as f32;
        let list = rows.min((room - BORDER - around).max(ROW));
        let full = around + list;
        let height = (self.height).step(if shown { full } else { px(0.) }, window, cx);
        if height <= px(0.) {
            return None;
        }

        // Of all of them, so it holds still while the list narrows.
        self.names = (self.all.iter())
            .map(|entry| text_width(entry.label().into(), TextSize::Medium, window))
            .fold(px(0.), Pixels::max)
            .ceil()
            .min(NAMES);
        let line = |height: Pixels| {
            (div().flex_none().flex().items_center())
                .h(height)
                .px(px(8.))
        };
        let results = div()
            .flex_none()
            .flex()
            .flex_col()
            .p(PADDING)
            .children(hint.map(|hint| line(ROW).child(Text::new(hint).color(Color::Muted))))
            .when(heading, |this| {
                this.child(line(HEADING).child(heading_text(FILES)))
            })
            .when(!self.matches.is_empty(), |this| {
                this.child(
                    div()
                        .relative()
                        .h(list)
                        .child(self.list(cx))
                        .child(Scrollbar::vertical(&self.scroll.0.borrow().base_handle)),
                )
            });
        let content = div()
            .flex_none()
            .h(full)
            .flex()
            .flex_col()
            .child(results)
            .when(mentions, |this| this.child(self.tabs(cx)));
        // Aligned to the bottom, so the tabs hold still while the list above them resizes.
        let window_on_it = div()
            .h(height)
            .overflow_hidden()
            .flex()
            .flex_col()
            .justify_end()
            .child(content);
        let shelf = div()
            .debug_selector(|| "composer-menu".into())
            .absolute()
            .left_0()
            .right_0()
            .bottom(relative(1.))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .child(
                Shelf::new()
                    .tuck(SHELF_TUCK)
                    .joined(joined)
                    .child(window_on_it),
            );
        Some((height + BORDER, inert(shelf, !shown)))
    }

    fn list(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        uniform_list(
            "composer-menu-entries",
            self.line_count(),
            cx.processor(|this, range: Range<usize>, _, cx| {
                range.map(|line| this.line(line, cx)).collect()
            }),
        )
        .track_scroll(&self.scroll)
        .size_full()
    }

    fn line(&self, line: usize, cx: &Context<Self>) -> AnyElement {
        let heading = match self.headed_secrets() {
            None => return self.row(line, cx).into_any_element(),
            Some(_) if line == 0 => SECRETS,
            Some(secrets) if line <= secrets => return self.row(line - 1, cx).into_any_element(),
            Some(secrets) if line == secrets + 1 => FILES,
            Some(_) => return self.row(line - 2, cx).into_any_element(),
        };
        (div().h(ROW).flex().items_center().px(px(8.)))
            .child(heading_text(heading))
            .into_any_element()
    }

    fn row(&self, ix: usize, cx: &Context<Self>) -> impl IntoElement + use<> {
        let colors = &cx.theme().colors;
        let (hover, text) = (colors.hover, colors.text);
        let entry = &self.matches[ix];
        let selected = self.selected == ix && !self.is_waiting();
        let icon = match entry {
            Entry::File(_) => FileIcon::new(entry.name())
                .icon_size(IconSize::Small.px())
                .into_any_element(),
            Entry::Secret(_) => entry_icon(SECRET_ICON),
            Entry::Command(SlashCommand { icon, .. }) => entry_icon(*icon),
            Entry::Skill(_) => entry_icon(SKILL_ICON),
        };
        let name = div()
            .truncate()
            .text_color(if selected { text } else { Color::Soft.hsla(cx) })
            .group_hover(GROUP, move |style| style.text_color(text))
            .child(entry.label());
        let name = match entry {
            Entry::File(_) | Entry::Secret(_) => name.min_w_0(),
            Entry::Command(_) | Entry::Skill(_) => name.flex_none().w(self.names).mr(px(6.)),
        };
        div()
            .id(("composer-menu-entry", ix))
            .debug_selector(|| format!("composer-menu-entry-{ix}"))
            .group(GROUP)
            .h(ROW)
            .w_full()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(8.))
            .rounded(px(7.))
            .text_size(TextSize::Medium.px())
            .cursor_pointer()
            // While a search is on its way, what's shown isn't what a pick would take.
            .when(!self.is_waiting(), |row| {
                row.on_click(cx.listener(move |this, _, _, cx| {
                    this.selected = ix;
                    this.pick_selected(cx);
                }))
                .map(|row| match selected {
                    true => row.bg(hover),
                    false => row.hover(move |row| row.bg(hover.opacity(0.5))),
                })
            })
            .child(icon)
            .child(name)
            .children(entry.about().map(|about| {
                (div().flex_1().min_w_0()).child(
                    Text::new(about.to_owned())
                        .color(Color::Muted)
                        .truncate(true),
                )
            }))
            .children(entry.origin().map(|origin| {
                div()
                    .flex_none()
                    .ml_auto()
                    .child(Text::new(origin).size(TextSize::Small).color(Color::Faint))
            }))
    }

    fn tabs(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let colors = &cx.theme().colors;
        let soft = Color::Soft.hsla(cx);
        let files = self.found.len();
        let secrets = matching_secrets(&self.secrets, &self.query).len();
        let faint = |text: String| Text::new(text).size(TextSize::Small).color(Color::Faint);
        let tabs = TABS.into_iter().enumerate().map(|(ix, label)| {
            let active = self.tab == ix;
            let count = match ix {
                FILES => files,
                SECRETS => secrets,
                _ => files + secrets,
            };
            let more = if self.truncated && ix != SECRETS {
                "+"
            } else {
                ""
            };
            div()
                .id(label)
                .flex()
                .items_center()
                .gap(px(5.))
                .h_full()
                .text_size(TextSize::Medium.px())
                .cursor_pointer()
                .map(|tab| match active {
                    true => tab.text_color(colors.text),
                    false => (tab.text_color(colors.muted)).hover(move |tab| tab.text_color(soft)),
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.show_tab(ix, cx);
                }))
                .child(label)
                .child(faint(format!("{count}{more}")))
        });
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(14.))
            .h(TABS_HEIGHT + BORDER)
            .px(px(12.))
            .border_t_1()
            .border_color(colors.border)
            .children(tabs)
            .child(div().flex_1())
            .child(faint("Tab to switch".to_owned()))
    }
}

fn heading_text(tab: usize) -> Text {
    Text::new(TABS[tab])
        .size(TextSize::Small)
        .color(Color::Faint)
}

fn entry_icon(icon: IconName) -> AnyElement {
    Icon::new(icon)
        .icon_size(IconSize::Small)
        .color(Color::Muted)
        .into_any_element()
}

#[derive(Default)]
struct Resize {
    from: Pixels,
    to: Pixels,
    since: Option<Instant>,
}

impl Resize {
    fn step(&mut self, to: Pixels, window: &mut Window, cx: &App) -> Pixels {
        let now = Instant::now();
        if to != self.to {
            self.from = self.at(now);
            self.to = to;
            self.since = Some(now);
        }
        if cx.reduce_motion() || self.at(now) == self.to {
            self.since = None;
        } else {
            window.request_animation_frame();
        }
        self.at(now)
    }

    fn at(&self, now: Instant) -> Pixels {
        let Some(since) = self.since else {
            return self.to;
        };
        let t = now.duration_since(since).as_secs_f32() / SHELF_MOTION.as_secs_f32();
        match t < 1. {
            true => self.from + (self.to - self.from) * ease_out_cubic(t),
            false => self.to,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, path::Path, rc::Rc, sync::Arc};

    use client::{ClientInfo, ConnectionStatus, HostInfo, Transport, TransportError};
    use futures::{FutureExt, future::BoxFuture};
    use gpui::{AppContext, Render, TestAppContext, VisualTestContext};
    use host::{Host, HostConfig};
    use identity::Identity;
    use tempfile::TempDir;

    use super::*;

    const ROOM: Pixels = px(292.);

    #[derive(Default)]
    struct Sources {
        files: Option<(Client, FileRoot)>,
        secrets: Vec<String>,
        commands: Vec<SlashCommand>,
        skills: Option<Task<Result<Vec<Skill>, ClientError>>>,
    }

    // The menu over a composer 300px down the window.
    struct Bench {
        input: Entity<TextInput>,
        menu: Entity<ComposerMenu>,
        sources: Sources,
        log: Rc<RefCell<Vec<String>>>,
        _subscriptions: [Subscription; 3],
    }

    impl Bench {
        fn new(sources: Sources, window: &mut Window, cx: &mut Context<Self>) -> Self {
            let input = cx.new(|cx| {
                TextInput::new(window, cx)
                    .word_trigger('@')
                    .word_trigger('$')
                    .start_trigger('/')
            });
            let menu = cx.new(|cx| ComposerMenu::new(input.clone(), window, cx));
            let _subscriptions = [
                cx.observe(&menu, |_, _, cx| cx.notify()),
                cx.subscribe(&menu, |this, _, picked: &Picked, _| {
                    let Range { start, end } = picked.range;
                    let name = picked.entry.name();
                    this.log.borrow_mut().push(format!("{name} {start}..{end}"));
                }),
                cx.subscribe(&input, |this, _, event, cx| match event {
                    TextInputEvent::Submitted => this.log.borrow_mut().push("sent".into()),
                    TextInputEvent::WordTriggered { trigger, at } => {
                        let sources = &mut this.sources;
                        this.menu.update(cx, |menu, cx| match trigger {
                            '@' => {
                                let (files, secrets) = (&sources.files, &sources.secrets);
                                menu.open_mentions(*at, files.clone(), secrets.clone(), cx)
                            }
                            '/' => menu.open_commands(*at, sources.commands.clone(), cx),
                            _ => menu.open_skills(*at, sources.skills.take().unwrap(), cx),
                        })
                    }
                    _ => {}
                }),
            ];
            window.focus(&input.focus_handle(cx), cx);
            Self {
                input,
                menu,
                sources,
                log: Rc::default(),
                _subscriptions,
            }
        }
    }

    impl Render for Bench {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let shown = self.menu.read(cx).is_visible();
            let composer = self.menu.update(cx, |menu, cx| {
                let shelf = menu.shelf(shown, false, ROOM, window, cx);
                let composer = (div().relative())
                    .children(shelf.map(|(_, shelf)| shelf))
                    .child(self.input.clone());
                match shown {
                    true => menu.handle_keys(composer, cx),
                    false => composer,
                }
            });
            div().pt(px(300.)).child(composer)
        }
    }

    fn setup(cx: &mut TestAppContext) {
        cx.update(|cx| {
            settings::init_in_memory(Default::default(), Default::default(), cx);
            cx.set_global(theme::Theme::dark());
            ui::init(cx);
            init(cx);
            cx.set_reduce_motion(true);
        });
    }

    fn bench(sources: Sources, cx: &mut TestAppContext) -> (Entity<Bench>, &mut VisualTestContext) {
        let (bench, cx) = cx.add_window_view(|window, cx| Bench::new(sources, window, cx));
        cx.run_until_parked();
        (bench, cx)
    }

    fn log(bench: &Entity<Bench>, cx: &mut VisualTestContext) -> Vec<String> {
        bench.read_with(cx, |bench, _| bench.log.take())
    }

    fn visible(bench: &Entity<Bench>, cx: &mut VisualTestContext) -> bool {
        bench.read_with(cx, |bench, cx| bench.menu.read(cx).is_visible())
    }

    fn names(bench: &Entity<Bench>, cx: &mut VisualTestContext) -> Vec<String> {
        bench.read_with(cx, |bench, cx| {
            (bench.menu.read(cx).matches.iter())
                .map(|entry| entry.name().to_owned())
                .collect()
        })
    }

    fn slash(name: &'static str) -> SlashCommand {
        SlashCommand {
            name,
            description: "",
            icon: IconName::Layers,
            title: "",
            needs_conversation: false,
        }
    }

    fn skill(name: &str) -> Skill {
        Skill {
            name: name.into(),
            description: None,
            scope: SkillScope::User,
        }
    }

    fn commands() -> Sources {
        Sources {
            commands: vec![slash("compact"), slash("init")],
            ..Sources::default()
        }
    }

    #[test]
    fn prefix_matches_come_first() {
        let all = [
            Entry::Command(slash("recompact")),
            Entry::Skill(skill("Compact")),
            Entry::Command(slash("init")),
        ];
        let names = |query| -> Vec<_> {
            (matching(&all, query).iter())
                .map(|entry| entry.name().to_owned())
                .collect()
        };
        assert_eq!(names("COMP"), ["Compact", "recompact"]);
        assert_eq!(names(""), ["recompact", "Compact", "init"]);
        assert!(names("xyz").is_empty());
    }

    #[gpui::test]
    fn a_command_is_picked_with_enter_or_tab(cx: &mut TestAppContext) {
        setup(cx);
        let (bench, cx) = bench(commands(), cx);
        cx.simulate_input("/");
        cx.simulate_keystrokes("down down down enter");
        assert_eq!(log(&bench, cx), ["init 0..1"]);
        assert!(!visible(&bench, cx));
        cx.simulate_keystrokes("backspace");
        cx.simulate_input("/");
        cx.simulate_input("co");
        cx.simulate_keystrokes("tab");
        assert_eq!(log(&bench, cx), ["compact 0..3"]);
    }

    #[gpui::test]
    fn keys_pressed_while_skills_load_apply_once_they_are_in(cx: &mut TestAppContext) {
        setup(cx);
        let (send, receive) = futures::channel::oneshot::channel::<Vec<Skill>>();
        let load = cx.background_spawn(async move { Ok(receive.await.unwrap()) });
        let sources = Sources {
            skills: Some(load),
            ..Sources::default()
        };
        let (bench, cx) = bench(sources, cx);
        cx.simulate_input("$");
        cx.simulate_input("d");
        cx.simulate_keystrokes("down enter");
        assert!(log(&bench, cx).is_empty());
        send.send(vec![skill("deploy"), skill("pdf"), skill("docs")])
            .unwrap();
        cx.run_until_parked();
        assert_eq!(log(&bench, cx), ["docs 0..2"]);
    }

    struct InProcess(Arc<Host>);

    impl Transport for InProcess {
        fn connect(&self) -> BoxFuture<'static, Result<client::Connection, TransportError>> {
            let host::Connection { tx, rx } = self.0.connect();
            futures::future::ready(Ok(client::Connection { tx, rx })).boxed()
        }
    }

    // This device's host, with a project in each folder.
    async fn host_with(
        folders: &[&Path],
        cx: &mut TestAppContext,
    ) -> (TempDir, Vec<(Client, FileRoot)>) {
        // The host answers from its own threads.
        cx.executor().allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let identity = Identity::load_or_create_in(dir.path()).unwrap();
        let info = ClientInfo {
            device_id: identity.id(),
            name: "test".into(),
            version: "0.0.0".into(),
        };
        let host_info = HostInfo {
            id: identity.id(),
            name: "test host".into(),
            local: true,
        };
        let config = HostConfig::new(identity, dir.path().join("host.db"));
        let host = Arc::new(Host::start(config).unwrap());
        cx.update(|cx| client::init(host_info, InProcess(host), info, cx));
        let status = cx.update(|cx| Client::local(cx).status());
        cx.condition(&status, |status, _| {
            matches!(status, ConnectionStatus::Connected { .. })
        })
        .await;
        let mut roots = Vec::new();
        for folder in folders {
            let client = cx.update(|cx| Client::local(cx));
            let created = cx.update(|cx| client.create_project((*folder).into(), None, cx));
            let project = created.await.unwrap();
            let root = FileRoot {
                project_id: project.id,
                thread_id: None,
            };
            roots.push((client, root));
        }
        (dir, roots)
    }

    fn files(root: &(Client, FileRoot)) -> Sources {
        Sources {
            files: Some(root.clone()),
            ..Sources::default()
        }
    }

    async fn searched(bench: &Entity<Bench>, cx: &mut VisualTestContext) {
        cx.executor().advance_clock(SEARCH_DELAY);
        let menu = bench.read_with(cx, |bench, _| bench.menu.clone());
        cx.condition(&menu, |menu, _| menu.task.is_none()).await;
        cx.run_until_parked();
    }

    #[gpui::test]
    async fn only_the_open_project_is_searched(cx: &mut TestAppContext) {
        setup(cx);
        let project = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        std::fs::create_dir(project.path().join("src")).unwrap();
        for path in ["src/main.rs", "notes.md"] {
            std::fs::write(project.path().join(path), "").unwrap();
        }
        std::fs::write(other.path().join("other.rs"), "").unwrap();
        let (_host, roots) = host_with(&[project.path(), other.path()], cx).await;
        let (bench, cx) = bench(files(&roots[0]), cx);
        cx.simulate_input("@");
        searched(&bench, cx).await;
        assert_eq!(names(&bench, cx).len(), 2);
        cx.simulate_input("src");
        searched(&bench, cx).await;
        assert_eq!(names(&bench, cx), ["main.rs"]);

        cx.simulate_keystrokes("escape");
        bench.update(cx, |bench, _| bench.sources = files(&roots[1]));
        cx.simulate_input(" ");
        cx.simulate_input("@");
        searched(&bench, cx).await;
        assert_eq!(names(&bench, cx), ["other.rs"]);
    }
}
