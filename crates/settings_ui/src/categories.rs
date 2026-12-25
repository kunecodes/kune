use std::{
    path::{Path, PathBuf},
    rc::Rc,
};

use keymap::Command;

use client::Client;
use gpui::{
    AnimationExt, AnyElement, App, Div, ElementId, FontWeight, InteractiveElement, IntoElement,
    ParentElement, PathPromptOptions, RenderOnce, SharedString, SpringAnimation, SpringConfig,
    StatefulInteractiveElement, Styled, Transformation, Window, div, prelude::FluentBuilder, px,
    radians, size,
};
use model_picker::{ModelPicker, TriggerState, harness_mark};
use protocol::{HarnessId, RunConfig};
use settings::{
    ChatWidth, DeviceSettings, FollowUp, ModelRef, SendKey, Settings, SyncedSettings, TimeFormat,
};
use theme::{ActiveTheme, Theme};

use ui::{
    Align, Button, Color, Icon, IconName, IconSize, Select, SelectOption, ShortcutInput, Side,
    Slider, Switch, Text, TextSize, Tooltip, TooltipExt,
};

pub(crate) struct Group {
    pub label: &'static str,
    pub categories: &'static [Category],
    /// Shown in debug builds only.
    pub dev_only: bool,
}

const GROUPS: &[Group] = &[
    Group {
        label: "Interface",
        categories: &[
            Category::Appearance,
            Category::Notifications,
            Category::Keyboard,
            Category::Terminal,
        ],
        dev_only: false,
    },
    Group {
        label: "Agents",
        categories: &[
            Category::Providers,
            Category::Threads,
            Category::ComputerUse,
        ],
        dev_only: false,
    },
    Group {
        label: "Workspace",
        categories: &[Category::Projects, Category::Worktrees],
        dev_only: false,
    },
    Group {
        label: "Account",
        categories: &[Category::Account, Category::Devices],
        dev_only: false,
    },
    Group {
        label: "Kune",
        categories: &[Category::Updates],
        dev_only: false,
    },
    Group {
        label: "Developer",
        categories: &[Category::Files],
        dev_only: true,
    },
];

pub(crate) fn groups() -> impl Iterator<Item = &'static Group> {
    GROUPS
        .iter()
        .filter(|group| !group.dev_only || cfg!(debug_assertions))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Category {
    Appearance,
    Notifications,
    Keyboard,
    Terminal,
    Providers,
    Projects,
    Threads,
    ComputerUse,
    Worktrees,
    Account,
    Devices,
    Updates,
    Files,
}

impl Category {
    pub fn all() -> impl Iterator<Item = Category> {
        groups().flat_map(|group| group.categories.iter().copied())
    }

