use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    AnimationExt, AnyElement, App, AppContext, Context, Div, Entity, FontWeight, Global,
    InteractiveElement, IntoElement, ParentElement, Pixels, Render, ScrollHandle, SharedString,
    Stateful, StatefulInteractiveElement, Styled, Task, Window, deferred, div,
    prelude::FluentBuilder, px,
};
use theme::ActiveTheme;

use crate::{
    Button, ButtonSize, ButtonVariant, Color, Icon, IconName, IconSize, Spinner, Text, TextSize,
    animation::{self, Presence},
};

// Cards coming and going move the stack, so they take longer than a fade.
const MOTION: Duration = Duration::from_millis(240);

#[derive(Clone, Copy, Debug)]
pub enum ToastKind {
    Info,
    Success,
    Warning,
    Error,
}

impl ToastKind {
    fn icon(self) -> Icon {
        let (name, color) = match self {
            Self::Info => (IconName::InfoCircle, Color::Info),
            Self::Success => (IconName::CheckCircle, Color::Success),
            Self::Warning => (IconName::DangerTriangle, Color::Warning),
            Self::Error => (IconName::DangerCircle, Color::Danger),
        };
        Icon::new(name).icon_size(IconSize::Medium).color(color)
    }
}

type Callback = Box<dyn FnOnce(&mut Window, &mut App)>;

struct Action {
    label: SharedString,
    run: Option<Callback>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ToastId(usize);

impl ToastId {
    pub fn dismiss(self, cx: &mut App) {
        Toasts::stack(cx).update(cx, |stack, cx| {
            stack.remove(self, cx);
        });
    }

    pub fn is_open(self, cx: &App) -> bool {
        let stack = Toasts::stack(cx);
        stack.read(cx).visible.iter().any(|entry| entry.id == self)
    }

    /// Changes the card in place; does nothing once it's closed.
    pub fn update(self, toast: Toast, cx: &mut App) {
        Toasts::stack(cx).update(cx, |stack, cx| stack.replace(self, toast, cx));
    }
}

pub struct Toast {
    kind: ToastKind,
    message: SharedString,
    description: Option<SharedString>,
    duration: Option<Duration>,
    actions: Vec<Action>,
}

impl Toast {
    pub fn new(kind: ToastKind, message: impl Into<SharedString>) -> Self {
        Self {
            kind,
            message: message.into(),
            description: None,
            duration: Some(Duration::from_secs(4)),
            actions: Vec::new(),
        }
    }

    pub fn description(mut self, text: impl Into<SharedString>) -> Self {
        self.description = Some(text.into());
        self
    }

    pub fn action(
        mut self,
        label: impl Into<SharedString>,
        run: impl FnOnce(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.actions.push(Action {
            label: label.into(),
            run: Some(Box::new(run)),
        });
        self
    }

    pub fn duration(mut self, duration: Duration) -> Self {
        self.duration = Some(duration);
        self
    }

    pub fn persistent(mut self) -> Self {
        self.duration = None;
        self
    }

    pub fn show(self, cx: &mut App) -> ToastId {
        Toasts::stack(cx).update(cx, |stack, cx| stack.push(self, false, cx))
    }

    /// Closing the loading card leaves the future running and suppresses its result.
    pub fn promise<T: 'static, E: 'static>(
        self,
        future: impl Future<Output = Result<T, E>> + 'static,
        resolved: impl FnOnce(Result<T, E>) -> Toast + 'static,
        cx: &mut App,
    ) -> ToastId {
        Toasts::stack(cx).update(cx, |stack, cx| {
            let id = stack.push(self.persistent(), true, cx);
            cx.spawn(async move |stack, cx| {
                let result = future.await;
                stack
                    .update(cx, |stack, cx| {
                        if stack.visible.iter().any(|entry| entry.id == id) {
                            stack.replace(id, resolved(result), cx);
                        }
                    })
                    .ok();
            })
            .detach();
            id
        })
    }
}

struct Toasts(Entity<Stack>);
impl Global for Toasts {}

impl Toasts {
    fn stack(cx: &App) -> Entity<Stack> {
        cx.global::<Self>().0.clone()
    }
}

pub(crate) fn init(cx: &mut App) {
    let stack = cx.new(|_| Stack::default());
    cx.set_global(Toasts(stack));
}

pub fn toast_layer(cx: &App) -> impl IntoElement {
    div()
        .absolute()
        .bottom(px(4.))
        .right(px(4.))
        .left(px(4.))
        .flex()
        .justify_end()
        .child(deferred(Toasts::stack(cx)).with_priority(3))
}

struct Entry {
    id: ToastId,
    toast: Toast,
    loading: bool,
    timer: Option<(Instant, Task<()>)>,
    height: Rc<Cell<Pixels>>,
    presence: Presence,
}

impl Entry {
    fn new(
        id: ToastId,
        toast: Toast,
        loading: bool,
        paused: bool,
        cx: &mut Context<Stack>,
    ) -> Self {
        let mut entry = Self {
            id,
            toast,
            loading,
            timer: None,
            height: Rc::new(Cell::new(px(42.))),
            presence: Presence::with_timing(MOTION, MOTION, animation::ease_out_cubic),
        };
        if !paused {
            entry.resume(cx);
        }
        entry
    }

