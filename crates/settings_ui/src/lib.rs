mod account;
mod apps;
mod categories;
mod devices;
mod folder_browser;
mod keyboard;
mod project_secrets;
mod projects;
mod providers;
mod terminal;
mod themes;
mod updates;
mod view;
mod voice;
mod worktrees;

use std::{rc::Rc, sync::Arc};

use client::ProjectRef;
use gpui::{
    App, ElementId, Global, IntoElement, Pixels, RenderOnce, SharedString, Window, actions, px,
};
use ui::{Modal, ModalWidth};

pub use categories::display_path;
pub use folder_browser::{FolderBrowser, folder_browser_modal};
pub use projects::{removal_note, remove_project};
pub use providers::SignInPanel;
pub use updates::{UpdateButton, download_fraction, download_size, highlights, threads};

use categories::Category;
use view::SettingsView;

// `MakeTheme` asks an agent for one, in a new thread.
actions!(settings_ui, [ShowDeviceSettings, OpenSettings, MakeTheme]);

// Fractions of the window. The minimums are what the rows were laid out for; `Modal` still
// keeps the dialog inside a smaller window. The maximums stop it sprawling on big screens.
const WIDTH: f32 = 0.6;
const HEIGHT: f32 = 0.75;
const MIN_WIDTH: Pixels = px(960.);
const MIN_HEIGHT: Pixels = px(640.);
const MAX_WIDTH: Pixels = px(1120.);
const MAX_HEIGHT: Pixels = px(900.);

// The page to show next, asked for from outside the view.
struct Requested {
    category: Category,
    page: Option<Page>,
}

// A page of its own under a category, instead of the category's.
#[derive(Clone, PartialEq)]
pub(crate) enum Page {
    Project(ProjectRef),
    Theme(SharedString),
}

impl Global for Requested {}

// Makes the dialog show Devices, now if it's open or else when it next opens. Whoever renders
// it opens it, e.g. on `ShowDeviceSettings`.
pub fn show_devices(cx: &mut App) {
    cx.set_global(Requested {
        category: Category::Devices,
        page: None,
    });
}

// The same for Providers, which has the agents' usage; `OpenSettings` opens the dialog on it.
pub fn show_usage(cx: &mut App) {
    cx.set_global(Requested {
        category: Category::Providers,
        page: None,
    });
}

// The same for Voice.
pub fn show_voice(cx: &mut App) {
    cx.set_global(Requested {
        category: Category::Voice,
        page: None,
    });
}

// The same for a project's own page.
pub(crate) fn show_project(project: ProjectRef, cx: &mut App) {
    cx.set_global(Requested {
        category: Category::Projects,
        page: Some(Page::Project(project)),
    });
}

// The same for a custom theme's.
pub(crate) fn show_theme(id: SharedString, cx: &mut App) {
    cx.set_global(Requested {
        category: Category::Appearance,
        page: Some(Page::Theme(id)),
    });
}

type DismissHandler = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct SettingsModal {
    id: ElementId,
    open: bool,
    on_dismiss: Option<DismissHandler>,
}

impl SettingsModal {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            open: true,
            on_dismiss: None,
        }
    }

    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    /// Called by the × button, an overlay click and escape. Close the dialog here.
    pub fn on_dismiss(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_dismiss = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for SettingsModal {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let view = window.use_keyed_state(
            ElementId::NamedChild(Arc::new(self.id.clone()), "view".into()),
            cx,
            SettingsView::new,
        );
        let on_dismiss = self.on_dismiss.clone();
        view.update(cx, |view, cx| {
            view.on_dismiss = on_dismiss;
            view.set_open(self.open, window, cx);
            if self.open && cx.has_global::<Requested>() {
                let Requested { category, page } = cx.remove_global::<Requested>();
                view.select(category, cx);
                view.page = page;
            }
            view.preview_theme(cx);
        });

        let viewport = window.viewport_size();
        let width = (viewport.width * WIDTH).clamp(MIN_WIDTH, MAX_WIDTH);
        let height = (viewport.height * HEIGHT).clamp(MIN_HEIGHT, MAX_HEIGHT);
        let modal = Modal::new(self.id)
            .open(self.open)
            .bare(true)
            .width(ModalWidth::Custom(width))
            .height(height)
            .content(view);
        match self.on_dismiss {
            Some(on_dismiss) => modal.on_dismiss(move |window, cx| on_dismiss(window, cx)),
            None => modal,
        }
    }
}