    pub fn label(self) -> &'static str {
        match self {
            Category::Appearance => "Appearance",
            Category::Notifications => "Notifications",
            Category::Keyboard => "Keyboard",
            Category::Terminal => "Terminal",
            Category::Providers => "Providers",
            Category::Projects => "Projects",
            Category::Threads => "Threads",
            Category::ComputerUse => "Computer use",
            Category::Worktrees => "Worktrees",
            Category::Account => "Account",
            Category::Devices => "Devices",
            Category::Updates => "Updates",
            Category::Files => "Files",
        }
    }

    pub fn icon(self) -> IconName {
        match self {
            Category::Appearance => IconName::Palette,
            Category::Notifications => IconName::Bell,
            Category::Keyboard => IconName::Keyboard,
            Category::Terminal => IconName::ToolShell,
            Category::Providers => IconName::Plug,
            Category::Projects => IconName::Folder,
            Category::Threads => IconName::ChatRound,
            Category::ComputerUse => IconName::Cursor,
            Category::Worktrees => IconName::Worktree,
            Category::Account => IconName::User,
            Category::Devices => IconName::Devices,
            Category::Updates => IconName::Refresh,
            Category::Files => IconName::Folder,
        }
    }

    pub fn items(self, cx: &App) -> Vec<Item> {
        match self {
            Category::Appearance => vec![
                Item::new("Theme", &["color", "colour", "dark", "light"], theme_row)
                    .section("General"),
                Item::new(
                    "Time format",
                    &["clock", "12-hour", "24-hour", "am", "pm", "timestamp"],
                    time_format_row,
                )
                .section("General"),
                Item::new(
                    "Chat width",
                    &[
                        "column", "wide", "narrow", "full", "layout", "thread", "messages",
                    ],
                    chat_width_row,
                )
                .section("Chat"),
                Item::new(
                    "Chat font size",
                    &[
                        "text", "size", "zoom", "bigger", "smaller", "messages", "px",
                    ],
                    chat_font_size_row,
                )
                .section("Chat"),
                Item::new(
                    "Show project icons",
                    &["sidebar", "favicon", "logo", "image", "folder"],
                    project_icons_row,
                )
                .section("Sidebar"),
                Item::new(
                    "Show usage in the rail",
                    &["limit", "quota", "rate", "ring", "agent", "account"],
                    rail_usage_row,
                )
                .section("Sidebar"),
            ],
            Category::Notifications => vec![
                Item::new(
                    "Desktop notifications",
                    &["system", "os", "banner", "alert", "toast", "popup"],
                    desktop_notifications_row,
                )
                .section("How"),
                Item::new(
                    "Sounds",
                    &["audio", "mute", "silent", "chime", "noise"],
                    notification_sounds_row,
                )
                .section("How"),
                Item::new(
                    "Volume",
                    &["sound", "audio", "loud", "quiet", "louder", "quieter"],
                    notification_volume_row,
                )
                .section("How"),
                Item::new(
                    "When a thread finishes",
                    &["notify", "done", "complete", "turn"],
                    notify_finished_row,
                )
                .section("When"),
                Item::new(
                    "When a thread needs you",
                    &["notify", "approval", "permission", "question", "secret"],
                    notify_needs_you_row,
                )
                .section("When"),
                Item::new(
                    "When a thread fails",
                    &["notify", "error", "crash"],
                    notify_failed_row,
                )
                .section("When"),
            ],
            Category::Keyboard => keymap::commands(cx).iter().map(shortcut_item).collect(),
            Category::Terminal => crate::terminal::items(),
            Category::Providers => crate::providers::items(cx),
            Category::Projects => crate::projects::items(cx),
            Category::Threads => vec![
                Item::new(
                    "Text generation",
                    &["model", "title", "commit", "summary"],
                    text_model_row,
                )
                .section("General"),
                Item::new(
                    "Generate thread titles",
                    &["auto", "automatic", "title", "name", "rename"],
                    generate_titles_row,
                )
                .section("General"),
                Item::new(
                    "Delete threads with their project",
                    &["remove", "project", "keep", "worktree", "clean up"],
                    delete_threads_row,
                )
                .section("General"),
                Item::new(
                    "Automatic cleanup",
                    &["archive", "inactive", "old", "stale", "clean up", "done"],
                    auto_cleanup_row,
                )
                .section("Cleanup"),
                Item::new(
                    "Clean up after",
                    &["archive", "inactive", "days", "automatic", "cleanup"],
                    cleanup_days_row,
                )
                .section("Cleanup"),
                Item::new(
                    "Send messages with",
                    &[
                        "enter", "ctrl", "cmd", "submit", "newline", "shortcut", "composer",
                    ],
                    send_key_row,
                )
                .section("Composer"),
                Item::new(
                    "While the agent works",
                    &[
                        "queue",
                        "steer",
                        "interrupt",
                        "follow-up",
                        "busy",
                        "running",
                        "send",
                    ],
                    follow_up_row,
                )
                .section("Composer"),
                Item::new(
                    "Suggest next prompt",
                    &[
                        "suggestion",
                        "prediction",
                        "autocomplete",
                        "completion",
                        "tab",
                        "message",
                    ],
                    suggest_prompts_row,
                )
                .section("Composer"),
                Item::new(
                    "Show context percentage",
                    &["window", "tokens", "usage", "ring", "percent", "full"],
                    context_percentage_row,
                )
                .section("Composer"),
                Item::new(
                    "Expand tool calls",
                    &["open", "collapse", "fold", "output", "commands", "details"],
                    expand_tool_calls_row,
                )
                .section("Timeline"),
                Item::new(
                    "Show reasoning",
                    &["thinking", "thoughts", "hide"],
                    show_reasoning_row,
                )
                .section("Timeline"),
                Item::new(
                    "Show elapsed time",
                    &["duration", "timer", "worked for", "seconds", "hide"],
                    show_elapsed_time_row,
                )
                .section("Timeline"),
                Item::new(
                    "Show link titles",
                    &["url", "favicon", "icon", "preview", "website", "privacy"],
                    link_previews_row,
                )
                .section("Timeline"),
            ],
            Category::ComputerUse => vec![Item::new(
                "Let agents use apps",
                &["desktop", "windows", "screen", "cursor", "click", "control"],
                computer_use_row,
            )],
            Category::Worktrees => crate::worktrees::items(),
            Category::Account => crate::account::items(cx),
            Category::Devices => crate::devices::items(cx),
            Category::Updates => crate::updates::items(),
            Category::Files => vec![
                Item::new(
                    "Settings file",
                    &["settings.json", "json", "edit", "keybindings"],
                    settings_file_row,
                ),
                Item::new(
                    "Data folder",
                    &["directory", "logs", "kune"],
                    data_folder_row,
                ),
            ],
        }
    }

    /// The items `query` (lowercase) finds: all of them when it matches the category's name,
    /// otherwise the ones it matches.
    pub fn search(self, query: &str, cx: &App) -> Vec<Item> {
        let items = self.items(cx).into_iter();
        if contains(self.label(), query) {
            return items.collect();
        }
        items.filter(|item| item.matches(query)).collect()
    }
}

