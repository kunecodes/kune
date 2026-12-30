use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext, Context, Entity, IntoElement, ParentElement, RenderOnce,
    SharedString, Styled, Subscription, Window, div,
};
use protocol::HostPath;
use settings::{BranchNaming, Settings, SyncedSettings, WorktreeLocation, WorktreeStart};
use ui::{Select, SelectOption, TextInput, TextInputEvent};

use crate::{
    categories::{CONTROL_WIDTH, Item, display_path, setting_row, switch_row},
    folder_browser::{FolderBrowser, OpenBrowser, open_browser, open_browser_modal},
};

pub(crate) fn items() -> Vec<Item> {
    vec![
        Item::new(
            "Use for new threads",
            &["worktree", "default", "isolate", "parallel", "checkout"],
            default_row,
        )
        .section("New worktrees"),
        Item::new(
            "Start from",
            &["worktree", "base", "branch", "main", "default", "current"],
            base_row,
        )
        .section("New worktrees"),
        Item::new(
            "Copy ignored files",
            &["worktree", "env", ".env", "gitignore", "secrets", "config"],
            files_row,
        )
        .section("New worktrees"),
        Item::new(
            "Branch prefix",
            &["worktree", "kune/", "name", "branch"],
            prefix_row,
        )
        .section("Branches"),
        Item::new(
            "Branch names",
            &["worktree", "naming", "title", "prompt", "model", "generate"],
            naming_row,
        )
        .section("Branches"),
        Item::new(
            "Location",
            &["worktree", "folder", "directory", "path", "where"],
            location_row,
        )
        .section("Storage"),
        Item::new(
            "Remove when done",
            &[
                "worktree", "delete", "clean up", "cleanup", "disk", "space", "archive",
            ],
            remove_row,
        )
        .section("Storage"),
    ]
}

fn default_row(cx: &App) -> AnyElement {
    switch_row(
        "Use for new threads",
        "Each new thread can still switch, from the project under its composer",
        |settings| settings.default_worktree,
        |settings, on| settings.default_worktree = on,
        cx,
    )
}

fn base_row(cx: &App) -> AnyElement {
    let options = vec![
        SelectOption::new(WorktreeStart::CurrentBranch, "Current branch"),
        SelectOption::new(WorktreeStart::DefaultBranch, "Default branch"),
    ];
    let current = cx.settings().worktree_base;
    let description = match current {
        WorktreeStart::CurrentBranch => "The branch the project's folder is on",
        WorktreeStart::DefaultBranch => "Usually main, as last fetched",
    };
    setting_row(
        "Start from",
        description,
        current != WorktreeStart::default(),
        |cx| cx.update_settings(|settings| settings.worktree_base = WorktreeStart::default()),
        div().w(CONTROL_WIDTH).child(
            Select::new("settings-worktree-base", options)
                .value(Some(current))
                .full_width(true)
                .on_change(|base: &WorktreeStart, _, cx| {
                    let base = *base;
                    cx.update_settings(|settings| settings.worktree_base = base);
                }),
        ),
    )
}

fn files_row(cx: &App) -> AnyElement {
    text_row(
        "Copy ignored files",
        "Git leaves them out of a worktree. Separate patterns with commas",
        "None",
        |settings| &settings.worktree_files,
        |settings, text| settings.worktree_files = text,
        cx,
    )
}

fn prefix_row(cx: &App) -> AnyElement {
    let example = format!("Like {}fix-login-redirect", cx.settings().branch_prefix());
    text_row(
        "Branch prefix",
        example,
        "No prefix",
        |settings| &settings.branch_prefix,
        |settings, text| settings.branch_prefix = text,
        cx,
    )
}

fn naming_row(cx: &App) -> AnyElement {
    let options = vec![
        SelectOption::new(BranchNaming::Title, "Generated title"),
        SelectOption::new(BranchNaming::FirstMessage, "First message"),
    ];
    let current = cx.settings().branch_naming;
    let description = match current {
        BranchNaming::Title => "Renamed once the text generation model has a title",
        BranchNaming::FirstMessage => "Its first words, without asking a model",
    };
    setting_row(
        "Branch names",
        description,
        current != BranchNaming::default(),
        |cx| cx.update_settings(|settings| settings.branch_naming = BranchNaming::default()),
        div().w(CONTROL_WIDTH).child(
            Select::new("settings-branch-naming", options)
                .value(Some(current))
                .full_width(true)
                .on_change(|naming: &BranchNaming, _, cx| {
                    let naming = *naming;
                    cx.update_settings(|settings| settings.branch_naming = naming);
                }),
        ),
    )
}

#[derive(Clone, Copy, PartialEq)]
enum Place {
    DataFolder,
    BesideProject,
    Folder,
}

