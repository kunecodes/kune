use std::{rc::Rc, sync::Arc};

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, Empty, FocusHandle, FontWeight, GlobalElementId,
    InspectorElementId, InteractiveElement, IntoElement, KeyBinding, LayoutId, MouseButton,
    ParentElement, Pixels, Point, RenderOnce, ScrollHandle, SharedString,
    StatefulInteractiveElement, Style, Styled, Window, actions, black, deferred, div,
    prelude::FluentBuilder, px,
};
use theme::ActiveTheme;

use crate::{
    Button, ButtonSize, ButtonVariant, Color, IconName, Scrollbar, Text, TextSize,
    animation::{Presence, inert},
    covers::cover,
};

const CONTEXT: &str = "Modal";
const RISE: Pixels = px(6.);

actions!(modal, [Dismiss, FocusNext, FocusPrev]);

pub(crate) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("escape", Dismiss, Some(CONTEXT)),
        KeyBinding::new("tab", FocusNext, Some(CONTEXT)),
        KeyBinding::new("shift-tab", FocusPrev, Some(CONTEXT)),
    ]);
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ModalWidth {
    Small,
    #[default]
    Medium,
    Large,
    XLarge,
    Custom(Pixels),
}

impl ModalWidth {
    pub fn px(self) -> Pixels {
        match self {
            ModalWidth::Small => px(360.),
            ModalWidth::Medium => px(480.),
            ModalWidth::Large => px(640.),
            ModalWidth::XLarge => px(960.),
            ModalWidth::Custom(width) => width,
        }
    }
}

type Handler = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Modal {
    id: ElementId,
    title: Option<SharedString>,
    description: Option<SharedString>,
    content: Option<AnyElement>,
    footer: Option<AnyElement>,
    width: ModalWidth,
    height: Option<Pixels>,
    top: Option<Pixels>,
    bare: bool,
    show_close: bool,
    dismiss_on_overlay_click: bool,
    dismiss_on_escape: bool,
    on_dismiss: Option<Handler>,
    open: bool,
}

impl Modal {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            title: None,
            description: None,
            content: None,
            footer: None,
            width: ModalWidth::default(),
            height: None,
            top: None,
            bare: false,
            show_close: true,
            dismiss_on_overlay_click: true,
            dismiss_on_escape: true,
            on_dismiss: None,
            open: true,
        }
    }

    /// Default `true`. Keep rendering it with `open(false)` to let it animate out; a modal
    /// that simply stops being rendered disappears at once.
    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// Scrolls when the modal would be taller than the window.
    pub fn content(mut self, content: impl IntoElement) -> Self {
        self.content = Some(content.into_any_element());
        self
    }

    /// Right-aligned below the content (buttons, usually).
    pub fn footer(mut self, footer: impl IntoElement) -> Self {
        self.footer = Some(footer.into_any_element());
        self
    }

    /// Default `Medium`.
    pub fn width(mut self, width: ModalWidth) -> Self {
        self.width = width;
        self
    }

    /// A fixed height, still kept 64px shorter than the window. Default: fits the content.
    pub fn height(mut self, height: Pixels) -> Self {
        self.height = Some(height);
        self
    }

    /// Puts the panel's top edge this far below the window's instead of centring it (a command
    /// palette). It still keeps 32px off the bottom.
    pub fn align_top(mut self, top: Pixels) -> Self {
        self.top = Some(top);
        self
    }

    /// The content fills the panel and draws everything itself: no padding, header, footer,
    /// close button or scrolling. Default `false`.
    pub fn bare(mut self, bare: bool) -> Self {
        self.bare = bare;
        self
    }

    /// The × in the top-right corner. Default `true`.
    pub fn show_close(mut self, show: bool) -> Self {
        self.show_close = show;
        self
    }

    /// Default `true`.
    pub fn dismiss_on_overlay_click(mut self, dismiss: bool) -> Self {
        self.dismiss_on_overlay_click = dismiss;
        self
    }

    /// Default `true`.
    pub fn dismiss_on_escape(mut self, dismiss: bool) -> Self {
        self.dismiss_on_escape = dismiss;
        self
    }

    /// Called by the close button, an overlay click and escape. Close the modal here.
    pub fn on_dismiss(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_dismiss = Some(Rc::new(handler));
        self
    }
}

