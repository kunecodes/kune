use gpui::{
    App, AppContext, Context, Div, Entity, EventEmitter, Focusable, InteractiveElement,
    IntoElement, KeyBinding, MouseButton, ParentElement, Render, ScrollStrategy,
    StatefulInteractiveElement, Styled, UniformListScrollHandle, Window, actions, div,
    prelude::FluentBuilder, px, uniform_list,
};
use protocol::HarnessId;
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

const CLAUDE_CODE: &[SlashCommand] = &[
    SlashCommand {
        name: "compact",
        description: "Summarize the conversation to free up context",
        icon: IconName::Layers,
        title: "Compact conversation",
        needs_conversation: true,
    },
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

pub(crate) fn commands(harness: &HarnessId, conversation: bool) -> Vec<SlashCommand> {
    let all: &[SlashCommand] = if *harness == HarnessId::CLAUDE_CODE {
        CLAUDE_CODE
    } else {
        &[]
    };
    (all.iter())
        .filter(|command| conversation || !command.needs_conversation)
        .copied()
        .collect()
}

// A message starting with a command's `/name` runs it, so it shows as the command's pill.
pub(crate) fn leading(text: &str) -> Option<(std::ops::Range<usize>, SlashCommand)> {
    let name = text.strip_prefix('/')?.split(char::is_whitespace).next()?;
    let command = CLAUDE_CODE.iter().find(|command| command.name == name)?;
    Some((0..1 + name.len(), *command))
}

// Names starting with the query first, then ones containing it.
fn matching(commands: &[SlashCommand], query: &str) -> Vec<SlashCommand> {
    let query = query.trim().trim_start_matches('/').to_lowercase();
    let (mut starts, contains): (Vec<_>, Vec<_>) = (commands.iter())
        .filter(|command| command.name.contains(&query))
        .partition(|command| command.name.starts_with(&query));
    starts.extend(contains);
    starts.into_iter().copied().collect()
}

actions!(slash_menu, [NextCommand, PreviousCommand, CloseIfEmpty]);

pub(crate) fn init(cx: &mut App) {
    let context = Some("SlashMenu > TextInput");
    cx.bind_keys([
        KeyBinding::new("down", NextCommand, context),
        KeyBinding::new("up", PreviousCommand, context),
        KeyBinding::new("backspace", CloseIfEmpty, context),
    ]);
}

pub(crate) struct CommandPicked(pub SlashCommand);

impl EventEmitter<CommandPicked> for SlashMenu {}

pub(crate) struct SlashMenu {
    search: Entity<TextInput>,
    commands: Vec<SlashCommand>,
    matches: Vec<SlashCommand>,
    selected: usize,
    open: bool,
    focus_search: bool,
    scroll: UniformListScrollHandle,
}

impl SlashMenu {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            TextInput::new(window, cx)
                .placeholder("Search commands")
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
            commands: Vec::new(),
            matches: Vec::new(),
            selected: 0,
            open: false,
            focus_search: false,
            scroll: UniformListScrollHandle::new(),
        }
    }

    pub(crate) fn open(&mut self, commands: Vec<SlashCommand>, cx: &mut Context<Self>) {
        self.commands = commands;
        self.search.update(cx, |input, cx| input.set_text("", cx));
        self.open = true;
        self.focus_search = true;
        self.refresh(cx);
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.matches = matching(&self.commands, self.search.read(cx).value());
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
        let Some(&command) = self.matches.get(self.selected) else {
            return;
        };
        self.close(cx);
        cx.emit(CommandPicked(command));
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        cx.notify();
    }

    fn results(&self, window: &Window, cx: &Context<Self>) -> Div {
        let area = div()
            .border_t_1()
            .border_color(cx.theme().colors.border)
            .pt(px(4.));
        let count = self.matches.len();
        if count == 0 {
            return area.child(
                div().px(px(8.)).py(px(6.)).child(
                    Text::new("No matching commands")
                        .size(TextSize::Small)
                        .color(Color::Muted),
                ),
            );
        }
        let list = uniform_list(
            "slash-commands",
            count,
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                range
                    .map(|i| command_row(i, this.matches[i], this.selected, cx))
                    .collect()
            }),
        )
        .track_scroll(&self.scroll)
        .size_full();
        area.child(
            div()
                .relative()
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
            .key_context("SlashMenu")
            .on_action(cx.listener(|this, _: &CloseIfEmpty, _, cx| {
                if this.search.read(cx).value().is_empty() {
                    this.close(cx);
                } else {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &NextCommand, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &PreviousCommand, _, cx| this.step(-1, cx)))
            .flex()
            .flex_col()
            .w(px(438.))
            .max_w(window.viewport_size().width - px(20.))
            .p(px(4.))
            .gap(px(4.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .px(px(10.))
                    .h(px(32.))
                    .child(Text::new("/").color(Color::Muted))
                    .child(div().flex_1().min_w_0().child(self.search.clone())),
            )
            .child(self.results(window, cx))
    }
}

impl Render for SlashMenu {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let menu = cx.entity();
        let state = menu.clone();
        Popover::new("slash-menu")
            .side(Side::Top)
            .offset(px(8.))
            .open(self.open)
            .on_open_change(move |open, _, cx| {
                if !open {
                    state.update(cx, SlashMenu::close);
                }
            })
            .content(move |window, cx| menu.update(cx, |menu, cx| menu.panel(window, cx)))
    }
}

fn command_row(
    index: usize,
    command: SlashCommand,
    selected: usize,
    cx: &Context<SlashMenu>,
) -> impl IntoElement + use<> {
    let hover = cx.theme().colors.hover;
    div()
        .id(("slash-command", index))
        .debug_selector(|| format!("slash-command-{index}"))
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
                .child(Icon::new(command.icon).size(px(16.)).color(Color::Muted))
                .child(Text::new(format!("/{}", command.name)).size(TextSize::Small)),
        )
        .child(
            div().flex_1().min_w_0().child(
                Text::new(command.description)
                    .size(TextSize::Small)
                    .color(Color::Muted)
                    .truncate(true),
            ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(name: &'static str) -> SlashCommand {
        SlashCommand {
            name,
            description: "",
            icon: IconName::Layers,
            title: "",
            needs_conversation: false,
        }
    }

    #[test]
    fn claude_code_offers_compact_once_there_is_a_conversation_and_the_rest_always() {
        let names = |conversation| -> Vec<_> {
            (commands(&HarnessId::CLAUDE_CODE, conversation).iter())
                .map(|command| command.name)
                .collect()
        };
        let reviews = ["code-review", "simplify", "security-review"];
        assert_eq!(names(true), [&["compact", "init"][..], &reviews].concat());
        assert_eq!(names(false), [&["init"][..], &reviews].concat());
        assert!(commands(&HarnessId::CODEX, true).is_empty());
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
    }

    #[test]
    fn prefix_matches_come_first() {
        let all = [command("recompact"), command("compact"), command("init")];
        let names = |query| -> Vec<_> {
            (matching(&all, query).iter())
                .map(|command| command.name)
                .collect()
        };
        assert_eq!(names("comp"), ["compact", "recompact"]);
        assert_eq!(names("/COMP"), ["compact", "recompact"]);
        assert_eq!(names(""), ["recompact", "compact", "init"]);
        assert!(names("xyz").is_empty());
    }

    fn setup(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            settings::init_in_memory(Default::default(), Default::default(), cx);
            cx.set_global(theme::Theme::dark());
            ui::init(cx);
            init(cx);
        });
    }

    #[gpui::test]
    fn enter_picks_the_selected_command(cx: &mut gpui::TestAppContext) {
        setup(cx);
        let (menu, cx) = cx.add_window_view(SlashMenu::new);
        let picked = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        cx.update(|_, cx| {
            let picked = picked.clone();
            cx.subscribe(&menu, move |_, event: &CommandPicked, _| {
                picked.borrow_mut().push(event.0.name)
            })
            .detach();
        });
        let all = vec![command("compact"), command("init")];
        menu.update(cx, |menu, cx| menu.open(all.clone(), cx));
        cx.run_until_parked();
        cx.simulate_keystrokes("down down down enter");
        assert_eq!(*picked.borrow(), ["init"]);
        assert!(!menu.read_with(cx, |menu, _| menu.open));

        menu.update(cx, |menu, cx| menu.open(all, cx));
        cx.run_until_parked();
        cx.simulate_input("xyz");
        cx.simulate_keystrokes("enter");
        assert!(menu.read_with(cx, |menu, _| menu.open));
        cx.simulate_keystrokes("backspace backspace backspace");
        cx.simulate_keystrokes("backspace");
        assert!(!menu.read_with(cx, |menu, _| menu.open));
        assert_eq!(*picked.borrow(), ["init"]);
    }
}
