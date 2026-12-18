use std::ops::Range;

use client::ClientError;
use gpui::{
    App, AppContext, Context, Div, Entity, EventEmitter, Focusable, InteractiveElement,
    IntoElement, KeyBinding, MouseButton, ParentElement, Render, ScrollStrategy, SharedString,
    StatefulInteractiveElement, Styled, Task, UniformListScrollHandle, Window, actions, div,
    prelude::FluentBuilder, px, uniform_list,
};
use protocol::{HarnessId, Skill, SkillScope};
use theme::ActiveTheme;
use ui::{
    Color, Icon, IconName, Popover, Scrollbar, Side, Text, TextInput, TextInputEvent, TextSize,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SlashCommand {
    pub name: &'static str,
    pub description: &'static str,
    pub icon: IconName,
    // A new thread's title when its first message is just the command.
    pub title: &'static str,
    // Only in a thread that has something in it.
    pub needs_conversation: bool,
}

const COMPACT: SlashCommand = SlashCommand {
    name: "compact",
    description: "Summarize the conversation to free up context",
    icon: IconName::Layers,
    title: "Compact conversation",
    needs_conversation: true,
};

const CLAUDE_CODE: &[SlashCommand] = &[
    COMPACT,
    SlashCommand {
        name: "init",
        description: "Write a CLAUDE.md guide for this project",
        icon: IconName::DocumentAdd,
        title: "Set up CLAUDE.md",
        needs_conversation: false,
    },
    SlashCommand {
        name: "code-review",
        description: "Review the current changes for bugs",
        icon: IconName::CodeScan,
        title: "Code review",
        needs_conversation: false,
    },
    SlashCommand {
        name: "simplify",
        description: "Clean up the changed code and apply the fixes",
        icon: IconName::MagicStick,
        title: "Simplify changes",
        needs_conversation: false,
    },
    SlashCommand {
        name: "security-review",
        description: "Check the branch's changes for security issues",
        icon: IconName::ShieldKeyhole,
        title: "Security review",
        needs_conversation: false,
    },
];

const CODEX: &[SlashCommand] = &[
    COMPACT,
    SlashCommand {
        name: "init",
        description: "Write an AGENTS.md guide for this project",
        icon: IconName::DocumentAdd,
        title: "Set up AGENTS.md",
        needs_conversation: false,
    },
    SlashCommand {
        name: "review",
        description: "Review the current changes for bugs, or what you describe",
        icon: IconName::CodeScan,
        title: "Code review",
        needs_conversation: false,
    },
];

pub(crate) const SKILL_ICON: IconName = IconName::LightbulbBolt;

fn all(harness: &HarnessId) -> &'static [SlashCommand] {
    match harness {
        id if *id == HarnessId::CLAUDE_CODE => CLAUDE_CODE,
        id if *id == HarnessId::CODEX => CODEX,
        _ => &[],
    }
}

pub(crate) fn commands(harness: &HarnessId, conversation: bool) -> Vec<SlashCommand> {
    (all(harness).iter())
        .filter(|command| conversation || !command.needs_conversation)
        .copied()
        .collect()
}

// A message starting with a command's `/name` runs it, so it shows as the command's pill.
// Any harness's: the pill only needs its name and icon.
pub(crate) fn leading(text: &str) -> Option<(Range<usize>, SlashCommand)> {
    let name = text.strip_prefix('/')?.split(char::is_whitespace).next()?;
    let command = (CLAUDE_CODE.iter().chain(CODEX)).find(|command| command.name == name)?;
    Some((0..1 + name.len(), *command))
}

