use gpui::{
    AnyElement, App, ClipboardItem, FontWeight, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, div, px, relative,
};
use settings::Settings;
use std::rc::Rc;
use theme::{ActiveTheme, ColorKey, CustomTheme, Part, Theme, ThemeError, hex};
use ui::{
    Align, Button, ButtonSize, ButtonVariant, Color, ColorPicker, ContextMenu, DropdownMenu, Icon,
    IconName, IconSize, MONOSPACE, Menu, MenuItem, Select, SelectOption, Switch, Text, TextSize,
    Toast, ToastKind, Tooltip, TooltipExt,
};

use crate::{
    MakeTheme,
    categories::{CONTROL_WIDTH, Item, ResetDot, choose_file, display_path, row_with_reset},
    view::CARD_PADDING,
    worktrees::TextSetting,
};

const SECTION: &str = "Theme";
const CARDS: u16 = 5;
const CELLS: u16 = 3;

pub(crate) fn items(cx: &App) -> Vec<Item> {
    let words = ["new", "create", "custom", "import", "color", "colour"];
    let mut heading = Item::new("New theme", &words, |_| Heading.into_any_element());
    heading.standalone = true;

    let names = (theme::builtins().map(|(_, theme)| theme.name.clone().into()))
        .chain(theme::custom(cx).iter().map(CustomTheme::name));
    let words = ["color", "colour", "dark", "light", "custom"];
    let words = words.into_iter().map(SharedString::from).chain(names);
    let mut gallery = Item::build("Theme", words.collect(), gallery).section(SECTION);
    gallery.bleeds = true;

    let mut items = vec![
        heading,
        Item::new(
            "Match system",
            &["theme", "auto", "automatic", "dark", "light", "os", "night"],
            match_system_row,
        )
        .section(SECTION),
        gallery,
    ];
    let broken = theme::custom(cx)
        .iter()
        .filter(|theme| theme.error.is_some());
    items.extend(broken.map(|theme| {
        let id = theme.id.clone();
        Item::build(theme.name(), vec!["theme".into()], move |cx| {
            broken_row(&id, cx)
        })
        .section(SECTION)
    }));
    items
}

#[derive(IntoElement)]
struct Heading;

impl RenderOnce for Heading {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        div()
            .h(px(24.))
            .px(px(2.))
            .flex()
            .items_center()
            .justify_between()
            .child(
                Text::new(SECTION)
                    .size(TextSize::Small)
                    .weight(FontWeight::SEMIBOLD)
                    .color(Color::Muted),
            )
            .child(
                DropdownMenu::new("settings-new-theme")
                    .align(Align::End)
                    .trigger(
                        Button::new("settings-new-theme-trigger")
                            .label("New theme")
                            .icon(IconName::Plus)
                            .variant(ButtonVariant::Ghost)
                            .size(ButtonSize::Small),
                    )
                    .menu(|_, _| new_menu()),
            )
    }
}

fn new_menu() -> Menu {
    Menu::new()
        .item(
            MenuItem::new("Start from the current one")
                .icon(IconName::Palette)
                .on_click(|window, cx| {
                    let id = theme::active_id(cx).to_owned();
                    // The one that's set may be gone.
                    let id = match theme::find(&id, cx) {
                        Some(_) => id,
                        None => "dark".to_owned(),
                    };
                    let made = theme::duplicate(&id, cx);
                    open_made(made, window, cx);
                }),
        )
        .item(
            MenuItem::new("Ask an agent")
                .icon(IconName::MagicStick)
                .on_click(|window, cx| window.dispatch_action(Box::new(MakeTheme), cx)),
        )
        .separator()
        .item(
            MenuItem::new("Import a file")
                .icon(IconName::File)
                .on_click(|_, cx| {
                    choose_file(cx, |path, cx| {
                        let made = std::fs::read_to_string(path)
                            .map_err(ThemeError::from)
                            .and_then(|json| theme::import(&json, cx));
                        use_made(made, cx);
                    })
                }),
        )
        .item(
            MenuItem::new("Paste JSON")
                .icon(IconName::Copy)
                .on_click(|_, cx| {
                    let text = (cx.read_from_clipboard()).and_then(|item| item.text());
                    let made = theme::import(&text.unwrap_or_default(), cx);
                    use_made(made, cx);
                }),
        )
        .separator()
        .item(
            MenuItem::new("Open themes folder")
                .icon(IconName::Folder)
                .on_click(|_, cx| match theme::guide(cx) {
                    Ok(guide) => cx.reveal_path(&guide),
                    Err(err) => failed("Couldn't open the themes folder", err, cx),
                }),
        )
}