type OnOpen = Rc<dyn Fn(&mut Window, &mut App)>;

pub(crate) struct Item {
    pub label: SharedString,
    /// Extra words search finds it by.
    pub keywords: Vec<SharedString>,
    /// Subheading it's listed under; consecutive items with the same one share it.
    pub section: Option<SharedString>,
    /// Drawn on its own instead of in a card, as the heading of the card after it.
    pub standalone: bool,
    /// Makes the whole row a button, like an agent's in Providers.
    pub on_open: Option<(ElementId, OnOpen)>,
    pub row: Rc<dyn Fn(&App) -> AnyElement>,
}

impl Item {
    pub fn new(
        label: &'static str,
        keywords: &[&'static str],
        row: fn(&App) -> AnyElement,
    ) -> Self {
        Self::build(
            label,
            keywords.iter().map(|&word| word.into()).collect(),
            row,
        )
    }

    pub fn build(
        label: impl Into<SharedString>,
        keywords: Vec<SharedString>,
        row: impl Fn(&App) -> AnyElement + 'static,
    ) -> Self {
        Self {
            label: label.into(),
            keywords,
            section: None,
            standalone: false,
            on_open: None,
            row: Rc::new(row),
        }
    }

    pub fn in_section(mut self, section: Option<impl Into<SharedString>>) -> Self {
        self.section = section.map(Into::into);
        self
    }

    pub fn section(mut self, section: &'static str) -> Self {
        self.section = Some(section.into());
        self
    }

    pub fn on_open(
        mut self,
        id: ElementId,
        handler: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_open = Some((id, Rc::new(handler)));
        self
    }

    fn matches(&self, query: &str) -> bool {
        contains(&self.label, query) || self.keywords.iter().any(|word| contains(word, query))
    }
}

fn contains(text: &str, query: &str) -> bool {
    text.to_lowercase().contains(query)
}

fn row(
    label: impl Into<SharedString>,
    description: impl Into<SharedString>,
    control: impl IntoElement,
) -> AnyElement {
    row_with_reset(
        label.into(),
        (description.into(), Color::Muted),
        None,
        control,
    )
}

pub(crate) fn setting_row(
    label: &'static str,
    description: impl Into<SharedString>,
    modified: bool,
    reset: impl Fn(&mut App) + 'static,
    control: impl IntoElement,
) -> AnyElement {
    let reset = ResetDot {
        id: label.into(),
        modified,
        on_reset: Rc::new(reset),
    };
    row_with_reset(
        label.into(),
        (description.into(), Color::Muted),
        Some(reset.into_any_element()),
        control,
    )
}

fn spring(on: bool) -> SpringAnimation<f32> {
    SpringAnimation::new(SpringConfig::new(900., 60., 1.)).to(if on { 1. } else { 0. })
}

#[derive(IntoElement)]
pub(crate) struct ResetDot {
    /// Unique among the dialog's settings.
    pub id: SharedString,
    pub modified: bool,
    pub on_reset: Rc<dyn Fn(&mut App)>,
}

impl RenderOnce for ResetDot {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = format!("settings-reset-{}", self.id);
        let hovered =
            window.use_keyed_state(SharedString::from(format!("{id}-hover")), cx, |_, _| false);
        let hover = self.modified && *hovered.read(cx);
        let dot_color = cx.theme().colors.text;
        let on_reset = self.on_reset;