    fn pause(&mut self, now: Instant) {
        if let Some((deadline, _)) = self.timer.take() {
            self.toast.duration = Some(deadline.saturating_duration_since(now));
        }
    }

    fn resume(&mut self, cx: &mut Context<Stack>) {
        let id = self.id;
        self.timer = self.toast.duration.map(|duration| {
            let deadline = cx.background_executor().now() + duration;
            let timer = cx.background_executor().timer(duration);
            let task = cx.spawn(async move |stack, cx| {
                timer.await;
                stack
                    .update(cx, |stack, cx| {
                        stack.remove(id, cx);
                    })
                    .ok();
            });
            (deadline, task)
        });
    }

    fn card(&self, cx: &Context<Stack>) -> Stateful<Div> {
        let id = self.id;
        let toast = &self.toast;
        let colors = &cx.theme().colors;
        let status = if self.loading {
            Spinner::new()
                .size(IconSize::Small)
                .color(Color::Info)
                .into_any_element()
        } else {
            toast.kind.icon().into_any_element()
        };
        let mut body = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(3.))
            .child(
                Text::new(toast.message.clone())
                    .size(TextSize::Small)
                    .weight(FontWeight::MEDIUM),
            )
            .children(
                toast
                    .description
                    .clone()
                    .map(|text| Text::new(text).size(TextSize::Small).color(Color::Muted)),
            );
        if !toast.actions.is_empty() {
            body = body.child(div().flex().flex_wrap().gap(px(6.)).pt(px(6.)).children(
                toast.actions.iter().enumerate().map(|(index, action)| {
                    Button::new(("toast-action", index))
                        .debug_selector(|| format!("toast-action-{}-{index}", id.0))
                        .label(action.label.clone())
                        .variant(if index == 0 {
                            ButtonVariant::Default
                        } else {
                            ButtonVariant::Outline
                        })
                        .size(ButtonSize::Small)
                        .on_click(move |_, window, cx| {
                            let run = Toasts::stack(cx).update(cx, |stack, cx| {
                                let entry = stack.remove(id, cx)?;
                                entry.toast.actions.get_mut(index)?.run.take()
                            });
                            if let Some(run) = run {
                                run(window, cx);
                            }
                        })
                }),
            ));
        }
        div()
            .id(("toast-card", id.0))
            .debug_selector(|| format!("toast-card-{}", id.0))
            .flex_none()
            .flex()
            .items_start()
            .gap(px(10.))
            .pl(px(12.))
            .pr(px(8.))
            .py(px(10.))
            .rounded(px(10.))
            .bg(colors.raised)
            .border_1()
            .border_color(colors.border)
            .shadow_md()
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(16.))
                    .h(px(20.))
                    .child(status),
            )
            .child(body)
            .child(
                Button::new("dismiss-toast")
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::XSmall)
                    .icon(IconName::WindowClose)
                    .on_click(move |_, _, cx| id.dismiss(cx)),
            )
    }
}

#[derive(Default)]
struct Stack {
    next_id: usize,
    visible: Vec<Entry>,
    // Dismissed toasts, still drawn in their place while they fade out.
    leaving: Vec<Entry>,
    scroll: ScrollHandle,
    hovered: bool,
}

impl Stack {
    fn push(&mut self, toast: Toast, loading: bool, cx: &mut Context<Self>) -> ToastId {
        let id = ToastId(self.next_id);
        self.next_id += 1;
        self.visible
            .push(Entry::new(id, toast, loading, self.hovered, cx));
        self.trim(id);
        self.scroll.scroll_to_bottom();
        cx.notify();
        id
    }