fn failed(what: &'static str, err: impl ToString, cx: &mut App) {
    let why = err.to_string();
    tracing::warn!("{what}: {why}");
    Toast::new(ToastKind::Error, what).description(why).show(cx);
}

fn use_made(made: Result<SharedString, ThemeError>, cx: &mut App) -> Option<SharedString> {
    match made {
        Ok(id) => {
            theme::select(&id, cx);
            Some(id)
        }
        Err(err) => {
            failed("Couldn't add the theme", err, cx);
            None
        }
    }
}

fn open_made(made: Result<SharedString, ThemeError>, window: &mut Window, cx: &mut App) {
    if let Some(id) = use_made(made, cx) {
        open(id, window, cx);
    }
}

fn open(id: SharedString, window: &mut Window, cx: &mut App) {
    crate::show_theme(id, cx);
    // The dialog takes the request when it renders.
    window.refresh();
}

fn copy_json(id: &str, cx: &mut App) {
    if let Some(json) = theme::export(id, cx) {
        cx.write_to_clipboard(ClipboardItem::new_string(json));
        Toast::new(ToastKind::Success, "Theme copied").show(cx);
    }
}

fn delete(id: &str, cx: &mut App) {
    let name = name(id, cx).unwrap_or_default();
    match theme::delete(id, cx) {
        Ok(Some(deleted)) => {
            Toast::new(ToastKind::Info, format!("“{name}” deleted"))
                .action("Undo", move |_, cx| {
                    if let Err(err) = theme::restore(deleted, cx) {
                        failed("Couldn't bring the theme back", err, cx);
                    }
                })
                .show(cx);
        }
        Ok(None) => {}
        Err(err) => failed("Couldn't delete the theme", err, cx),
    }
}

fn match_system_row(cx: &App) -> AnyElement {
    let on = cx.settings().match_system;
    crate::categories::setting_row(
        "Match system",
        match on {
            true => "Pick a light and a dark theme to switch between",
            false => "Switches between a light and a dark theme with your system",
        },
        on,
        |cx| theme::set_match_system(false, cx),
        Switch::new("settings-match-system")
            .checked(on)
            .on_change(|on, _, cx| theme::set_match_system(on, cx)),
    )
}

fn broken_row(id: &str, cx: &App) -> AnyElement {
    let Some(theme) = theme::custom(cx).iter().find(|theme| theme.id == id) else {
        return div().into_any_element();
    };
    let path = theme.path.clone();
    let file = path.file_name().unwrap_or_default().to_string_lossy();
    row_with_reset(
        file.into_owned().into(),
        (theme.error.clone().unwrap_or_default(), Color::Danger),
        None,
        div()
            .flex()
            .gap(px(8.))
            .child(
                Button::new(SharedString::from(format!("settings-theme-drop-{id}")))
                    .label("Delete")
                    .variant(ButtonVariant::Ghost)
                    .on_click({
                        let id = theme.id.clone();
                        move |_, _, cx| delete(&id, cx)
                    }),
            )
            .child(
                Button::new(SharedString::from(format!("settings-theme-fix-{id}")))
                    .label("Open file")
                    .on_click(move |_, _, cx| cx.open_with_system(&path)),
            ),
    )
}

struct Listed {
    id: SharedString,
    name: SharedString,
    theme: Theme,
    custom: bool,
}

fn gallery(cx: &App) -> AnyElement {
    let builtin = theme::builtins().map(|(id, theme)| Listed {
        id: id.into(),
        name: theme.name.clone().into(),
        theme: theme.clone(),
        custom: false,
    });
    let custom = (theme::custom(cx).iter()).filter_map(|custom| {
        Some(Listed {
            id: custom.id.clone(),
            name: custom.name(),
            theme: custom.theme.clone()?,
            custom: true,
        })
    });
    let mut themes: Vec<_> = builtin.chain(custom).collect();
    themes.sort_by_key(|listed| listed.theme.is_light());
    div()
        .px(CARD_PADDING)
        .py(px(14.))
        .grid()
        .grid_cols(CARDS)
        .gap_x(px(10.))
        .gap_y(px(8.))
        .children(themes.into_iter().map(|listed| card(listed, cx)))
        .into_any_element()
}

