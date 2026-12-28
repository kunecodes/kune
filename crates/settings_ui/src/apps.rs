use std::{
    cell::RefCell,
    ops::Range,
    time::{Duration, Instant},
};

use computer_use::{Access, KnownApp};
use gpui::{
    AnyElement, App, AppContext, Context, Entity, Focusable, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Pixels, RenderOnce, ScrollStrategy, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, UniformListScrollHandle, Window, div,
    prelude::FluentBuilder, px, uniform_list,
};
use settings::{BlockedApp, DeviceSettings, Settings};
use theme::ActiveTheme;
use ui::{
    Align, Button, ButtonVariant, Color, Icon, IconName, IconSize, InputSize, Popover, Scrollbar,
    Spinner, Switch, Text, TextInput, TextInputEvent, TextSize,
};

use crate::categories::{Item, dependent_row, row_with_reset, setting_row};

const UNAVAILABLE: bool = !computer_use::SUPPORTED;

const WIDTH: Pixels = px(280.);
const ROW: Pixels = px(32.);
const ROWS: usize = 8;

const ACCESS: &str = "Access";

pub(crate) fn items(cx: &App) -> Vec<Item> {
    let mut items = vec![
        Item::new(
            "Let agents use apps",
            &["desktop", "windows", "screen", "cursor", "click", "control"],
            use_row,
        )
        .section(ACCESS),
    ];
    items.extend(missing().into_iter().map(|access| {
        let keywords = vec!["permission".into(), "privacy".into(), "macos".into()];
        Item::build(access.name(), keywords, move |_| access_row(access)).section(ACCESS)
    }));
    items.extend([
        Item::new(
            "Ask first",
            &["permission", "approval", "allow", "apps", "confirm"],
            ask_row,
        )
        .section(ACCESS),
        Item::new(
            "Let agents type",
            &["keyboard", "typing", "shortcuts", "keys", "focus", "apps"],
            type_row,
        )
        .section(ACCESS),
        Item::new(
            "Block an app",
            &["blocked", "exclude", "hide", "private", "deny", "apps"],
            |_| AddRow.into_any_element(),
        )
        .section("Blocked apps"),
    ]);
    items.extend(cx.device_settings().blocked_apps.iter().map(|app| {
        let app = app.clone();
        let label = SharedString::from(app.name.clone());
        Item::build(label, vec!["blocked".into()], move |_| blocked_row(&app))
            .section("Blocked apps")
    }));
    items
}

fn use_row(cx: &App) -> AnyElement {
    device_switch_row(
        "Let agents use apps",
        "In the background with a cursor of their own. Press Esc twice to stop them",
        |settings| settings.computer_use,
        |settings, on| settings.computer_use = on,
        cx,
    )
}

/// What the system doesn't allow Kune yet. Asking takes too long for every frame.
fn missing() -> Vec<Access> {
    const FRESH: Duration = Duration::from_secs(1);
    thread_local! {
        static LAST: RefCell<Option<(Instant, Vec<Access>)>> = const { RefCell::new(None) };
    }
    LAST.with_borrow_mut(|last| match last {
        Some((at, missing)) if at.elapsed() < FRESH => missing.clone(),
        _ => {
            let missing: Vec<_> = (Access::ALL.into_iter())
                .filter(|access| access.is_missing())
                .collect();
            *last = Some((Instant::now(), missing.clone()));
            missing
        }
    })
}

fn access_row(access: Access) -> AnyElement {
    let needed = match access {
        Access::Accessibility => "Kune isn't allowed to read and use windows yet",
        Access::ScreenRecording => {
            "Kune isn't allowed to take pictures of windows yet. It may have to restart after"
        }
    };
    let open = Button::new(SharedString::from(format!(
        "settings-allow-{}",
        access.name()
    )))
    .label("Open System Settings")
    .variant(ButtonVariant::Outline)
    .on_click(move |_, _, _| access.open_settings());
    row_with_reset(
        access.name().into(),
        (needed.into(), Color::Warning),
        None,
        open,
    )
}

fn ask_row(cx: &App) -> AnyElement {
    let row = device_switch_row(
        "Ask first",
        "A thread asks once, and your yes covers every app it uses",
        |settings| settings.computer_use_asks,
        |settings, on| settings.computer_use_asks = on,
        cx,
    );
    dependent_row(cx.device_settings().computer_use, row)
}