        // Kept mounted while unmodified so it can shrink away after a reset.
        div()
            .id(SharedString::from(id))
            .size(px(16.))
            .flex_none()
            .on_hover(move |over, _, cx| {
                hovered.update(cx, |hovered, cx| {
                    if hovered != over {
                        *hovered = *over;
                        cx.notify();
                    }
                })
            })
            .when(self.modified, |this| {
                this.cursor_pointer()
                    .on_click(move |_, _, cx| on_reset(cx))
                    .with_tooltip(Tooltip::new("Reset to default"))
            })
            .child(div().size_full().with_spring(
                "shown",
                spring(self.modified),
                move |this, shown| {
                    this.child(div().size_full().relative().with_spring(
                        "hover",
                        spring(hover),
                        move |this, hover| {
                            let shown = shown.clamp(0., 1.);
                            let hover = hover.clamp(0., 1.);
                            let dot = shown * (1. - hover);
                            let icon = shown * hover;
                            this.child(
                                centered().child(
                                    div()
                                        .size(px(6.) * dot)
                                        .rounded_full()
                                        .bg(dot_color)
                                        .opacity(dot),
                                ),
                            )
                            .child(
                                centered().opacity(icon).child(
                                    Icon::new(IconName::Reset)
                                        .icon_size(IconSize::Small)
                                        .transform(
                                            Transformation::scale(size(
                                                0.6 + 0.4 * icon,
                                                0.6 + 0.4 * icon,
                                            ))
                                            .with_rotation(radians(
                                                (1. - icon) * std::f32::consts::FRAC_PI_4,
                                            )),
                                        ),
                                ),
                            )
                        },
                    ))
                },
            ))
    }
}

fn centered() -> Div {
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
}

pub(crate) fn row_with_reset(
    label: SharedString,
    (description, description_color): (SharedString, Color),
    reset: Option<AnyElement>,
    control: impl IntoElement,
) -> AnyElement {
    let label = div()
        .flex()
        .items_center()
        .gap(px(4.))
        .child(Text::new(label).weight(FontWeight::MEDIUM))
        .when_some(reset, |this, reset| this.child(reset));
    setting_layout(label, (description, description_color), control)
}