    fn replace(&mut self, id: ToastId, toast: Toast, cx: &mut Context<Self>) {
        let paused = self.hovered;
        let Some(entry) = self.visible.iter_mut().find(|entry| entry.id == id) else {
            return;
        };
        entry.toast = toast;
        entry.loading = false;
        entry.timer = None;
        if !paused {
            entry.resume(cx);
        }
        self.trim(id);
        cx.notify();
    }

    fn trim(&mut self, newest: ToastId) {
        let timed = self
            .visible
            .iter()
            .filter(|entry| entry.toast.duration.is_some());
        if timed.count() > 3
            && let Some(oldest) = self
                .visible
                .iter()
                .position(|entry| entry.id != newest && entry.toast.duration.is_some())
        {
            self.leave(oldest);
        }
    }

    fn remove(&mut self, id: ToastId, cx: &mut Context<Self>) -> Option<&mut Entry> {
        let index = self.visible.iter().position(|entry| entry.id == id)?;
        if self.visible.len() == 1 {
            self.hovered = false;
        }
        cx.notify();
        Some(self.leave(index))
    }

    fn leave(&mut self, index: usize) -> &mut Entry {
        let mut entry = self.visible.remove(index);
        entry.timer = None;
        self.leaving.push(entry);
        self.leaving.last_mut().unwrap()
    }

    fn hover(&mut self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>) {
        if self.hovered == *hovered || self.visible.is_empty() {
            return;
        }
        self.hovered = *hovered;
        let now = cx.background_executor().now();
        for entry in &mut self.visible {
            if self.hovered {
                entry.pause(now);
            } else {
                entry.resume(cx);
            }
        }
        cx.notify();
    }
}

// `depth` is how much shows in front of the card, so it moves smoothly as cards come and go;
// `shown` scales the row itself, collapsing a leaving card's place as it fades.
fn stack_row(
    card: AnyElement,
    height: Rc<Cell<Pixels>>,
    depth: f32,
    shown: f32,
    open: f32,
) -> AnyElement {
    let card_height = height.get();
    let edge = px(8.);
    let collapsed = match depth {
        d if d < 1. => card_height + (edge - card_height) * d,
        d if d < 2. => edge,
        d => edge * (3. - d).max(0.),
    };
    let expanded = card_height + edge * depth.min(1.);
    let natural = shown == 1. && (open == 1. || depth == 0.);
    div()
        .flex_none()
        .flex()
        .flex_col()
        .mx(edge * depth.min(2.) * (1. - open))
        .map(|row| match natural {
            true => row.pb(edge * depth.min(1.)),
            false => row
                .overflow_hidden()
                .h((collapsed + (expanded - collapsed) * open) * shown),
        })
        .on_children_prepainted(move |bounds, _, _| height.set(bounds[0].size.height))
        .child(card)
        .into_any_element()
}

impl Render for Stack {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut entries: Vec<(&mut Entry, bool)> = self
            .visible
            .iter_mut()
            .map(|entry| (entry, true))
            .chain(self.leaving.iter_mut().map(|entry| (entry, false)))
            .collect();
        entries.sort_by_key(|(entry, _)| entry.id.0);
        let mut gone = Vec::new();
        let mut rows = Vec::with_capacity(entries.len());
        for (entry, open) in entries {
            let shown = entry.presence.step(open, window, cx);
            if !open && shown == 0. {
                gone.push(entry.id);
                continue;
            }
            let card = animation::inert(entry.card(cx).opacity(shown), !open);
            rows.push((entry.height.clone(), card, shown, 0.));
        }
        self.leaving.retain(|entry| !gone.contains(&entry.id));
        if rows.is_empty() {
            return div().into_any_element();
        }
        let mut depth = 0.;
        for row in rows.iter_mut().rev() {
            row.3 = depth;
            depth += row.2;
        }
        let scroll = self.scroll.clone();
        div()
            .id("toast-stack")
            .debug_selector(|| "toast-stack".to_string())
            .occlude()
            .on_hover(cx.listener(Self::hover))
            .flex()
            .flex_col()
            .p(px(12.))
            .w(px(364.))
            .max_w_full()
            .max_h(window.viewport_size().height * 0.7)
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .with_spring(
                "toast-expand",
                animation::toggle(self.hovered),
                move |stack, phase| {
                    let open = phase.0.clamp(0., 1.);
                    if open < 1. {
                        scroll.scroll_to_bottom();
                    }
                    stack.children(rows.into_iter().map(|(height, card, shown, depth)| {
                        stack_row(card, height, depth, shown, open)
                    }))
                },
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Root;
    impl Render for Root {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div().relative().size_full().child(toast_layer(cx))
        }
    }