// Following the system, two are. One that's been edited may be in the other's group by now.
fn is_chosen(listed: &Listed, cx: &App) -> bool {
    let settings = cx.settings();
    match settings.match_system {
        false => listed.id == settings.theme,
        true => listed.id == settings.light_theme || listed.id == settings.dark_theme,
    }
}

fn card(listed: Listed, cx: &App) -> impl IntoElement + use<> {
    let chosen = is_chosen(&listed, cx);
    let Listed {
        id,
        name,
        theme,
        custom,
    } = listed;
    let colors = &cx.theme().colors;
    let group = SharedString::from(format!("settings-theme-{id}"));
    let key = |what: &str| SharedString::from(format!("settings-theme-{what}-{id}"));
    let menu = {
        let id = id.clone();
        move || card_menu(id.clone(), custom)
    };
    let (border, hover) = match chosen {
        true => (colors.text, colors.text),
        false => (colors.border, colors.muted),
    };
    ContextMenu::new(key("context"))
        .min_w_0()
        .menu({
            let menu = menu.clone();
            move |_, _| menu()
        })
        .child(
            div()
                .id(key("pick"))
                .group(group.clone())
                .relative()
                .flex()
                .flex_col()
                .gap(px(4.))
                .cursor_pointer()
                .on_click({
                    let id = id.clone();
                    move |_, _, cx| theme::select(&id, cx)
                })
                .child(
                    div()
                        .p(px(2.))
                        .rounded(px(9.))
                        .border_1()
                        .border_color(border)
                        .group_hover(group.clone(), move |style| style.border_color(hover))
                        .child(miniature(&theme)),
                )
                .child(
                    div().px(px(3.)).child(
                        Text::new(name)
                            .size(TextSize::Small)
                            .color(match chosen {
                                true => Color::Default,
                                false => Color::Muted,
                            })
                            .truncate(true),
                    ),
                )
                .child(
                    div()
                        .id(key("menu-place"))
                        .absolute()
                        .top(px(6.))
                        .right(px(6.))
                        .rounded(px(5.))
                        .bg(colors.raised)
                        .opacity(0.)
                        .group_hover(group, |style| style.opacity(1.))
                        // Opening the menu isn't choosing the theme.
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(
                            DropdownMenu::new(key("menu"))
                                .align(Align::End)
                                .trigger(
                                    Button::new(key("menu-trigger"))
                                        .icon(IconName::MenuDots)
                                        .variant(ButtonVariant::Ghost)
                                        .size(ButtonSize::Small),
                                )
                                .menu(move |_, _| menu()),
                        ),
                ),
        )
}

fn card_menu(id: SharedString, custom: bool) -> Menu {
    let with = |act: fn(SharedString, &mut Window, &mut App)| {
        let id = id.clone();
        move |window: &mut Window, cx: &mut App| act(id.clone(), window, cx)
    };
    let duplicate = with(|id, window, cx| {
        let made = theme::duplicate(&id, cx);
        open_made(made, window, cx);
    });
    let copy = MenuItem::new("Copy as JSON")
        .icon(IconName::Copy)
        .on_click(with(|id, _, cx| copy_json(&id, cx)));
    if !custom {
        return Menu::new()
            .item(
                MenuItem::new("Customize")
                    .icon(IconName::Pen)
                    .on_click(duplicate),
            )
            .item(copy);
    }
    Menu::new()
        .item(
            MenuItem::new("Edit")
                .icon(IconName::Pen)
                .on_click(with(open)),
        )
        .item(
            MenuItem::new("Duplicate")
                .icon(IconName::DocumentAdd)
                .on_click(duplicate),
        )
        .item(copy)
        .separator()
        .item(
            MenuItem::new("Delete")
                .icon(IconName::Trash)
                .destructive(true)
                .on_click(with(|id, _, cx| delete(&id, cx))),
        )
}