// A card row: label over its description on the left, the control on the right.
pub(crate) fn setting_layout(
    label: impl IntoElement,
    (description, description_color): (SharedString, Color),
    control: impl IntoElement,
) -> AnyElement {
    div()
        .min_h(ROW_MIN_HEIGHT)
        .flex()
        .items_center()
        .justify_between()
        .gap(px(24.))
        .py(px(12.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(label)
                .when(!description.is_empty(), |this| {
                    this.child(
                        Text::new(description)
                            .size(TextSize::Small)
                            .color(description_color),
                    )
                }),
        )
        .child(div().flex_none().child(control))
        .into_any_element()
}

// A card's only row when there's nothing to list.
pub(crate) fn empty_state(
    icon: IconName,
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
    cx: &App,
) -> AnyElement {
    let colors = cx.theme().colors.clone();
    div()
        .py(px(28.))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(4.))
        .child(
            div()
                .mb(px(8.))
                .size(px(36.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(colors.hover)
                .child(Icon::new(icon).color(Color::Muted)),
        )
        .child(Text::new(title).weight(FontWeight::MEDIUM))
        .child(
            Text::new(description)
                .size(TextSize::Small)
                .color(Color::Muted),
        )
        .into_any_element()
}

pub(crate) const ROW_MIN_HEIGHT: gpui::Pixels = px(60.);
pub(crate) const CONTROL_WIDTH: gpui::Pixels = px(200.);

fn theme_row(cx: &App) -> AnyElement {
    let options = theme::builtin_names()
        .filter_map(|stem| {
            let theme = Theme::builtin(stem)?;
            Some(SelectOption::new(SharedString::from(stem), theme.name))
        })
        .collect();
    let current = SharedString::from(cx.settings().theme.clone());
    let default = SyncedSettings::default().theme;
    let modified = cx.settings().theme != default;

    setting_row(
        "Theme",
        "Colors for the whole app",
        modified,
        move |cx| {
            let default = default.clone();
            cx.update_settings(|settings| settings.theme = default);
        },
        div().w(CONTROL_WIDTH).child(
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

fn time_format_row(cx: &App) -> AnyElement {
    let options = vec![
        SelectOption::new(TimeFormat::TwentyFourHour, "24-hour (14:32)"),
        SelectOption::new(TimeFormat::TwelveHour, "12-hour (2:32 PM)"),
    ];
    let current = cx.settings().time_format;
    let modified = current != TimeFormat::default();

    setting_row(
        "Time format",
        "How times read, like a message's",
        modified,
        |cx| cx.update_settings(|settings| settings.time_format = TimeFormat::default()),
        div().w(CONTROL_WIDTH).child(
            Select::new("settings-time-format", options)
                .value(Some(current))
                .full_width(true)
                .on_change(|format: &TimeFormat, _, cx| {
                    let format = *format;
                    cx.update_settings(|settings| settings.time_format = format);
                }),
        ),
    )
}

fn chat_width_row(cx: &App) -> AnyElement {
    let options = vec![
        SelectOption::new(ChatWidth::Narrow, "Narrow"),
        SelectOption::new(ChatWidth::Medium, "Medium"),
        SelectOption::new(ChatWidth::Wide, "Wide"),
        SelectOption::new(ChatWidth::Full, "Full width"),
    ];
    let current = cx.settings().chat_width;
    let modified = current != ChatWidth::default();

    setting_row(
        "Chat width",
        "How wide a thread's messages and composer get",
        modified,
        |cx| cx.update_settings(|settings| settings.chat_width = ChatWidth::default()),
        div().w(CONTROL_WIDTH).child(
            Select::new("settings-chat-width", options)
                .value(Some(current))
                .full_width(true)
                .on_change(|width: &ChatWidth, _, cx| {
                    let width = *width;
                    cx.update_settings(|settings| settings.chat_width = width);
                }),
        ),
    )
}

const CHAT_FONT_SIZES: [f32; 8] = [12., 13., 14., 15., 16., 17., 18., 20.];

fn chat_font_size_row(cx: &App) -> AnyElement {
    font_size_row(
        "Chat font size",
        "The size of messages in a thread",
        &CHAT_FONT_SIZES,
        |settings| settings.chat_font_size,
        |settings, size| settings.chat_font_size = size,
        cx,
    )
}

pub(crate) fn font_size_row(
    label: &'static str,
    description: &'static str,
    sizes: &[f32],
    get: fn(&SyncedSettings) -> f32,
    set: fn(&mut SyncedSettings, f32),
    cx: &App,
) -> AnyElement {
    let current = get(cx.settings());
    let default = get(&SyncedSettings::default());
    let mut sizes = sizes.to_vec();
    // A size set in the file that isn't on the list still shows.
    if !sizes.contains(&current) {
        sizes.push(current);
        sizes.sort_by(f32::total_cmp);
    }
    let options = sizes
        .into_iter()
        .map(|size| SelectOption::new(size, format!("{size}px")))
        .collect();

    setting_row(
        label,
        description,
        current != default,
        move |cx| cx.update_settings(|settings| set(settings, default)),
        div().w(CONTROL_WIDTH).child(
            Select::new(
                SharedString::from(format!("settings-size-{label}")),
                options,
            )
            .value(Some(current))
            .full_width(true)
            .on_change(move |size: &f32, _, cx| {
                let size = *size;
                cx.update_settings(|settings| set(settings, size));
            }),
        ),
    )
}

pub(crate) fn switch_row(
    label: &'static str,
    description: &'static str,
    get: fn(&SyncedSettings) -> bool,
    set: fn(&mut SyncedSettings, bool),
    cx: &App,
) -> AnyElement {
    let on = get(cx.settings());
    let default = get(&SyncedSettings::default());
    let set = move |on: bool, cx: &mut App| cx.update_settings(|settings| set(settings, on));

    setting_row(
        label,
        description,
        on != default,
        move |cx| set(default, cx),
        Switch::new(SharedString::from(format!("settings-switch-{label}")))
            .checked(on)
            .on_change(move |on, _, cx| set(on, cx)),
    )
}

fn computer_use_row(cx: &App) -> AnyElement {
    let on = cx.device_settings().computer_use;
    let default = DeviceSettings::default().computer_use;
    let set = |on: bool, cx: &mut App| {
        cx.update_device_settings(|settings| settings.computer_use = on);
        cx.refresh_windows();
    };
    let unavailable = cfg!(target_os = "linux");
    setting_row(
        "Let agents use apps",
        if unavailable {
            "Not available on Linux yet"
        } else {
            "In the background with a cursor of their own. Each thread asks before it uses an app"
        },
        on != default,
        move |cx| set(default, cx),
        Switch::new("settings-switch-computer-use")
            .checked(on)
            .disabled(unavailable)
            .on_change(move |on, _, cx| set(on, cx)),
    )
}

fn project_icons_row(cx: &App) -> AnyElement {
    switch_row(
        "Show project icons",
        "The icon found in each project's folder, instead of its first letter",
        |settings| settings.show_project_icons,
        |settings, on| settings.show_project_icons = on,
        cx,
    )
}

fn rail_usage_row(cx: &App) -> AnyElement {
    switch_row(
        "Show usage in the rail",
        "How much of each agent's limits is gone, above the account button",
        |settings| settings.show_rail_usage,
        |settings, on| settings.show_rail_usage = on,
        cx,
    )
}

fn desktop_notifications_row(cx: &App) -> AnyElement {
    switch_row(
        "Desktop notifications",
        "From your system, while Kune isn't the active window",
        |settings| settings.desktop_notifications,
        |settings, on| settings.desktop_notifications = on,
        cx,
    )
}

fn notification_sounds_row(cx: &App) -> AnyElement {
    switch_row(
        "Sounds",
        "A different one for each kind of notification",
        |settings| settings.notification_sounds,
        |settings, on| settings.notification_sounds = on,
        cx,
    )
}

fn notification_volume_row(cx: &App) -> AnyElement {
    let volume = cx.settings().notification_volume();
    let default = SyncedSettings::default().notification_volume;

    setting_row(
        "Volume",
        "Of the sounds; plays one when you let go",
        volume != default,
        move |cx| {
            cx.update_settings(|settings| settings.notification_volume = default);
            notifications::preview(cx);
        },
        div()
            .w(CONTROL_WIDTH)
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                div().flex_1().child(
                    Slider::new(
                        "settings-notification-volume",
                        SyncedSettings::NOTIFICATION_VOLUMES,
                        5.,
                    )
                    .value(volume)
                    .disabled(!cx.settings().notification_sounds)
                    .on_change(|volume, _, cx| {
                        cx.update_settings(|settings| settings.notification_volume = volume)
                    })
                    .on_release(|_, _, cx| notifications::preview(cx)),
                ),
            )
            .child(
                div().w(px(36.)).flex().justify_end().child(
                    Text::new(format!("{volume:.0}%"))
                        .size(TextSize::Small)
                        .color(Color::Muted),
                ),
            ),
    )
}

fn notify_finished_row(cx: &App) -> AnyElement {
    switch_row(
        "When a thread finishes",
        "Not when you stop it, or when another agent started it",
        |settings| settings.notify_finished,
        |settings, on| settings.notify_finished = on,
        cx,
    )
}

fn notify_needs_you_row(cx: &App) -> AnyElement {
    switch_row(
        "When a thread needs you",
        "For an approval, an answer or a secret",
        |settings| settings.notify_needs_you,
        |settings, on| settings.notify_needs_you = on,
        cx,
    )
}

fn notify_failed_row(cx: &App) -> AnyElement {
    switch_row(
        "When a thread fails",
        "The agent ran into an error or crashed",
        |settings| settings.notify_failed,
        |settings, on| settings.notify_failed = on,
        cx,
    )
}

fn generate_titles_row(cx: &App) -> AnyElement {
    switch_row(
        "Generate thread titles",
        "Off, a new thread is named after its first message",
        |settings| settings.generate_titles,
        |settings, on| settings.generate_titles = on,
        cx,
    )
}

fn delete_threads_row(cx: &App) -> AnyElement {
    switch_row(
        "Delete threads with their project",
        "Off, a removed project's threads come back when you add it again",
        |settings| settings.delete_threads_with_project,
        |settings, on| settings.delete_threads_with_project = on,
        cx,
    )
}

fn auto_cleanup_row(cx: &App) -> AnyElement {
    switch_row(
        "Automatic cleanup",
        "Marks inactive threads as done, except ones you still need",
        |settings| settings.auto_cleanup,
        |settings, on| settings.auto_cleanup = on,
        cx,
    )
}

const CLEANUP_DAYS: [u32; 6] = [1, 3, 7, 14, 30, 90];

// Not disabled while cleanup is off, so it can be set before anything is archived.
fn cleanup_days_row(cx: &App) -> AnyElement {
    let current = cx.settings().cleanup_days;
    let default = SyncedSettings::default().cleanup_days;
    let mut days = CLEANUP_DAYS.to_vec();
    // One set in the file that isn't on the list still shows.
    if !days.contains(&current) {
        days.push(current);
        days.sort();
    }
    let options = (days.into_iter())
        .map(|days| match days {
            1 => SelectOption::new(days, "1 day"),
            _ => SelectOption::new(days, format!("{days} days")),
        })
        .collect();

    setting_row(
        "Clean up after",
        "How long a thread has to be inactive",
        current != default,
        move |cx| cx.update_settings(|settings| settings.cleanup_days = default),
        div().w(CONTROL_WIDTH).child(
            Select::new("settings-cleanup-days", options)
                .value(Some(current))
                .full_width(true)
                .on_change(|days: &u32, _, cx| {
                    let days = *days;
                    cx.update_settings(|settings| settings.cleanup_days = days);
                }),
        ),
    )
}

fn suggest_prompts_row(cx: &App) -> AnyElement {
    switch_row(
        "Suggest next prompt",
        "Tab takes the agent's guess at your next message",
        |settings| settings.suggest_prompts,
        |settings, on| settings.suggest_prompts = on,
        cx,
    )
}

fn context_percentage_row(cx: &App) -> AnyElement {
    switch_row(
        "Show context percentage",
        "How full the context window is, next to its ring",
        |settings| settings.show_context_percentage,
        |settings, on| settings.show_context_percentage = on,
        cx,
    )
}

fn expand_tool_calls_row(cx: &App) -> AnyElement {
    switch_row(
        "Expand tool calls",
        "Show commands' output and calls' details without clicking",
        |settings| settings.expand_tool_calls,
        |settings, on| settings.expand_tool_calls = on,
        cx,
    )
}

fn show_reasoning_row(cx: &App) -> AnyElement {
    switch_row(
        "Show reasoning",
        "The agent's thinking, between its tool calls",
        |settings| settings.show_reasoning,
        |settings, on| settings.show_reasoning = on,
        cx,
    )
}

fn link_previews_row(cx: &App) -> AnyElement {
    switch_row(
        "Show link titles",
        "Visits each site an agent links to for its page's icon and title",
        |settings| settings.link_previews,
        |settings, on| settings.link_previews = on,
        cx,
    )
}

fn show_elapsed_time_row(cx: &App) -> AnyElement {
    switch_row(
        "Show elapsed time",
        "How long a turn and its tool calls take",
        |settings| settings.show_elapsed_time,
        |settings, on| settings.show_elapsed_time = on,
        cx,
    )
}

fn send_key_row(cx: &App) -> AnyElement {
    let modifier = if cfg!(target_os = "macos") {
        "Cmd"
    } else {
        "Ctrl"
    };
    let options = vec![
        SelectOption::new(SendKey::Enter, "Enter"),
        SelectOption::new(SendKey::ModEnter, format!("{modifier}+Enter")),
    ];
    let current = cx.settings().send_key;
    let description = match current {
        SendKey::Enter => "Shift+Enter adds a new line".to_owned(),
        SendKey::ModEnter => "Enter adds a new line".to_owned(),
    };

    setting_row(
        "Send messages with",
        description,
        current != SendKey::default(),
        |cx| cx.update_settings(|settings| settings.send_key = SendKey::default()),
        div().w(CONTROL_WIDTH).child(
            Select::new("settings-send-key", options)
                .value(Some(current))
                .full_width(true)
                .on_change(|key: &SendKey, _, cx| {
                    let key = *key;
                    cx.update_settings(|settings| settings.send_key = key);
                }),
        ),
    )
}

fn follow_up_row(cx: &App) -> AnyElement {
    let options = vec![
        SelectOption::new(FollowUp::Queue, "Queue"),
        SelectOption::new(FollowUp::Steer, "Steer"),
        SelectOption::new(FollowUp::Interrupt, "Interrupt"),
    ];
    let current = cx.settings().follow_up;
    let description = match current {
        FollowUp::Queue => "Messages wait and go once the agent is done",
        FollowUp::Steer => "Messages reach the agent after its next tool call",
        FollowUp::Interrupt => "Messages stop the agent and go right away",
    };

    setting_row(
        "While the agent works",
        description,
        current != FollowUp::default(),
        |cx| cx.update_settings(|settings| settings.follow_up = FollowUp::default()),
        div().w(CONTROL_WIDTH).child(
            Select::new("settings-follow-up", options)
                .value(Some(current))
                .full_width(true)
                .on_change(|follow_up: &FollowUp, _, cx| {
                    let follow_up = *follow_up;
                    cx.update_settings(|settings| settings.follow_up = follow_up);
                }),
        ),
    )
}

const TEXT_MODEL_LABEL: &str = "Text generation";
const TEXT_MODEL_DESCRIPTION: &str = "Writes titles, commit messages and other short text";

// The saved harness while the host still offers it and it's on, else the default one.
fn text_model_row(cx: &App) -> AnyElement {
    let saved = cx.settings().text_generation_model.clone();
    let host = Client::local(cx).host_store().read(cx);
    let enabled = |id: &str| cx.settings().harness_enabled(id);
    let harness = (saved.as_ref())
        .filter(|saved| enabled(&saved.harness))
        .and_then(|saved| host.harness(&HarnessId::new(saved.harness.clone())))
        .or_else(|| host.harness(&HarnessId::new(cx.settings().default_harness.clone())))
        .filter(|harness| !harness.models.is_empty() && enabled(harness.id.as_str()))
        .cloned();
    let modified = saved.is_some();
    let reset = |cx: &mut App| cx.update_settings(|settings| settings.text_generation_model = None);

    let Some(harness) = harness else {
        return setting_row(
            TEXT_MODEL_LABEL,
            TEXT_MODEL_DESCRIPTION,
            modified,
            reset,
            model_trigger(None, false, true, cx),
        );
    };
    let config = RunConfig {
        model: (saved)
            .filter(|saved| saved.harness == harness.id.as_str())
            .map(|saved| saved.model),
        ..RunConfig::default()
    };
    let harness_id = harness.id.clone();
    let harnesses = (host.harnesses().iter())
        .filter(|harness| harness.available && cx.settings().harness_enabled(harness.id.as_str()))
        .cloned()
        .collect();
    setting_row(
        TEXT_MODEL_LABEL,
        TEXT_MODEL_DESCRIPTION,
        modified,
        reset,
        ModelPicker::new("settings-text-model", harness, &config)
            .model_only(true)
            .placement(Side::Bottom, Align::End)
            .trigger(|state, cx| model_trigger(Some(state), state.open, false, cx))
            .on_change(move |config, _, cx| save_text_model(&harness_id, config, cx))
            .switchable(harnesses, |harness, config, _, cx| {
                save_text_model(harness, config, cx)
            }),
    )
}

fn save_text_model(harness: &HarnessId, config: &RunConfig, cx: &mut App) {
    let Some(model) = config.model.clone() else {
        return;
    };
    let harness = harness.to_string();
    cx.update_settings(|settings| {
        settings.text_generation_model = Some(ModelRef { harness, model })
    });
}

// Drawn like the theme's `Select`, with the harness's mark.
fn model_trigger(state: Option<&TriggerState>, open: bool, disabled: bool, cx: &App) -> AnyElement {
    let colors = cx.theme().colors.clone();
    let border = if open { colors.muted } else { colors.border };
    let hover_border = colors.muted.opacity(0.6);
    div()
        .w(CONTROL_WIDTH)
        .h(px(28.))
        .flex()
        .items_center()
        .gap(px(6.))
        .px(px(10.))
        .rounded(px(6.))
        .text_size(px(13.))
        .line_height(px(18.))
        .bg(colors.raised)
        .border_1()
        .border_color(border)
        .whitespace_nowrap()
        .map(|this| match disabled {
            true => this.opacity(0.5),
            false => this.cursor_pointer().when(!open, |this| {
                this.hover(move |style| style.border_color(hover_border))
            }),
        })
        .children(state.map(|state| harness_mark(&state.harness.id)))
        .child(div().flex_1().min_w_0().truncate().map(|this| {
            match state {
                Some(state) => this
                    .text_color(colors.text)
                    .child(state.model.label.clone()),
                None => this.text_color(colors.muted).child("No models available"),
            }
        }))
        .child(
            Icon::new(IconName::ChevronsUpDown)
                .icon_size(IconSize::XSmall)
                .color(Color::Muted),
        )
        .into_any_element()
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

// Asks for a file with the system's dialog. Folders are `FolderBrowser`'s.
pub(crate) fn choose_file(cx: &mut App, on_chosen: impl FnOnce(PathBuf, &mut App) + 'static) {
    let paths = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some("Choose".into()),
    });
    cx.spawn(async move |cx| {
        let path = match paths.await {
            Ok(Ok(Some(paths))) => paths.into_iter().next(),
            Ok(Err(error)) => {
                tracing::error!("file picker failed: {error:#}");
                None
            }
            _ => None,
        };
        if let Some(path) = path {
            cx.update(|cx| on_chosen(path, cx));
        }
    })
    .detach();
}

pub fn display_path(path: &Path) -> SharedString {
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
