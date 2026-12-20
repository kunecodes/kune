mod archived;
mod categories;
mod devices;
mod providers;
mod view;
mod worktrees;

use std::{rc::Rc, sync::Arc};

use client::ThreadRef;
use gpui::{App, ElementId, Global, IntoElement, RenderOnce, Window, actions, px};
use ui::{Modal, ModalWidth};

use categories::Category;
use view::SettingsView;

actions!(settings_ui, [ShowDeviceSettings]);

// The category to show next, asked for from outside the dialog.
struct Requested(Category);

impl Global for Requested {}

// Makes the dialog show Devices, now if it's open or else when it next opens. Whoever renders
// it opens it, e.g. on `ShowDeviceSettings`.
pub fn show_devices(cx: &mut App) {
    cx.set_global(Requested(Category::Devices));
}

type DismissHandler = Rc<dyn Fn(&mut Window, &mut App)>;
type OpenThreadHandler = Rc<dyn Fn(ThreadRef, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct SettingsModal {
    id: ElementId,
    open: bool,
    on_dismiss: Option<DismissHandler>,
    on_open_thread: Option<OpenThreadHandler>,
}

impl SettingsModal {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            open: true,
            on_dismiss: None,
            on_open_thread: None,
        }
    }

    pub fn on_open_thread(
        mut self,
        handler: impl Fn(ThreadRef, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_open_thread = Some(Rc::new(handler));
        self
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
        let on_open_thread = self.on_open_thread;
        view.update(cx, |view, cx| {
            view.on_dismiss = on_dismiss;
            view.on_open_thread = on_open_thread;
            view.set_open(self.open, window, cx);
            if self.open && cx.has_global::<Requested>() {
                let Requested(category) = cx.remove_global::<Requested>();
                view.select(category, cx);
            }
        });

        let modal = Modal::new(self.id)
            .open(self.open)
            .bare(true)
            .width(ModalWidth::XLarge)
            .height(px(640.))
            .content(view);
        match self.on_dismiss {
            Some(on_dismiss) => modal.on_dismiss(move |window, cx| on_dismiss(window, cx)),
            None => modal,
        }
    }
}
