mod entries;
mod matching;
#[cfg(test)]
mod tests;
mod view;

use std::{rc::Rc, sync::Arc};

use client::ProjectRef;
use gpui::{App, ElementId, IntoElement, KeyBinding, RenderOnce, Window, actions, px};
use ui::{Modal, ModalWidth};

use view::PaletteView;

actions!(
    command_palette,
    [
        SelectNext,
        SelectPrev,
        SelectFirst,
        SelectLast,
        OpenInNewTab
    ]
);

const CONTEXT: &str = "CommandPalette";
// As deep as the text input's own binding of the keys, which this one wins over by coming later.
const INPUT_CONTEXT: &str = "CommandPalette > TextInput";
// `KeyBinding::new` can't resolve `secondary-`.
const NEW_TAB_KEYS: &str = if cfg!(target_os = "macos") {
    "cmd-enter"
} else {
    "ctrl-enter"
};

type DismissHandler = Rc<dyn Fn(&mut Window, &mut App)>;

// Call after `ui::init`.
pub fn init(cx: &mut App) {
    let context = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("down", SelectNext, context),
        KeyBinding::new("up", SelectPrev, context),
        KeyBinding::new("pageup", SelectFirst, context),
        KeyBinding::new("pagedown", SelectLast, context),
        KeyBinding::new(NEW_TAB_KEYS, OpenInNewTab, Some(INPUT_CONTEXT)),
    ]);
}

/// Choosing an entry also calls `on_dismiss`.
#[derive(IntoElement)]
pub struct CommandPalette {
    id: ElementId,
    open: bool,
    project: Option<ProjectRef>,
    on_dismiss: Option<DismissHandler>,
}

impl CommandPalette {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            open: true,
            project: None,
            on_dismiss: None,
        }
    }

    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    // Where a chat started from the query goes.
    pub fn project(mut self, project: Option<ProjectRef>) -> Self {
        self.project = project;
        self
    }

    /// Called by escape, an overlay click and after choosing an entry. Close the palette here.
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
            view.project = self.project;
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