    fn settle(cx: &mut gpui::VisualTestContext) {
        for _ in 0..24 {
            cx.executor().advance_clock(Duration::from_millis(16));
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
        }
    }

    // `Presence` runs on real time, not the test clock.
    fn finish_presence(cx: &mut gpui::VisualTestContext) {
        std::thread::sleep(MOTION * 2);
        for _ in 0..2 {
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
        }
    }

    #[gpui::test]
    fn hover_expands_and_pauses_the_stack(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            cx.set_global(theme::Theme::dark());
            init(cx);
        });
        let (_, cx) = cx.add_window_view(|_, _| Root);
        cx.update(|_, cx| {
            for _ in 0..3 {
                Toast::new(ToastKind::Info, "Timed").show(cx);
            }
        });
        cx.run_until_parked();
        finish_presence(cx);
        cx.executor().advance_clock(Duration::from_secs(2));
        let collapsed = cx.debug_bounds("toast-stack").unwrap();
        let front = cx.debug_bounds("toast-card-2").unwrap();
        assert_eq!(collapsed.size.height, front.size.height + px(40.));
        cx.simulate_mouse_move(front.center(), None, Default::default());
        cx.run_until_parked();
        cx.read(|cx| assert!(Toasts::stack(cx).read(cx).hovered));
        cx.executor().advance_clock(Duration::from_secs(6));
        settle(cx);
        let expanded = cx.debug_bounds("toast-stack").unwrap();
        assert!(expanded.size.height > collapsed.size.height);
        assert_eq!(
            front.bottom(),
            cx.debug_bounds("toast-card-2").unwrap().bottom()
        );
        let middle = cx.debug_bounds("toast-card-1").unwrap();
        assert_eq!(front.top() - middle.bottom(), px(8.));
        let gap = gpui::point(front.center().x, front.top() - px(4.));
        for position in [gap, middle.center()] {
            cx.simulate_mouse_move(position, None, Default::default());
            cx.read(|cx| assert!(Toasts::stack(cx).read(cx).hovered));
        }
        cx.simulate_mouse_move(gpui::point(px(1.), px(1.)), None, Default::default());
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_secs(1));
        settle(cx);
        assert_eq!(cx.debug_bounds("toast-stack").unwrap(), collapsed);
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        cx.read(|cx| assert!(Toasts::stack(cx).read(cx).visible.is_empty()));
    }

    #[gpui::test]
    fn dismissed_toasts_collapse_as_they_fade(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            cx.set_global(theme::Theme::dark());
            init(cx);
        });
        let (_, cx) = cx.add_window_view(|_, _| Root);
        let ids = cx.update(|_, cx| {
            [0, 1].map(|_| Toast::new(ToastKind::Info, "Timed").persistent().show(cx))
        });
        cx.run_until_parked();
        finish_presence(cx);
        let front = cx.debug_bounds("toast-card-1").unwrap();
        cx.update(|_, cx| ids[1].dismiss(cx));
        cx.run_until_parked();
        cx.read(|cx| assert_eq!(Toasts::stack(cx).read(cx).visible.len(), 1));
        assert!(cx.debug_bounds("toast-card-1").is_some());
        finish_presence(cx);
        assert!(cx.debug_bounds("toast-card-1").is_none());
        cx.read(|cx| assert!(Toasts::stack(cx).read(cx).leaving.is_empty()));
        let back = cx.debug_bounds("toast-card-0").unwrap();
        assert_eq!(back.bottom(), front.bottom());
        assert_eq!(back.size.width, front.size.width);
    }

    #[gpui::test]
    fn action_can_show_a_follow_up(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            cx.set_global(theme::Theme::dark());
            init(cx);
        });
        let (_, cx) = cx.add_window_view(|_, _| Root);
        cx.update(|_, cx| {
            Toast::new(ToastKind::Info, "Archived")
                .action("Keep", |_, _| panic!("wrong action"))
                .action("Undo", |_, cx| {
                    assert!(Toasts::stack(cx).read(cx).visible.is_empty());
                    Toast::new(ToastKind::Success, "Restored").show(cx);
                })
                .show(cx);
        });
        cx.run_until_parked();
        finish_presence(cx);
        let button = cx.debug_bounds("toast-action-0-1").unwrap();
        cx.simulate_click(button.center(), Default::default());
        cx.read(|cx| {
            let stack = Toasts::stack(cx);
            assert_eq!(stack.read(cx).visible[0].toast.message.as_ref(), "Restored");
        });
    }

    #[gpui::test]
    fn persistent_toasts_survive_overflow_and_timeout(cx: &mut gpui::TestAppContext) {
        let (stack, id) = cx.update(|cx| {
            init(cx);
            let id = Toast::new(ToastKind::Warning, "Pinned")
                .persistent()
                .show(cx);
            for _ in 0..5 {
                Toast::new(ToastKind::Info, "Timed").show(cx);
            }
            (Toasts::stack(cx), id)
        });
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_secs(60));
        cx.run_until_parked();
        cx.update(|cx| {
            assert_eq!(stack.read(cx).visible.len(), 1);
            id.dismiss(cx);
            assert!(stack.read(cx).visible.is_empty());
        });
    }

    #[gpui::test]
    fn promises_replace_in_place_unless_closed(cx: &mut gpui::TestAppContext) {
        let (stack, id) = cx.update(|cx| {
            init(cx);
            let delay = cx.background_executor().timer(Duration::from_secs(6));
            let id = Toast::new(ToastKind::Info, "Loading").promise(
                async move {
                    delay.await;
                    Err::<(), _>("Failed")
                },
                |result| Toast::new(ToastKind::Error, result.unwrap_err()),
                cx,
            );
            Toast::new(ToastKind::Info, "Closed")
                .promise(async { Ok::<_, ()>(()) }, |_| panic!("already closed"), cx)
                .dismiss(cx);
            (Toasts::stack(cx), id)
        });
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_secs(5));
        cx.run_until_parked();
        cx.update(|cx| assert!(stack.read(cx).visible[0].loading));
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        cx.update(|cx| {
            let entry = &stack.read(cx).visible[0];
            assert_eq!(entry.id, id);
            assert!(!entry.loading);
            assert_eq!(entry.toast.message.as_ref(), "Failed");
        });
        cx.executor().advance_clock(Duration::from_secs(4));
        cx.run_until_parked();
        cx.update(|cx| assert!(stack.read(cx).visible.is_empty()));
    }

    #[gpui::test]
    fn updates_change_the_card_until_its_closed(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            init(cx);
            let stack = Toasts::stack(cx);
            let id = Toast::new(ToastKind::Warning, "Attempt 1")
                .persistent()
                .show(cx);
            id.update(Toast::new(ToastKind::Warning, "Attempt 2").persistent(), cx);
            assert!(id.is_open(cx));
            assert_eq!(stack.read(cx).visible.len(), 1);
            let message = stack.read(cx).visible[0].toast.message.clone();
            assert_eq!(message.as_ref(), "Attempt 2");

            id.dismiss(cx);
            id.update(Toast::new(ToastKind::Warning, "Attempt 3"), cx);
            assert!(!id.is_open(cx));
            assert!(stack.read(cx).visible.is_empty());
        });
    }

    #[gpui::test]
    fn timers_only_dismiss_their_own_toast(cx: &mut gpui::TestAppContext) {
        let stack = cx.update(|cx| {
            init(cx);
            for seconds in 1..=4 {
                Toast::new(ToastKind::Info, "Repeated message")
                    .duration(Duration::from_secs(seconds))
                    .show(cx);
            }
            cx.global::<Toasts>().0.clone()
        });
        cx.run_until_parked();
        stack.update(cx, |stack, cx| {
            assert_eq!(stack.visible.len(), 3);
            assert_eq!(stack.visible[0].id, ToastId(1));
            stack.remove(ToastId(1), cx);
        });
        for expected in [2, 2, 1, 0] {
            cx.executor().advance_clock(Duration::from_secs(1));
            cx.run_until_parked();
            cx.update(|cx| assert_eq!(stack.read(cx).visible.len(), expected));
        }
    }
}
