mod categories;
mod view;

use std::{rc::Rc, sync::Arc};

use gpui::{App, ElementId, IntoElement, RenderOnce, Window, px};
use ui::{Modal, ModalWidth};

use view::SettingsView;

type DismissHandler = Rc<dyn Fn(&mut Window, &mut App)>;

/// The settings dialog: search and categories on the left, the chosen category's settings on
/// the right. Controlled like [`Modal`]: render it with `.open(bool)` from your state and set
/// that to `false` in `on_dismiss`.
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
        });

        let modal = Modal::new(self.id)
            .open(self.open)
            .bare(true)
            .width(ModalWidth::XLarge)
            .height(px(600.))
            .content(view);
        match self.on_dismiss {
            Some(on_dismiss) => modal.on_dismiss(move |window, cx| on_dismiss(window, cx)),
            None => modal,
        }
    }
}
