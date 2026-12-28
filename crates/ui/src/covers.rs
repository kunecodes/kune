use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};

use gpui::{App, Bounds, ElementId, IntoElement, Pixels, Styled, Window, WindowId, canvas};

/// A floating element's place in the window.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Cover {
    pub bounds: Bounds<Pixels>,
    /// It takes over the whole window, as a modal does.
    pub whole: bool,
}

struct Entry {
    window: WindowId,
    cover: Cell<Cover>,
}

thread_local! {
    static COVERS: RefCell<Vec<Weak<Entry>>> = const { RefCell::new(Vec::new()) };
}

// Kept in element state, which outlives frames that reuse a cached view and goes with the
// element, so only what's on screen is listed. Call it from prepaint.
pub(crate) fn cover(bounds: Bounds<Pixels>, whole: bool, window: &mut Window) {
    let id = window.window_handle().window_id();
    let cover = Cover { bounds, whole };
    window.with_global_id(ElementId::from("ui-cover"), |global, window| {
        window.with_element_state(global, |entry: Option<Rc<Entry>>, _| {
            let entry = entry.unwrap_or_else(|| {
                let entry = Rc::new(Entry {
                    window: id,
                    cover: Cell::new(cover),
                });
                COVERS.with_borrow_mut(|covers| covers.push(Rc::downgrade(&entry)));
                entry
            });
            entry.cover.set(cover);
            ((), entry)
        })
    });
}

// A child that marks its parent's bounds.
pub(crate) fn cover_probe() -> impl IntoElement {
    canvas(
        |bounds, window, _: &mut App| cover(bounds, false, window),
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// The menus, dialogs, tooltips and toasts on screen, for what GPUI can't draw over: a native
/// child window. Right only once the frame is drawn.
pub fn covers(window: &Window) -> Vec<Cover> {
    let id = window.window_handle().window_id();
    COVERS.with_borrow_mut(|covers| {
        covers.retain(|entry| entry.strong_count() > 0);
        (covers.iter().filter_map(Weak::upgrade))
            .filter(|entry| entry.window == id)
            .map(|entry| entry.cover.get())
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use gpui::{
        Context, InteractiveElement, ParentElement, Render, TestAppContext, deferred, div,
        prelude::FluentBuilder, px, size,
    };

    use super::*;
    use crate::{Placement, modal::FillWindow};

    struct Shell {
        menu: bool,
        modal: bool,
    }

    impl Render for Shell {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let target = Bounds::new(gpui::point(px(100.), px(100.)), size(px(20.), px(20.)));
            div()
                .id("shell")
                .size_full()
                .when(self.menu, |this| {
                    this.child(deferred(Placement::new(
                        target,
                        div().w(px(80.)).h(px(40.)),
                    )))
                })
                .when(self.modal, |this| {
                    this.child(
                        div()
                            .id("modal")
                            .child(deferred(FillWindow(div().into_any_element()))),
                    )
                })
        }
    }

    #[gpui::test]
    fn lists_only_whats_on_screen(cx: &mut TestAppContext) {
        let (shell, cx) = cx.add_window_view(|_, _| Shell {
            menu: true,
            modal: false,
        });
        let covers_now = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            cx.update(|window, _| covers(window))
        };
        let shown = covers_now(cx);
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].bounds.size, size(px(80.), px(40.)));
        assert!(!shown[0].whole);

        shell.update(cx, |shell, cx| {
            shell.menu = false;
            cx.notify();
        });
        assert_eq!(covers_now(cx), []);

        shell.update(cx, |shell, cx| {
            shell.modal = true;
            cx.notify();
        });
        let shown = covers_now(cx);
        assert!(shown.len() == 1 && shown[0].whole);
    }
}
