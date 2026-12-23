use std::rc::Rc;

use gpui::{Bounds, Entity, IntoElement, ParentElement, Pixels, Point, Styled, div, point, px};
use gpui_base::{
    ScrollbarHandle,
    input::{EditorScrollbarContext, EditorScrollbarRenderer, EditorState},
};
use ui::{ScrollTarget, Scrollbar, Scrolled};

use crate::gutter::Marks;

// The engine counts its margin after the longest line twice.
const COUNTED_TWICE: Pixels = px(10.);

struct Scroll {
    editor: EditorScrollbarContext,
    bounds: Bounds<Pixels>,
}

impl Scrolled for Scroll {
    fn bounds(&self) -> Bounds<Pixels> {
        self.bounds
    }

    fn max_offset(&self) -> Point<Pixels> {
        let hidden = self.editor.content_size() - self.editor.viewport_bounds().size;
        point(
            (hidden.width - COUNTED_TWICE).max(px(0.)),
            hidden.height.max(px(0.)),
        )
    }

    fn offset(&self) -> Point<Pixels> {
        self.editor.offset()
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        self.editor.set_offset(offset);
    }
}

// Kune's scrollbars in place of the engine's, with the changes marked on the vertical one.
pub(crate) fn renderer(
    editor: &Entity<EditorState>,
    marks: &Entity<Marks>,
) -> EditorScrollbarRenderer {
    // The editor holds this.
    let (editor, marks) = (editor.downgrade(), marks.downgrade());
    Rc::new(move |context, _, cx| {
        let text = context.viewport_bounds();
        // The engine leaves out the line numbers, where the wheel scrolls too.
        let left = (editor.upgrade()).map_or(text.left(), |editor| {
            editor.read(cx).input_bounds().left().min(text.left())
        });
        let whole = Bounds::from_corners(point(left, text.top()), text.bottom_right());
        let height = context.content_size().height;
        let marks = (marks.upgrade())
            .map_or_else(Vec::new, |marks| marks.read(cx).scroll_marks(height, cx));
        let target = |bounds| {
            ScrollTarget::Other(Rc::new(Scroll {
                editor: context.clone(),
                bounds,
            }))
        };
        div()
            .size_full()
            .child(Scrollbar::vertical(target(whole)).marks(marks))
            .child(Scrollbar::horizontal(target(text)))
            .into_any_element()
    })
}