// The app, tiny, in the theme's colors.
fn miniature(theme: &Theme) -> impl IntoElement + use<> {
    let colors = theme.colors.clone();
    let line = |color, width: f32| div().h(px(3.)).w(relative(width)).rounded_full().bg(color);
    let lines = || div().flex().flex_col().gap(px(4.)).p(px(6.));
    div()
        .h(px(54.))
        .rounded(px(6.))
        .overflow_hidden()
        .border_1()
        .border_color(colors.border)
        .bg(colors.bg)
        .flex()
        .child(
            lines()
                .w(relative(0.3))
                .flex_none()
                .rounded_l(px(5.))
                .bg(colors.surface)
                .border_r_1()
                .border_color(colors.border)
                .child(line(colors.muted, 0.9))
                .child(line(colors.muted.opacity(0.6), 0.65))
                .child(line(colors.muted.opacity(0.6), 0.8)),
        )
        .child(
            lines()
                .flex_1()
                .min_w_0()
                .child(line(colors.text, 0.7))
                .child(
                    div()
                        .flex()
                        .gap(px(3.))
                        .child(line(theme.syntax.keyword, 0.2))
                        .child(line(theme.syntax.function, 0.3))
                        .child(line(theme.syntax.string, 0.25)),
                )
                .child(line(colors.muted, 0.5))
                .child(
                    div()
                        .mt_auto()
                        .h(px(12.))
                        .px(px(3.))
                        .flex()
                        .items_center()
                        .justify_end()
                        .rounded(px(3.))
                        .bg(colors.raised)
                        .child(div().h(px(6.)).w(px(11.)).rounded(px(2.)).bg(colors.accent)),
                ),
        )
}

pub(crate) fn name(id: &str, cx: &App) -> Option<SharedString> {
    custom(id, cx).map(CustomTheme::name)
}

fn custom<'a>(id: &str, cx: &'a App) -> Option<&'a CustomTheme> {
    theme::custom(cx).iter().find(|theme| theme.id == id)
}

// A custom theme's own page.
pub(crate) fn theme_items(id: &SharedString, cx: &App) -> Vec<Item> {
    let item =
        |label: &'static str, section: &'static str, row: fn(&CustomTheme, &App) -> AnyElement| {
            let id = id.clone();
            Item::build(label, Vec::new(), move |cx| match custom(&id, cx) {
                Some(theme) => row(theme, cx),
                None => div().into_any_element(),
            })
            .section(section)
        };
    let cells = |label, section, row| {
        let mut item = item(label, section, row);
        item.bleeds = true;
        item
    };
    let broken = custom(id, cx).is_some_and(|theme| theme.error.is_some());
    let mut items = Vec::new();
    if broken {
        items.push(item("Problem", "General", |theme, cx| {
            broken_row(&theme.id, cx)
        }));
    }
    items.extend([
        item("Name", "General", name_row),
        item("Starts from", "General", base_row),
        item("Background", "Main colors", |theme, _| {
            main_row(
                theme,
                "bg",
                "Background",
                "Panels, borders and hovers follow it",
            )
        }),
        item("Text", "Main colors", |theme, _| {
            main_row(theme, "text", "Text", "Secondary text follows it")
        }),
        item("Accent", "Main colors", |theme, _| {
            main_row(
                theme,
                "accent",
                "Accent",
                "Main buttons, switches and sliders",
            )
        }),
        cells("Interface", "Interface", |theme, _| {
            let main = ["bg", "text", "accent"];
            let keys = Theme::keys(Part::Ui).filter(|key| !main.contains(&key.name));
            grid(theme, keys)
        }),
        cells("Code", "Code", |theme, cx| {
            div()
                .child(sample(cx))
                .child(grid(theme, Theme::keys(Part::Syntax)))
                .into_any_element()
        }),
        cells("Terminal colors", "Terminal", |theme, _| {
            grid(theme, Theme::keys(Part::Terminal))
        }),
        item("Copy as JSON", "Theme", |theme, _| {
            let id = theme.id.clone();
            row_with_reset(
                "Copy as JSON".into(),
                (
                    "To share it or paste it on another device".into(),
                    Color::Muted,
                ),
                None,
                Button::new("settings-theme-copy")
                    .label("Copy")
                    .on_click(move |_, _, cx| copy_json(&id, cx)),
            )
        }),
        item("Theme file", "Theme", |theme, _| {
            let path = theme.path.clone();
            row_with_reset(
                "Theme file".into(),
                (display_path(&path), Color::Muted),
                None,
                Button::new("settings-theme-file")
                    .label("Open")
                    .on_click(move |_, _, cx| cx.open_with_system(&path)),
            )
        }),
        item("Delete theme", "Theme", |theme, _| {
            let id = theme.id.clone();
            row_with_reset(
                "Delete theme".into(),
                ("Deletes its file".into(), Color::Muted),
                None,
                Button::new("settings-theme-delete")
                    .label("Delete")
                    .variant(ButtonVariant::Destructive)
                    .on_click(move |_, _, cx| delete(&id, cx)),
            )
        }),
    ]);
    items
}