fn type_row(cx: &App) -> AnyElement {
    let row = device_switch_row(
        "Let agents type",
        match cfg!(target_os = "macos") {
            true => {
                "Shortcuts bring their app to the front. Off, agents still click, draw and fill in fields"
            }
            false => {
                "Needs your keyboard for a moment. Off, agents still click, draw and fill in fields"
            }
        },
        |settings| settings.computer_use_types,
        |settings, on| settings.computer_use_types = on,
        cx,
    );
    dependent_row(cx.device_settings().computer_use, row)
}

fn device_switch_row(
    label: &'static str,
    description: &'static str,
    get: fn(&DeviceSettings) -> bool,
    set: fn(&mut DeviceSettings, bool),
    cx: &App,
) -> AnyElement {
    let on = get(cx.device_settings());
    let default = get(&DeviceSettings::default());
    let set = move |on: bool, cx: &mut App| {
        cx.update_device_settings(|settings| set(settings, on));
        cx.refresh_windows();
    };
    setting_row(
        label,
        match UNAVAILABLE {
            true => "Not available on Linux yet",
            false => description,
        },
        on != default,
        move |cx| set(default, cx),
        Switch::new(SharedString::from(format!("settings-switch-{label}")))
            .checked(on)
            .disabled(UNAVAILABLE)
            .on_change(move |on, _, cx| set(on, cx)),
    )
}

fn blocked_row(app: &BlockedApp) -> AnyElement {
    let name = app.name.clone();
    let id = SharedString::from(format!("settings-unblock-{name}"));
    let unblock = Button::new(id)
        .label("Unblock")
        .variant(ButtonVariant::Ghost)
        .on_click(move |_, _, cx| {
            cx.update_device_settings(|settings| {
                settings.blocked_apps.retain(|app| app.name != name);
            });
            cx.refresh_windows();
        });
    let nothing = (SharedString::default(), Color::Muted);
    row_with_reset(app.name.clone().into(), nothing, None, unblock)
}

fn block(app: &KnownApp, cx: &mut App) {
    let app = BlockedApp {
        name: app.name.clone(),
        ids: app.ids.clone(),
        programs: app.programs.clone(),
    };
    cx.update_device_settings(|settings| {
        settings.blocked_apps.retain(|other| other.name != app.name);
        settings.blocked_apps.push(app);
        (settings.blocked_apps).sort_by_cached_key(|app| app.name.to_lowercase());
    });
    cx.refresh_windows();
}

#[derive(IntoElement)]
struct AddRow;

impl RenderOnce for AddRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let picker = window.use_keyed_state("settings-block-app", cx, Picker::new);
        let open = picker.read(cx).open;
        let content = picker.clone();
        let button = Button::new("settings-block-app-trigger")
            .label("Choose an app")
            .variant(ButtonVariant::Outline)
            .disabled(UNAVAILABLE);
        let control = match UNAVAILABLE {
            true => button.into_any_element(),
            false => Popover::new("settings-block-app-picker")
                .align(Align::End)
                .open(open)
                .on_open_change(move |open, window, cx| {
                    picker.update(cx, |picker, cx| picker.set_open(open, window, cx));
                })
                .trigger(button)
                .content(move |_, cx| content.update(cx, |picker, cx| picker.card(cx)))
                .into_any_element(),
        };
        row_with_reset(
            "Block an app".into(),
            ("Agents can't see, open or use it".into(), Color::Muted),
            None,
            control,
        )
    }
}

enum Found {
    Loading,
    Ready(Vec<KnownApp>),
    Failed,
}

struct Picker {
    open: bool,
    search: Entity<TextInput>,
    found: Found,
    active: usize,
    scroll: UniformListScrollHandle,
    load: Option<Task<()>>,
    _search_changed: Subscription,
}

