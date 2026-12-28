use std::{rc::Rc, time::Duration};

use gpui::{
    AnyElement, App, InteractiveElement, IntoElement, ParentElement, RenderOnce, SharedString,
    StatefulInteractiveElement, Styled, Transformation, Window, div, ease_out_quint, px, radians,
};
use keymap::Command;
use theme::ActiveTheme;
use ui::{
    AnimatedHeight, Color, Divider, Icon, IconName, IconSize, Kbd, Presence, ShortcutInput, Text,
    inert,
};

use crate::{
    categories::{Item, ResetDot, row_with_reset},
    view::CARD_PADDING,
};

// Commands come in the order the crates register them. Groups that aren't here go last.
const GROUPS: &[&str] = &[
    "General", "Threads", "Tabs", "Panels", "Projects", "Files", "Terminal",
];

const FOLD: Duration = Duration::from_millis(180);

fn sorted(cx: &App) -> Vec<&Command> {
    let mut commands: Vec<_> = (keymap::commands(cx).iter())
        .filter(|command| command.shows_in_settings())
        .collect();
    commands.sort_by_key(|command| {
        let group = command.group_label().map_or("", |group| group);
        (GROUPS.iter().position(|&known| known == group)).unwrap_or(GROUPS.len())
    });
    commands
}

// Every shortcut on its own, for the search.
pub(crate) fn shortcuts(cx: &App) -> Vec<Item> {
    sorted(cx).into_iter().map(shortcut_item).collect()
}

pub(crate) fn items(cx: &App) -> Vec<Item> {
    let commands = sorted(cx);
    let runs =
        commands.chunk_by(|a, b| a.fold_label().is_some() && a.fold_label() == b.fold_label());
    runs.map(|run| match run[0].fold_label() {
        Some(label) => fold_item(label.clone(), run),
        None => shortcut_item(run[0]),
    })
    .collect()
}

fn shortcut_item(command: &Command) -> Item {
    let name = command.name();
    let keywords = ["shortcut", "keybinding", "hotkey", name]
        .into_iter()
        .map(SharedString::from)
        .chain(command.description_text().cloned())
        .chain(command.group_label().cloned())
        .chain(command.default_shortcut().cloned())
        .collect();
    Item::build(command.label().clone(), keywords, move |cx| {
        shortcut_row(name, cx)
    })
    .in_section(command.group_label().cloned())
}

fn shortcut_row(name: &'static str, cx: &App) -> AnyElement {
    let Some(command) = keymap::command(name, cx) else {
        return div().into_any_element();
    };
    let keys = command.keys(cx);
    let invalid = keys
        .as_ref()
        .is_some_and(|keys| !keymap::is_valid(keys, cx));
    let conflicts: Vec<_> = keymap::conflicts(name, cx)
        .into_iter()
        .map(|other| other.label().to_string())
        .collect();
    let description = if invalid {
        ("Not a valid shortcut".into(), Color::Danger)
    } else if !conflicts.is_empty() {
        (
            format!("Also used by {}", conflicts.join(", ")).into(),
            Color::Warning,
        )
    } else {
        (
            command.description_text().cloned().unwrap_or_default(),
            Color::Muted,
        )
    };
    let reset = ResetDot {
        id: name.into(),
        modified: command.is_modified(cx),
        on_reset: Rc::new(move |cx| keymap::reset(name, cx)),
    };

    row_with_reset(
        command.label().clone(),
        description,
        Some(reset.into_any_element()),
        ShortcutInput::new(SharedString::from(format!("settings-shortcut-{name}")))
            .value(keys)
            .on_change(move |keys, _, cx| keymap::set_keys(name, keys.as_deref(), cx)),
    )
}

fn fold_item(label: SharedString, commands: &[&Command]) -> Item {
    let names: Rc<[_]> = commands.iter().map(|command| command.name()).collect();
    let mut item = Item::build(label.clone(), Vec::new(), move |_| {
        ShortcutFold {
            label: label.clone(),
            names: names.clone(),
        }
        .into_any_element()
    })
    .in_section(commands[0].group_label().cloned());
    item.bleeds = true;
    item
}

// One row for shortcuts that are alike, which opens onto them.
#[derive(IntoElement)]
struct ShortcutFold {
    label: SharedString,
    names: Rc<[&'static str]>,
}

impl RenderOnce for ShortcutFold {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = |what: &str| SharedString::from(format!("settings-fold-{what}-{}", self.label));
        let commands: Vec<_> = (self.names.iter())
            .filter_map(|name| keymap::command(name, cx))
            .collect();
        let (Some(first), Some(last)) = (commands.first(), commands.last()) else {
            return div();
        };
        let changed = commands.iter().any(|command| {
            command.is_modified(cx) || !keymap::conflicts(command.name(), cx).is_empty()
        });
        let description = format!("{} to {}", first.label(), last.label());
        // Changed ones may not follow on from each other.
        let range = (first.keys(cx).zip(last.keys(cx))).filter(|_| !changed);

        // Starts open when there's something in it to see.
        let state = window.use_keyed_state(id("open"), cx, |_, _| {
            let mut presence = Presence::with_timing(FOLD, FOLD, |t| ease_out_quint()(t));
            presence.snap(changed);
            (changed, presence)
        });
        let (open, shown) = state.update(cx, |(open, presence), cx| {
            (*open, presence.step(*open, window, cx))
        });

        let hover = cx.theme().colors.hover;
        let keys = range.map(|(first, last)| {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(Kbd::new(first))
                .child(Text::new("to").color(Color::Muted))
                .child(Kbd::new(last))
        });
        let chevron = Icon::new(IconName::ChevronRight)
            .icon_size(IconSize::Small)
            .color(Color::Muted)
            .transform(Transformation::rotate(radians(
                std::f32::consts::FRAC_PI_2 * shown,
            )));
        let control = div()
            .flex()
            .items_center()
            .gap(px(12.))
            .children(keys)
            .child(chevron);
        let header = div()
            .id(id("row"))
            .px(CARD_PADDING)
            .cursor_pointer()
            .hover(move |style| style.bg(hover.opacity(0.5)))
            .on_click(move |_, _, cx| {
                state.update(cx, |(open, _), cx| {
                    *open = !*open;
                    cx.notify();
                })
            })
            .child(row_with_reset(
                self.label.clone(),
                (description.into(), Color::Muted),
                None,
                control,
            ));
        let rows = (open || shown > 0.).then(|| {
            let rows = self.names.iter().map(|name| {
                div()
                    .child(Divider::horizontal())
                    .child(div().px(CARD_PADDING).child(shortcut_row(name, cx)))
            });
            let rows = div().flex().flex_col().children(rows);
            AnimatedHeight::shown(id("rows"), shown, inert(rows, !open))
        });
        div().flex().flex_col().child(header).children(rows)
    }
}
