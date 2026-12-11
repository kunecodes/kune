mod view;

use std::{rc::Rc, sync::Arc};

use gpui::{App, ElementId, IntoElement, KeyBinding, RenderOnce, Window, actions, px};
use ui::{Modal, ModalWidth};

use view::PaletteView;

actions!(
    command_palette,
    [SelectNext, SelectPrev, SelectFirst, SelectLast]
);

const CONTEXT: &str = "CommandPalette";

type DismissHandler = Rc<dyn Fn(&mut Window, &mut App)>;

/// Binds the list's navigation keys. Call once at startup.
pub fn init(cx: &mut App) {
    let context = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("down", SelectNext, context),
        KeyBinding::new("up", SelectPrev, context),
        KeyBinding::new("pageup", SelectFirst, context),
        KeyBinding::new("pagedown", SelectLast, context),
    ]);
}

/// Searches the registered [`keymap`] commands and runs the chosen one. Controlled like
/// [`Modal`]: render it with `.open(bool)` from your state and set that to `false` in
/// `on_dismiss`, which running a command also calls.
#[derive(IntoElement)]
pub struct CommandPalette {
    id: ElementId,
    open: bool,
    on_dismiss: Option<DismissHandler>,
}

impl CommandPalette {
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

    /// Called by escape, an overlay click and after running a command. Close the palette here.
    pub fn on_dismiss(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_dismiss = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for CommandPalette {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let view = window.use_keyed_state(
            ElementId::NamedChild(Arc::new(self.id.clone()), "view".into()),
            cx,
            PaletteView::new,
        );
        let on_dismiss = self.on_dismiss.clone();
        view.update(cx, |view, cx| {
            view.on_dismiss = on_dismiss;
            view.set_open(self.open, window, cx);
        });

        let modal = Modal::new(self.id)
            .open(self.open)
            .bare(true)
            .width(ModalWidth::Large)
            .align_top(px(72.))
            .content(view);
        match self.on_dismiss {
            Some(on_dismiss) => modal.on_dismiss(move |window, cx| on_dismiss(window, cx)),
            None => modal,
        }
    }
}