// The harness's own command a message starts with.
pub(crate) fn leading_for(harness: &HarnessId, text: &str) -> Option<(Range<usize>, SlashCommand)> {
    let name = text.strip_prefix('/')?.split(char::is_whitespace).next()?;
    let command = all(harness).iter().find(|command| command.name == name)?;
    Some((0..1 + name.len(), *command))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Entry {
    Command(SlashCommand),
    Skill(Skill),
}

impl Entry {
    fn name(&self) -> &str {
        match self {
            Entry::Command(command) => command.name,
            Entry::Skill(skill) => &skill.name,
        }
    }

    fn description(&self) -> Option<&str> {
        match self {
            Entry::Command(command) => Some(command.description),
            Entry::Skill(skill) => skill.description.as_deref(),
        }
    }

    fn icon(&self) -> IconName {
        match self {
            Entry::Command(command) => command.icon,
            Entry::Skill(_) => SKILL_ICON,
        }
    }

    fn scope(&self) -> Option<&'static str> {
        match self {
            Entry::Skill(skill) => match skill.scope {
                SkillScope::User => Some("Personal"),
                SkillScope::Project => Some("Project"),
                SkillScope::Unknown => None,
            },
            Entry::Command(_) => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Commands,
    Skills,
}

impl Kind {
    pub(crate) fn sigil(self) -> char {
        match self {
            Kind::Commands => '/',
            Kind::Skills => '$',
        }
    }

    fn noun(self) -> &'static str {
        match self {
            Kind::Commands => "commands",
            Kind::Skills => "skills",
        }
    }
}

// Names starting with the query first, then ones containing it.
fn matching(entries: &[Entry], query: &str, sigil: char) -> Vec<Entry> {
    let query = query.trim().trim_start_matches(sigil).to_lowercase();
    let (mut starts, contains): (Vec<_>, Vec<_>) = (entries.iter())
        .filter(|entry| entry.name().to_lowercase().contains(&query))
        .partition(|entry| entry.name().to_lowercase().starts_with(&query));
    starts.extend(contains);
    starts.into_iter().cloned().collect()
}

actions!(command_menu, [NextEntry, PreviousEntry, CloseIfEmpty]);

pub(crate) fn init(cx: &mut App) {
    let context = Some("CommandMenu > TextInput");
    cx.bind_keys([
        KeyBinding::new("down", NextEntry, context),
        KeyBinding::new("up", PreviousEntry, context),
        KeyBinding::new("backspace", CloseIfEmpty, context),
    ]);
}

pub(crate) enum MenuEvent {
    Picked(Entry),
    // Closed by escape or a click outside, with what the search had.
    Dismissed { kind: Kind, query: String },
}

impl EventEmitter<MenuEvent> for CommandMenu {}

pub(crate) struct CommandMenu {
    search: Entity<TextInput>,
    kind: Kind,
    // `None` while loading.
    entries: Option<Result<Vec<Entry>, SharedString>>,
    matches: Vec<Entry>,
    selected: usize,
    open: bool,
    focus_search: bool,
    scroll: UniformListScrollHandle,
    load: Option<Task<()>>,
}

impl CommandMenu {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            TextInput::new(window, cx)
                .bordered(false)
                .filled(false)
                .padding_x(px(0.))
        });
        cx.subscribe(&search, |this, _, event: &TextInputEvent, cx| {
            if this.open {
                match event {
                    TextInputEvent::Changed => this.refresh(cx),
                    TextInputEvent::Submitted => this.confirm(cx),
                    _ => {}
                }
            }
        })
        .detach();
        Self {
            search,
            kind: Kind::Commands,
            entries: None,
            matches: Vec::new(),
            selected: 0,
            open: false,
            focus_search: false,
            scroll: UniformListScrollHandle::new(),
            load: None,
        }
    }

    pub(crate) fn open_commands(&mut self, commands: Vec<SlashCommand>, cx: &mut Context<Self>) {
        let entries = commands.into_iter().map(Entry::Command).collect();
        self.open(Kind::Commands, Some(Ok(entries)), cx);
    }

    pub(crate) fn open_skills(
        &mut self,
        load: Task<Result<Vec<Skill>, ClientError>>,
        cx: &mut Context<Self>,
    ) {
        self.open(Kind::Skills, None, cx);
        self.load = Some(cx.spawn(async move |this, cx| {
            let loaded = match load.await {
                Ok(skills) => Ok(skills.into_iter().map(Entry::Skill).collect()),
                Err(error) => {
                    tracing::warn!(%error, "couldn't list the skills");
                    Err("Couldn’t load skills".into())
                }
            };
            this.update(cx, |this, cx| {
                this.entries = Some(loaded);
                this.load = None;
                this.refresh(cx);
            })
            .ok();
        }));
    }

    fn open(
        &mut self,
        kind: Kind,
        entries: Option<Result<Vec<Entry>, SharedString>>,
        cx: &mut Context<Self>,
    ) {
        self.kind = kind;
        self.entries = entries;
        self.load = None;
        self.search.update(cx, |input, cx| {
            input.set_placeholder(format!("Search {}", kind.noun()), cx);
            input.set_text("", cx);
        });
        self.open = true;
        self.focus_search = true;
        self.refresh(cx);
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.matches = match &self.entries {
            Some(Ok(entries)) => matching(entries, self.search.read(cx).value(), self.kind.sigil()),
            _ => Vec::new(),
        };
        self.selected = 0;
        self.scroll = UniformListScrollHandle::new();
        cx.notify();
    }

    fn step(&mut self, direction: isize, cx: &mut Context<Self>) {
        let count = self.matches.len();
        if count == 0 {
            return;
        }
        self.selected = (self.selected as isize + direction).rem_euclid(count as isize) as usize;
        self.scroll
            .scroll_to_item(self.selected, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        let Some(entry) = self.matches.get(self.selected).cloned() else {
            return;
        };
        self.close(cx);
        cx.emit(MenuEvent::Picked(entry));
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        self.load = None;
        cx.notify();
    }

    fn dismiss(&mut self, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        self.close(cx);
        let query = self.search.read(cx).value().to_string();
        cx.emit(MenuEvent::Dismissed {
            kind: self.kind,
            query,
        });
    }

    fn results(&self, window: &Window, cx: &Context<Self>) -> Div {
        let area = div()
            .flex()
            .flex_col()
            .min_h_0()
            .border_t_1()
            .border_color(cx.theme().colors.border)
            .pt(px(4.));
        let count = self.matches.len();
        if count == 0 {
            let noun = self.kind.noun();
            let hint: SharedString = match &self.entries {
                None => format!("Loading {noun}…").into(),
                Some(Err(error)) => error.clone(),
                Some(Ok(entries)) if entries.is_empty() => format!("No {noun}").into(),
                Some(Ok(_)) => format!("No matching {noun}").into(),
            };
            return area.child(
                div()
                    .px(px(8.))
                    .py(px(6.))
                    .child(Text::new(hint).size(TextSize::Small).color(Color::Muted)),
            );
        }
        let list = uniform_list(
            "command-menu-entries",
            count,
            cx.processor(|this, range: Range<usize>, _, cx| {
                let sigil = this.kind.sigil();
                range
                    .map(|i| entry_row(i, &this.matches[i], sigil, this.selected, cx))
                    .collect()
            }),
        )
        .track_scroll(&self.scroll)
        .size_full();
        area.child(
            div()
                .relative()
                .min_h_0()
                .h(px(28. * count.min(10) as f32).min(window.viewport_size().height * 0.45))
                .child(list)
                .child(Scrollbar::vertical(&self.scroll.0.borrow().base_handle)),
        )
    }

    fn panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        if std::mem::take(&mut self.focus_search) {
            window.focus(&self.search.focus_handle(cx), cx);
        }
        div()
            .key_context("CommandMenu")
            .on_action(cx.listener(|this, _: &CloseIfEmpty, _, cx| {
                if this.search.read(cx).value().is_empty() {
                    this.close(cx);
                } else {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &NextEntry, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &PreviousEntry, _, cx| this.step(-1, cx)))
            .flex()
            .flex_col()
            .min_h_0()
            .w(px(438.))
            .max_w(window.viewport_size().width - px(20.))
            .p(px(4.))
            .gap(px(4.))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .px(px(10.))
                    .h(px(32.))
                    .child(Text::new(self.kind.sigil().to_string()).color(Color::Muted))
                    .child(div().flex_1().min_w_0().child(self.search.clone())),
            )
            .child(self.results(window, cx))
    }
}

