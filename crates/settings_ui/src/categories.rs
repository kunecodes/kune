use std::path::Path;

use gpui::{
    AnyElement, App, FontWeight, IntoElement, ParentElement, SharedString, Styled, div, px,
};
use settings::Settings;
use theme::Theme;
use ui::{Button, Color, IconName, Select, SelectOption, Text, TextSize};

/// A heading in the sidebar and the categories under it.
pub(crate) struct Group {
    pub label: &'static str,
    pub categories: &'static [Category],
    /// Shown in debug builds only.
    pub dev_only: bool,
}

const GROUPS: &[Group] = &[
    Group {
        label: "Interface",
        categories: &[Category::Appearance],
        dev_only: false,
    },
    Group {
        label: "Developer",
        categories: &[Category::Files],
        dev_only: true,
    },
];

/// The groups this build shows.
pub(crate) fn groups() -> impl Iterator<Item = &'static Group> {
    GROUPS
        .iter()
        .filter(|group| !group.dev_only || cfg!(debug_assertions))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Category {
    Appearance,
    Files,
}

impl Category {
    pub fn all() -> impl Iterator<Item = Category> {
        groups().flat_map(|group| group.categories.iter().copied())
    }

    pub fn label(self) -> &'static str {
        match self {
            Category::Appearance => "Appearance",
            Category::Files => "Files",
        }
    }

    pub fn icon(self) -> IconName {
        match self {
            Category::Appearance => IconName::Palette,
            Category::Files => IconName::Folder,
        }
    }

    pub fn items(self) -> &'static [Item] {
        match self {
            Category::Appearance => &[Item {
                label: "Theme",
                keywords: &["color", "colour", "dark", "light"],
                row: theme_row,
            }],
            Category::Files => &[
                Item {
                    label: "Settings file",
                    keywords: &["settings.json", "json", "edit", "keybindings"],
                    row: settings_file_row,
                },
                Item {
                    label: "Data folder",
                    keywords: &["directory", "logs", "kune"],
                    row: data_folder_row,
                },
            ],
        }
    }

    /// The items `query` (lowercase) finds: all of them when it matches the category's name,
    /// otherwise the ones it matches.
    pub fn search(self, query: &str) -> Vec<&'static Item> {
        let items = self.items().iter();
        if contains(self.label(), query) {
            return items.collect();
        }
        items.filter(|item| item.matches(query)).collect()
    }
}

pub(crate) struct Item {
    pub label: &'static str,
    /// Extra words search finds it by.
    pub keywords: &'static [&'static str],
    pub row: fn(&App) -> AnyElement,
}

impl Item {
    fn matches(&self, query: &str) -> bool {
        contains(self.label, query) || self.keywords.iter().any(|word| contains(word, query))
    }
}

fn contains(text: &str, query: &str) -> bool {
    text.to_lowercase().contains(query)
}

/// A setting: label and description on the left, its control on the right.
fn row(
    label: impl Into<SharedString>,
    description: impl Into<SharedString>,
    control: impl IntoElement,
) -> AnyElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(24.))
        .py(px(14.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(Text::new(label.into()).weight(FontWeight::MEDIUM))
                .child(
                    Text::new(description.into())
                        .size(TextSize::Small)
                        .color(Color::Muted)
                        .truncate(true),
                ),
        )
        .child(div().flex_none().child(control))
        .into_any_element()
}

fn theme_row(cx: &App) -> AnyElement {
    let options = theme::builtin_names()
        .filter_map(|stem| {
            let theme = Theme::builtin(stem)?;
            Some(SelectOption::new(SharedString::from(stem), theme.name))
        })
        .collect();
    let current = SharedString::from(cx.settings().theme.clone());

    row(
        "Theme",
        "Colors for the whole app.",
        div().w(px(180.)).child(
            Select::new("settings-theme", options)
                .value(Some(current))
                .full_width(true)
                .on_change(|stem: &SharedString, _, cx| {
                    let stem = stem.to_string();
                    cx.update_settings(|settings| settings.theme = stem);
                }),
        ),
    )
}

fn settings_file_row(_: &App) -> AnyElement {
    row(
        "Settings file",
        display_path(paths::settings_file()),
        Button::new("settings-open-file")
            .label("Open")
            .on_click(|_, _, cx| {
                settings::ensure_settings_file(cx);
                cx.open_with_system(paths::settings_file());
            }),
    )
}

fn data_folder_row(_: &App) -> AnyElement {
    row(
        "Data folder",
        display_path(paths::home_dir()),
        Button::new("settings-open-folder")
            .label("Open")
            .on_click(|_, _, cx| cx.open_with_system(paths::home_dir())),
    )
}

/// The path with the user's home directory shortened to `~`.
fn display_path(path: &Path) -> SharedString {
    let home = std::env::home_dir();
    let shown = match home
        .as_deref()
        .and_then(|home| path.strip_prefix(home).ok())
    {
        Some(rest) => Path::new("~").join(rest),
        None => path.to_path_buf(),
    };
    shown.display().to_string().into()
}