fn name_row(theme: &CustomTheme, _: &App) -> AnyElement {
    let id = theme.id.clone();
    row_with_reset(
        "Name".into(),
        ("What it's called in the list".into(), Color::Muted),
        None,
        div().w(CONTROL_WIDTH).child(TextSetting {
            id: format!("theme-name-{id}").into(),
            text: theme.file.name.clone().into(),
            placeholder: "Name",
            on_change: Rc::new(move |name, cx| theme::edit(&id, |file| file.name = name, cx)),
        }),
    )
}

fn base_row(theme: &CustomTheme, _: &App) -> AnyElement {
    let id = theme.id.clone();
    let options = theme::builtins()
        .map(|(id, theme)| SelectOption::new(SharedString::from(id), theme.name.clone()))
        .collect();
    row_with_reset(
        "Starts from".into(),
        (
            "Where the colors you haven't changed come from".into(),
            Color::Muted,
        ),
        None,
        div().w(CONTROL_WIDTH).child(
            Select::new("settings-theme-base", options)
                .value(Some(SharedString::from(theme.file.base_id().to_owned())))
                .full_width(true)
                .on_change(move |base: &SharedString, _, cx| {
                    let base = base.to_string();
                    theme::edit(&id, |file| file.base = Some(base), cx);
                }),
        ),
    )
}

fn main_row(
    custom: &CustomTheme,
    name: &'static str,
    label: &'static str,
    description: &'static str,
) -> AnyElement {
    let Some(theme) = &custom.theme else {
        return div().into_any_element();
    };
    let key = ColorKey::ui(name);
    let color = theme.color(key);
    let description = match theme.is_faint(key) {
        true => ("Hard to read on the background".into(), Color::Warning),
        false => (description.into(), Color::Muted),
    };
    let well = Well(
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(swatch(color))
            .child(Text::new(hex(color)).size(TextSize::Small).monospace(true))
            .into_any_element(),
    );
    row_with_reset(
        label.into(),
        description,
        Some(reset_dot(custom, key)),
        picker(custom, key, color, well).align(Align::End),
    )
}

fn grid(custom: &CustomTheme, keys: impl Iterator<Item = ColorKey>) -> AnyElement {
    let theme = custom.theme.clone();
    let cells: Vec<_> = (keys)
        .filter_map(|key| {
            let theme = theme.as_ref()?;
            let color = theme.color(key);
            let well = Well(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(swatch(color))
                    .child(Text::new(label(key)))
                    .into_any_element(),
            );
            let id = SharedString::from(format!("settings-faint-{}", element(custom, key)));
            let faint = theme.is_faint(key).then(|| {
                div()
                    .id(id)
                    .child(
                        Icon::new(IconName::DangerTriangle)
                            .icon_size(IconSize::Small)
                            .color(Color::Warning),
                    )
                    .with_tooltip(Tooltip::new(match key.name {
                        "accentFg" => "Hard to read on the accent",
                        _ => "Hard to read on the background",
                    }))
            });
            Some(
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(picker(custom, key, color, well))
                    .children(faint)
                    .child(reset_dot(custom, key)),
            )
        })
        .collect();
    div()
        .px(CARD_PADDING - px(6.))
        .py(px(10.))
        .grid()
        .grid_cols(CELLS)
        .gap(px(2.))
        .children(cells)
        .into_any_element()
}