impl Render for CommandMenu {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let menu = cx.entity();
        let state = menu.clone();
        Popover::new("command-menu")
            .side(Side::Top)
            .offset(px(8.))
            .fit(true)
            .open(self.open)
            .on_open_change(move |open, _, cx| {
                if !open {
                    state.update(cx, CommandMenu::dismiss);
                }
            })
            .content(move |window, cx| menu.update(cx, |menu, cx| menu.panel(window, cx)))
    }
}

fn entry_row(
    index: usize,
    entry: &Entry,
    sigil: char,
    selected: usize,
    cx: &Context<CommandMenu>,
) -> impl IntoElement + use<> {
    let hover = cx.theme().colors.hover;
    let description = entry.description().map(str::to_owned);
    div()
        .id(("command-menu-entry", index))
        .debug_selector(|| format!("command-menu-entry-{index}"))
        .h(px(28.))
        .w_full()
        .flex()
        .items_center()
        .gap(px(10.))
        .px(px(8.))
        .rounded(px(4.))
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .on_click(cx.listener(move |menu, _, _, cx| {
            if menu.open {
                menu.selected = index;
                menu.confirm(cx);
            }
        }))
        .map(|row| {
            if selected == index {
                row.bg(hover)
            } else {
                row.hover(move |row| row.bg(hover.opacity(0.5)))
            }
        })
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(7.))
                .child(Icon::new(entry.icon()).size(px(16.)).color(Color::Muted))
                .child(Text::new(format!("{sigil}{}", entry.name())).size(TextSize::Small)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .when_some(description, |this, description| {
                    this.child(
                        Text::new(description)
                            .size(TextSize::Small)
                            .color(Color::Muted)
                            .truncate(true),
                    )
                }),
        )
        .when_some(entry.scope(), |row, scope| {
            row.child(
                div()
                    .flex_none()
                    .child(Text::new(scope).size(TextSize::XSmall).color(Color::Muted)),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn compact_is_offered_once_there_is_a_conversation_and_the_rest_always() {
        let names = |harness, conversation| -> Vec<_> {
            (commands(&harness, conversation).iter())
                .map(|command| command.name)
                .collect()
        };
        let reviews = ["code-review", "simplify", "security-review"];
        let claude = |conversation| names(HarnessId::CLAUDE_CODE, conversation);
        assert_eq!(claude(true), [&["compact", "init"][..], &reviews].concat());
        assert_eq!(claude(false), [&["init"][..], &reviews].concat());
        assert_eq!(names(HarnessId::CODEX, true), ["compact", "init", "review"]);
        assert_eq!(names(HarnessId::CODEX, false), ["init", "review"]);
        assert!(names(HarnessId::RAW_PTY, true).is_empty());
    }

    #[test]
    fn a_leading_command_name_is_its_command() {
        let leading = |text| leading(text).map(|(range, command)| (range, command.name));
        assert_eq!(leading("/compact"), Some((0..8, "compact")));
        assert_eq!(leading("/compact keep the plan"), Some((0..8, "compact")));
        assert_eq!(leading("/init"), Some((0..5, "init")));
        assert_eq!(leading("/code-review 123"), Some((0..12, "code-review")));
        assert_eq!(leading("/compacting"), None);
        assert_eq!(leading("/usr/bin"), None);
        assert_eq!(leading("see /compact"), None);
        assert_eq!(leading("/review auth"), Some((0..7, "review")));
    }

    #[test]
    fn a_harness_runs_only_its_own_commands() {
        let title = |harness, text| leading_for(&harness, text).map(|(_, command)| command.title);
        assert_eq!(
            title(HarnessId::CLAUDE_CODE, "/init"),
            Some("Set up CLAUDE.md")
        );
        assert_eq!(title(HarnessId::CODEX, "/init"), Some("Set up AGENTS.md"));
        assert_eq!(title(HarnessId::CODEX, "/code-review"), None);
        assert_eq!(title(HarnessId::CLAUDE_CODE, "/review"), None);
    }

    #[test]
    fn prefix_matches_come_first() {
        let all = [
            Entry::Command(slash("recompact")),
            Entry::Skill(skill("Compact")),
            Entry::Command(slash("init")),
        ];
        let names = |query, sigil| -> Vec<_> {
            (matching(&all, query, sigil).iter())
                .map(|entry| entry.name().to_owned())
                .collect()
        };
        assert_eq!(names("comp", '/'), ["Compact", "recompact"]);
        assert_eq!(names("/COMP", '/'), ["Compact", "recompact"]);
        assert_eq!(names("$comp", '$'), ["Compact", "recompact"]);
        assert_eq!(names("", '/'), ["recompact", "Compact", "init"]);
        assert!(names("xyz", '/').is_empty());
    }

    fn setup(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            settings::init_in_memory(Default::default(), Default::default(), cx);
            cx.set_global(theme::Theme::dark());
            ui::init(cx);
            init(cx);
        });
    }

    type Events = std::rc::Rc<std::cell::RefCell<Vec<String>>>;

    fn record(menu: &Entity<CommandMenu>, cx: &mut gpui::VisualTestContext) -> Events {
        let events = Events::default();
        cx.update(|_, cx| {
            let events = events.clone();
            cx.subscribe(menu, move |_, event: &MenuEvent, _| {
                events.borrow_mut().push(match event {
                    MenuEvent::Picked(entry) => format!("picked {}", entry.name()),
                    MenuEvent::Dismissed { kind, query } => {
                        format!("dismissed {}{query}", kind.sigil())
                    }
                })
            })
            .detach();
        });
        events
    }

    #[gpui::test]
    fn enter_picks_the_selected_command(cx: &mut gpui::TestAppContext) {
        setup(cx);
        let (menu, cx) = cx.add_window_view(CommandMenu::new);
        let events = record(&menu, cx);
        let all = vec![slash("compact"), slash("init")];
        menu.update(cx, |menu, cx| menu.open_commands(all.clone(), cx));
        cx.run_until_parked();
        cx.simulate_keystrokes("down down down enter");
        assert_eq!(*events.borrow(), ["picked init"]);
        assert!(!menu.read_with(cx, |menu, _| menu.open));

        menu.update(cx, |menu, cx| menu.open_commands(all, cx));
        cx.run_until_parked();
        cx.simulate_input("xyz");
        cx.simulate_keystrokes("enter");
        assert!(menu.read_with(cx, |menu, _| menu.open));
        cx.simulate_keystrokes("backspace backspace backspace");
        cx.simulate_keystrokes("backspace");
        assert!(!menu.read_with(cx, |menu, _| menu.open));
        assert_eq!(*events.borrow(), ["picked init"]);
    }

    #[gpui::test]
    fn skills_load_then_filter_and_escape_hands_back_the_query(cx: &mut gpui::TestAppContext) {
        setup(cx);
        let (menu, cx) = cx.add_window_view(CommandMenu::new);
        let events = record(&menu, cx);
        let (send, receive) = futures::channel::oneshot::channel::<Vec<Skill>>();
        menu.update(cx, |menu, cx| {
            let load = cx.background_spawn(async move { Ok(receive.await.unwrap()) });
            menu.open_skills(load, cx)
        });
        cx.run_until_parked();
        assert!(menu.read_with(cx, |menu, _| menu.entries.is_none()));
        send.send(vec![skill("deploy"), skill("pdf")]).unwrap();
        cx.run_until_parked();
        cx.simulate_input("pd");
        cx.simulate_keystrokes("enter");
        assert_eq!(*events.borrow(), ["picked pdf"]);

        menu.update(cx, |menu, cx| {
            menu.open_skills(Task::ready(Ok(vec![skill("deploy")])), cx)
        });
        cx.run_until_parked();
        cx.simulate_input("5");
        cx.simulate_keystrokes("escape");
        assert_eq!(*events.borrow(), ["picked pdf", "dismissed $5"]);
        assert!(!menu.read_with(cx, |menu, _| menu.open));
    }
}