struct State {
    focus: FocusHandle,
    opened: bool,
    /// What had focus before the modal opened, and the last focus inside it: on close, focus
    /// goes back unless something else has taken it since.
    restore: Option<FocusHandle>,
    last_inside: Option<FocusHandle>,
    /// Whether the last tab was shift-tab, to wrap focus the same way when it leaves.
    backward: bool,
    scroll: ScrollHandle,
    closing: bool,
}

impl State {
    /// Hands focus back as it starts closing (or once it's gone), unless something else
    /// has taken it.
    fn restore_focus(&mut self, window: &mut Window, cx: &mut App) {
        let focused = window.focused(cx);
        if let Some(restore) = self.restore.take()
            && (focused.is_none()
                || focused == self.last_inside
                || self.focus.contains_focused(window, cx))
        {
            window.focus(&restore, cx);
        }
        self.last_inside = None;
    }

    /// Keeps focus inside: tabbing past either end wraps around, and anything that pulls focus
    /// out (besides closing) is undone.
    fn trap_focus(&mut self, window: &mut Window, cx: &mut App) {
        if !self.opened {
            self.opened = true;
            window.focus(&self.focus, cx);
            return;
        }
        if self.focus.contains_focused(window, cx) {
            self.last_inside = window.focused(cx);
            return;
        }
        if window.focused(cx).is_some() {
            // GPUI's tab order spans the whole window; step through it until back inside.
            for _ in 0..128 {
                if self.backward {
                    window.focus_prev(cx);
                } else {
                    window.focus_next(cx);
                }
                if self.focus.contains_focused(window, cx) {
                    return;
                }
            }
        }
        window.focus(&self.focus, cx);
    }
}

impl RenderOnce for Modal {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // Separate from `State`, which is dropped once it's gone so a reopened modal starts
        // fresh.
        let presence = window.use_keyed_state(
            ElementId::NamedChild(Arc::new(self.id.clone()), "presence".into()),
            cx,
            |_, _| Presence::default(),
        );
        let open = self.open;
        let shown = presence.update(cx, |presence, cx| presence.step(open, window, cx));
        // Opening starts at 0, but the state has to exist on that first frame to record what
        // had focus before anything inside (an input focused on the next frame) takes it.
        if shown == 0. && !open {
            return Empty.into_any_element();
        }