// A device setting: paths are this device's.
fn location_row(cx: &App) -> AnyElement {
    let location = &cx.device_settings().worktree_location;
    let (place, description): (_, SharedString) = match location {
        WorktreeLocation::DataFolder => (Place::DataFolder, display_path(paths::worktrees_dir())),
        WorktreeLocation::BesideProject => {
            (Place::BesideProject, "In “<project>-worktrees”".into())
        }
        WorktreeLocation::Folder { path } => (Place::Folder, display_path(path)),
    };
    setting_row(
        "Location",
        description,
        *location != WorktreeLocation::default(),
        |cx| set_location(WorktreeLocation::default(), cx),
        LocationSelect(place),
    )
}

#[derive(IntoElement)]
struct LocationSelect(Place);

impl RenderOnce for LocationSelect {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let browser =
            window.use_keyed_state("settings-worktree-browser", cx, |_, _| OpenBrowser::None);
        let modal = open_browser_modal("settings-worktree-folders", &browser, cx);
        let options = vec![
            SelectOption::new(Place::DataFolder, "Kune's folder"),
            SelectOption::new(Place::BesideProject, "Next to the project"),
            SelectOption::new(Place::Folder, "Choose a folder…"),
        ];
        div()
            .w(CONTROL_WIDTH)
            .child(
                Select::new("settings-worktree-location", options)
                    .value(Some(self.0))
                    .full_width(true)
                    .on_change(move |place: &Place, window, cx| match place {
                        Place::DataFolder => set_location(WorktreeLocation::DataFolder, cx),
                        Place::BesideProject => set_location(WorktreeLocation::BesideProject, cx),
                        Place::Folder => {
                            let folders = cx.new(|cx| {
                                FolderBrowser::choose(false, choose_location, window, cx)
                            });
                            open_browser(&browser, folders, cx);
                        }
                    }),
            )
            .children(modal)
    }
}

fn set_location(location: WorktreeLocation, cx: &mut App) {
    cx.update_device_settings(|settings| settings.worktree_location = location);
}

fn choose_location(path: HostPath, cx: &mut App) {
    let path = path.as_path().to_path_buf();
    set_location(WorktreeLocation::Folder { path }, cx);
}

fn remove_row(cx: &App) -> AnyElement {
    switch_row(
        "Remove when done",
        "Once its thread is, if everything is committed. Ignored files are lost",
        |settings| settings.remove_archived_worktrees,
        |settings, on| settings.remove_archived_worktrees = on,
        cx,
    )
}

fn text_row(
    label: &'static str,
    description: impl Into<SharedString>,
    placeholder: &'static str,
    get: fn(&SyncedSettings) -> &String,
    set: fn(&mut SyncedSettings, String),
    cx: &App,
) -> AnyElement {
    let default = SyncedSettings::default();
    let text = get(cx.settings()).clone();
    let modified = text != *get(&default);
    setting_row(
        label,
        description,
        modified,
        move |cx| cx.update_settings(|settings| set(settings, get(&default).clone())),
        div().w(CONTROL_WIDTH).child(TextSetting {
            id: label.into(),
            text: text.into(),
            placeholder,
            on_change: Rc::new(move |text, cx| {
                cx.update_settings(|settings| set(settings, text));
            }),
        }),
    )
}

pub(crate) type OnText = Rc<dyn Fn(String, &mut App)>;

// Saves as it's typed, and follows changes made elsewhere: a reset, or the file.
#[derive(IntoElement)]
pub(crate) struct TextSetting {
    pub id: SharedString,
    pub text: SharedString,
    pub placeholder: &'static str,
    pub on_change: OnText,
}

struct Field {
    input: Entity<TextInput>,
    _changed: Subscription,
}

impl Field {
    fn new(
        text: SharedString,
        placeholder: &'static str,
        on_change: OnText,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| {
            TextInput::new(window, cx)
                .text(text)
                .placeholder(placeholder)
        });
        let _changed = cx.subscribe(&input, move |_, input, event: &TextInputEvent, cx| {
            if matches!(event, TextInputEvent::Changed) {
                let text = input.read(cx).value().to_string();
                on_change(text, cx);
            }
        });
        Self { input, _changed }
    }
}

impl RenderOnce for TextSetting {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let key = SharedString::from(format!("settings-text-{}", self.id));
        let field = window.use_keyed_state(key, cx, {
            let (text, on_change) = (self.text.clone(), self.on_change);
            move |window, cx| Field::new(text, self.placeholder, on_change, window, cx)
        });
        let input = field.read(cx).input.clone();
        if *input.read(cx).value() != self.text {
            input.update(cx, |input, cx| input.set_text(self.text, cx));
        }
        input
    }
}