// What opens a color's picker.
#[derive(IntoElement)]
struct Well(AnyElement);

impl RenderOnce for Well {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let hover = cx.theme().colors.hover;
        div()
            .px(px(6.))
            .py(px(5.))
            .rounded(px(6.))
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .child(self.0)
    }
}

fn swatch(color: gpui::Hsla) -> impl IntoElement {
    Swatch(color)
}

#[derive(IntoElement)]
struct Swatch(gpui::Hsla);

impl RenderOnce for Swatch {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        div()
            .flex_none()
            .size(px(20.))
            .rounded(px(5.))
            .border_1()
            // Seen around any color, the background's too.
            .border_color(cx.theme().colors.text.opacity(0.25))
            .bg(self.0)
    }
}

fn element(custom: &CustomTheme, key: ColorKey) -> String {
    format!("{}-{:?}-{}", custom.id, key.part, key.name)
}

fn picker(custom: &CustomTheme, key: ColorKey, color: gpui::Hsla, well: Well) -> ColorPicker {
    let id = custom.id.clone();
    let element = SharedString::from(format!("settings-color-{}", element(custom, key)));
    ColorPicker::new(element, color)
        .trigger(well)
        .on_change(move |color, _, cx| {
            theme::edit(&id, |file| file.set(key, Some(color)), cx);
        })
}

fn reset_dot(custom: &CustomTheme, key: ColorKey) -> AnyElement {
    let id = custom.id.clone();
    ResetDot {
        id: element(custom, key).into(),
        modified: custom.file.sets(key),
        on_reset: Rc::new(move |cx| theme::edit(&id, |file| file.set(key, None), cx)),
    }
    .into_any_element()
}

fn label(key: ColorKey) -> SharedString {
    let label = match (key.part, key.name) {
        (Part::Ui, "surface") => "Panels",
        (Part::Ui, "raised") => "Menus and fields",
        (Part::Ui, "hover") => "Hover",
        (Part::Ui, "border") => "Borders",
        (Part::Ui, "muted") => "Secondary text",
        (Part::Ui, "accentFg") => "Text on accent",
        (Part::Syntax, "inserted") => "Added",
        (Part::Syntax, "deleted") => "Removed",
        (_, name) => return spaced(name).into(),
    };
    label.into()
}

// `brightBlack` as "Bright black".
fn spaced(name: &str) -> String {
    let mut text = String::new();
    for (i, c) in name.chars().enumerate() {
        if i == 0 {
            text.extend(c.to_uppercase());
        } else if c.is_uppercase() {
            text.push(' ');
            text.extend(c.to_lowercase());
        } else {
            text.push(c);
        }
    }
    text
}

// Code to see the colors on; the rest of the dialog shows the others by itself.
fn sample(cx: &App) -> impl IntoElement + use<> {
    let (colors, syntax) = (&cx.theme().colors, &cx.theme().syntax);
    let plain = colors.text;
    let lines = [
        vec![("// Say hello to everyone here", syntax.comment)],
        vec![
            ("fn ", syntax.keyword),
            ("greet", syntax.function),
            ("(names: &[", plain),
            ("Name", syntax.r#type),
            ("]) {", plain),
        ],
        vec![
            ("    for ", syntax.keyword),
            ("name ", plain),
            ("in ", syntax.keyword),
            ("names.", plain),
            ("iter", syntax.function),
            ("().", plain),
            ("take", syntax.function),
            ("(", plain),
            ("12", syntax.number),
            (") {", plain),
        ],
        vec![
            ("        println!", syntax.function),
            ("(", plain),
            ("\"Saluton, {}\"", syntax.string),
            (", name.", plain),
            ("first", syntax.property),
            (");", plain),
        ],
    ];
    div()
        .mx(CARD_PADDING)
        .mt(px(14.))
        .px(px(12.))
        .py(px(10.))
        .rounded(px(7.))
        .bg(colors.bg)
        .border_1()
        .border_color(colors.border)
        .font_family(MONOSPACE)
        .text_size(px(12.))
        .line_height(px(19.))
        .children(lines.into_iter().map(|line| {
            div().flex().whitespace_nowrap().children(
                (line.into_iter()).map(|(text, color)| div().text_color(color).child(text)),
            )
        }))
}