        let state = window.use_keyed_state(self.id.clone(), cx, |window, cx| {
            let handle = window.window_handle();
            cx.on_release(move |state: &mut State, cx| {
                let restore = state.restore.take();
                let last_inside = state.last_inside.take();
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |_, window, cx| {
                        let focused = window.focused(cx);
                        if let Some(restore) = restore
                            && (focused.is_none() || focused == last_inside)
                        {
                            window.focus(&restore, cx);
                        }
                    });
                });
            })
            .detach();
            State {
                focus: cx.focus_handle(),
                opened: false,
                restore: window.focused(cx),
                last_inside: None,
                backward: false,
                scroll: ScrollHandle::new(),
                closing: false,
            }
        });
        let (focus, scroll) = state.update(cx, |state, cx| {
            match (open, state.closing) {
                (false, false) => state.restore_focus(window, cx),
                // Reopened while closing: take focus again.
                (true, true) => {
                    state.opened = false;
                    state.restore = window.focused(cx);
                }
                _ => {}
            }
            state.closing = !open;
            if open {
                state.trap_focus(window, cx);
            }
            (state.focus.clone(), state.scroll.clone())
        });

        let colors = cx.theme().colors.clone();
        let viewport = window.viewport_size();
        let dismiss = self.on_dismiss;
        let bare = self.bare;
        let top = self.top;
        let has_header = !bare && (self.title.is_some() || self.description.is_some());
        let show_close = !bare && self.show_close;
        let (bare_content, content) = match bare {
            true => (self.content.take(), None),
            false => (None, self.content.take()),
        };

        let panel = div()
            .id("modal-panel")
            .key_context(CONTEXT)
            .track_focus(&focus)
            .occlude()
            .relative()
            .flex()
            .flex_col()
            .when(!bare, |this| this.gap(px(16.)).py(px(20.)))
            .when_some(self.height, |this, height| this.h(height))
            .w(self.width.px())
            .max_w(viewport.width - px(32.))
            .max_h(match top {
                Some(top) => viewport.height - top - px(32.),
                None => viewport.height - px(64.),
            })
            .bg(colors.raised)
            .border_1()
            .border_color(colors.border)
            .rounded(px(12.))
            .shadow_lg()
            .capture_key_down({
                let state = state.clone();
                move |event, _, cx| {
                    if event.keystroke.key == "tab" {
                        let backward = event.keystroke.modifiers.shift;
                        state.update(cx, |state, _| state.backward = backward);
                    }
                }
            })
            .on_action(|_: &FocusNext, window, cx| window.focus_next(cx))
            .on_action(|_: &FocusPrev, window, cx| window.focus_prev(cx))
            .when_some(
                dismiss.clone().filter(|_| self.dismiss_on_escape),
                |this, dismiss| this.on_action(move |_: &Dismiss, window, cx| dismiss(window, cx)),
            )
            .when(has_header, |this| {
                this.child(
                    div()
                        .flex()
                        .flex_none()
                        .flex_col()
                        .gap(px(4.))
                        .px(px(20.))
                        .when(show_close, |this| this.pr(px(52.)))
                        .children(self.title.map(|title| {
                            Text::new(title)
                                .size(TextSize::Large)
                                .weight(FontWeight::SEMIBOLD)
                        }))
                        .children(
                            self.description
                                .map(|description| Text::new(description).color(Color::Muted)),
                        ),
                )
            })
            .when_some(bare_content, |this, content| {
                this.child(div().flex_1().min_h(px(0.)).flex().child(content))
            })
            .when_some(content, |this, content| {
                this.child(
                    div()
                        .id("modal-content")
                        .min_h(px(0.))
                        .px(px(20.))
                        .when(show_close && !has_header, |this| this.pr(px(52.)))
                        .overflow_y_scroll()
                        .track_scroll(&scroll)
                        .child(content),
                )
                .child(Scrollbar::vertical(&scroll))
            })
            .when_some(self.footer.filter(|_| !bare), |this, footer| {
                this.child(
                    div()
                        .flex()
                        .flex_none()
                        .justify_end()
                        .px(px(20.))
                        .child(footer),
                )
            })
            .when(show_close, |this| {
                let dismiss = dismiss.clone();
                this.child(
                    div().absolute().top(px(14.)).right(px(14.)).child(
                        Button::new("modal-close")
                            .icon(IconName::WindowClose)
                            .variant(ButtonVariant::Ghost)
                            .size(ButtonSize::Small)
                            .on_click(move |_, window, cx| {
                                if let Some(dismiss) = &dismiss {
                                    dismiss(window, cx);
                                }
                            }),
                    ),
                )
            });

        let backdrop = div()
            .id(self.id)
            .size_full()
            .flex()
            .justify_center()
            .map(|this| match top {
                Some(top) => this.items_start().pt(top),
                None => this.items_center(),
            })
            .occlude()
            .when_some(
                dismiss.filter(|_| self.dismiss_on_overlay_click),
                |this, dismiss| {
                    this.on_mouse_down(MouseButton::Left, move |_, window, cx| dismiss(window, cx))
                },
            )
            .bg(black().opacity(0.5 * shown))
            // A centred item moves half its top margin: it rises 6px into place.
            .child(panel.opacity(shown).mt(match top {
                Some(_) => RISE * (1. - shown),
                None => RISE * 2. * (1. - shown),
            }));

        deferred(inert(FillWindow(backdrop.into_any_element()), !open))
            .with_priority(1)
            .into_any_element()
    }
}

pub(crate) struct FillWindow(pub(crate) AnyElement);

impl Element for FillWindow {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let child = self.0.request_layout(window, cx);
        let style = Style {
            position: gpui::Position::Absolute,
            display: gpui::Display::Flex,
            size: window.viewport_size().map(Into::into),
            ..Style::default()
        };
        (window.request_layout(style, [child], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        cover(
            Bounds::new(Point::default(), window.viewport_size()),
            true,
            window,
        );
        window.with_element_offset(Point::default() - bounds.origin, |window| {
            self.0.prepaint(window, cx)
        });
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.0.paint(window, cx);
    }
}