impl Picker {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            TextInput::new(window, cx)
                .size(InputSize::Medium)
                .padding_x(px(0.))
                .bordered(false)
                .filled(false)
                .placeholder("Find an app")
        });
        let _search_changed =
            cx.subscribe_in(&search, window, |this, _, event, window, cx| match event {
                TextInputEvent::Changed => this.go_to(0, cx),
                TextInputEvent::Submitted => {
                    if let Some(app) = this.shown(cx).get(this.active).cloned() {
                        this.pick(&app, window, cx);
                    }
                }
                _ => {}
            });
        Self {
            open: false,
            search,
            found: Found::Loading,
            active: 0,
            scroll: UniformListScrollHandle::new(),
            load: None,
            _search_changed,
        }
    }

    fn set_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        if open && !self.open {
            self.search.update(cx, |search, cx| search.set_text("", cx));
            self.go_to(0, cx);
            self.load(cx);
            // The popover focuses its panel on the first frame.
            let focus = self.search.read(cx).focus_handle(cx);
            window.on_next_frame(move |window, cx| window.focus(&focus, cx));
        }
        self.open = open;
        cx.notify();
    }

    // What's listed stays until the answer comes.
    fn load(&mut self, cx: &mut Context<Self>) {
        let apps = cx.background_spawn(async { computer_use::apps() });
        self.load = Some(cx.spawn(async move |this, cx| {
            let found = match apps.await {
                Ok(apps) => Found::Ready(apps),
                Err(error) => {
                    tracing::warn!(%error, "couldn't list the apps");
                    Found::Failed
                }
            };
            this.update(cx, |this, cx| {
                this.found = found;
                cx.notify();
            })
            .ok();
        }));
    }

    fn shown(&self, cx: &App) -> Vec<KnownApp> {
        let Found::Ready(apps) = &self.found else {
            return Vec::new();
        };
        let query = self.search.read(cx).value().trim().to_lowercase();
        let blocked = &cx.device_settings().blocked_apps;
        (apps.iter())
            .filter(|app| app.name.to_lowercase().contains(&query))
            .filter(|app| !blocked.iter().any(|blocked| blocked.name == app.name))
            .cloned()
            .collect()
    }

    fn go_to(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.active = ix;
        self.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let last = self.shown(cx).len().saturating_sub(1);
        let to = match event.keystroke.key.as_str() {
            "down" => (self.active + 1).min(last),
            "up" => self.active.saturating_sub(1),
            _ => return,
        };
        self.go_to(to, cx);
        cx.stop_propagation();
    }

    fn pick(&mut self, app: &KnownApp, window: &mut Window, cx: &mut Context<Self>) {
        block(app, cx);
        self.set_open(false, window, cx);
    }

    fn card(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let search = div()
            .flex_none()
            .h(ROW)
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(8.))
            .child(
                Icon::new(IconName::Search)
                    .icon_size(IconSize::Small)
                    .color(Color::Muted),
            )
            .child(div().flex_1().min_w_0().child(self.search.clone()));
        div()
            .w(WIDTH)
            .p(px(6.))
            .flex()
            .flex_col()
            .on_key_down(cx.listener(Self::key_down))
            .child(search)
            .child(div().h(ROW * ROWS as f32).child(self.list(cx)))
            .into_any_element()
    }

    fn list(&self, cx: &mut Context<Self>) -> AnyElement {
        match &self.found {
            Found::Loading => {
                return centered(Spinner::new().size(IconSize::Small).color(Color::Muted));
            }
            Found::Failed => return notice("Couldn't list the apps"),
            Found::Ready(_) => {}
        }
        let apps = self.shown(cx);
        if apps.is_empty() {
            return notice("No apps match");
        }
        let count = apps.len();
        let rows = cx.processor(move |this, range: Range<usize>, _, cx| {
            let hover = cx.theme().colors.hover;
            range
                .filter_map(|ix| {
                    let app = apps.get(ix)?.clone();
                    let name = Text::new(app.name.clone()).size(TextSize::Small);
                    let row = div()
                        .id(("settings-block-app", ix))
                        .w_full()
                        .h(ROW)
                        .flex()
                        .items_center()
                        .px(px(8.))
                        .rounded(px(6.))
                        .cursor_pointer()
                        .when(ix == this.active, |row| row.bg(hover))
                        .child(div().min_w_0().child(name.truncate(true)))
                        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                            if *hovered {
                                this.active = ix;
                                cx.notify();
                            }
                        }))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.pick(&app, window, cx);
                        }));
                    Some(row)
                })
                .collect()
        });
        div()
            .relative()
            .size_full()
            .child(
                uniform_list("settings-block-apps", count, rows)
                    .track_scroll(&self.scroll)
                    .size_full(),
            )
            .child(Scrollbar::vertical(&self.scroll.0.borrow().base_handle))
            .into_any_element()
    }
}

fn centered(child: impl IntoElement) -> AnyElement {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .child(child)
        .into_any_element()
}

fn notice(text: &'static str) -> AnyElement {
    centered(Text::new(text).size(TextSize::Small).color(Color::Muted))
}
