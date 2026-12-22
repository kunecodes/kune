use std::{collections::HashMap, rc::Rc, time::Duration};

use client::ProjectRef;
use gpui::{
    AnyElement, App, AppContext, Bounds, Context, Div, Entity, Hsla, InteractiveElement,
    IntoElement, ParentElement, Pixels, Point, Render, RenderOnce, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, WeakEntity, Window, canvas, div, ease_out_quint, fill,
    linear_color_stop, linear_gradient, point, prelude::FluentBuilder, px, size,
};
use project_icon::ProjectIcon;
use protocol::{DEFAULT_THREAD_TITLE, HarnessId, ThreadStatus};
use theme::{ActiveTheme, ThemeColors};
use thread_view::ThreadStatusIcon;
use ui::{
    Align, Button, ButtonVariant, Color, ContextMenu, DropdownMenu, FrameClock, Glide, Icon,
    IconName, IconSize, Menu, MenuItem, SansFont, Side, Text, TextSize, Tooltip, TooltipExt,
    keys_text,
};

use crate::{Location, TabId, Workspace};

const TAB_HEIGHT: f32 = 28.;
const TAB_WIDTH: f32 = 176.;
const TAB_MIN_WIDTH: f32 = 96.;
// The space between two tabs, with the divider in its middle.
const GAP: f32 = 5.;
// Always left free after the tabs, to drag the window by. The tab list button comes out of it, so
// showing the button doesn't change how much room the tabs have.
const DRAG_SPACE: f32 = 80.;
const LIST_BUTTON_SPACE: f32 = 30.;
// How far the strip fades out at an edge with more tabs past it.
const FADE: f32 = 20.;
const ENTER: Duration = Duration::from_millis(180);
const EXIT: Duration = Duration::from_millis(140);

#[derive(IntoElement, Default)]
pub struct TabBar {
    close_keybinding: Option<SharedString>,
    reopen_keybinding: Option<SharedString>,
    end_slot: Option<AnyElement>,
}

impl TabBar {
    pub fn new() -> Self {
        Self::default()
    }

    /// Shown next to "Close tab" in a tab's context menu.
    pub fn close_keybinding(mut self, keys: Option<SharedString>) -> Self {
        self.close_keybinding = keys;
        self
    }

    pub fn reopen_keybinding(mut self, keys: Option<SharedString>) -> Self {
        self.reopen_keybinding = keys;
        self
    }

    /// Right after the tabs, e.g. a new thread button.
    pub fn end_slot(mut self, element: impl IntoElement) -> Self {
        self.end_slot = Some(element.into_any_element());
        self
    }
}

#[derive(Clone)]
enum TabIcon {
    Thread(ThreadStatus, HarnessId),
    Draft(ProjectRef),
    Unknown,
}

#[derive(Clone)]
struct TabInfo {
    id: TabId,
    ix: usize,
    title: SharedString,
    tooltip: SharedString,
    icon: TabIcon,
    // On another device's host.
    remote: bool,
    active: bool,
    closable: bool,
    has_right: bool,
    single: bool,
}

#[derive(Clone)]
struct DraggedTab {
    id: TabId,
    ix: usize,
    title: SharedString,
    icon: TabIcon,
    remote: bool,
    width: Pixels,
}

impl Render for DraggedTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = &cx.theme().colors;
        tab_body(self.title.clone(), self.icon.clone(), true, self.remote)
            .sans()
            .h(px(TAB_HEIGHT))
            .w(self.width)
            .bg(colors.hover)
            .shadow_md()
            .opacity(0.9)
    }
}

#[derive(Clone, Copy)]
struct Drag {
    id: TabId,
    // Where it would drop, among the tabs without it; `None` while outside the tab bar.
    target: Option<usize>,
}

struct Ghost {
    tab: TabInfo,
    // The tab it shows after; `None` for the start.
    after: Option<TabId>,
    since: Duration,
    // How much showed when it closed, for a tab closed while still growing in.
    from: f32,
}

enum SlotKind {
    Tab(TabInfo),
    // The dragged tab's place, left empty while it follows the mouse.
    Placeholder,
    Ghost(TabInfo),
}

struct Slot {
    id: TabId,
    kind: SlotKind,
    shown: f32,
}

#[derive(Default)]
struct TabBarState {
    tabs: Vec<TabInfo>,
    // What was drawn last frame, closing tabs included.
    order: Vec<TabId>,
    entering: HashMap<TabId, Duration>,
    ghosts: Vec<Ghost>,
    drag: Option<Drag>,
    scroll: ScrollHandle,
    // The tab in each of the strip's places; `None` for a closing one.
    places: Vec<Option<TabId>>,
    overflowing: bool,
    // The active tab and the strip's width when it was last scrolled into view.
    revealed: Option<(TabId, Pixels)>,
    clock: FrameClock,
}

impl TabBarState {
    // Takes in the workspace's tabs and returns what to draw, and whether the tabs moved
    // past each other since last frame.
    fn sync(&mut self, tabs: Vec<TabInfo>, now: Duration, animate: bool) -> (Vec<Slot>, bool) {
        let is_open = |id: &TabId| tabs.iter().any(|tab| tab.id == *id);
        if !animate {
            self.entering.clear();
            self.ghosts.clear();
        } else if !self.tabs.is_empty() {
            // The first tabs (restored at launch) appear as they are.
            for tab in &tabs {
                if !self.tabs.iter().any(|old| old.id == tab.id) {
                    self.entering.insert(tab.id, now);
                }
            }
            for (pos, id) in self.order.iter().enumerate() {
                if is_open(id) || self.ghosts.iter().any(|ghost| ghost.tab.id == *id) {
                    continue;
                }
                let Some(tab) = self.tabs.iter().find(|tab| tab.id == *id) else {
                    continue;
                };
                let after = self.order[..pos]
                    .iter()
                    .rev()
                    .find(|id| is_open(id) || self.ghosts.iter().any(|g| g.tab.id == **id))
                    .copied();
                let from = self
                    .entering
                    .remove(id)
                    .map_or(1., |since| enter(now, since));
                self.ghosts.push(Ghost {
                    tab: tab.clone(),
                    after,
                    since: now,
                    from,
                });
            }
        }

        self.entering
            .retain(|id, since| is_open(id) && now.saturating_sub(*since) < ENTER);
        let mut ix = 0;
        while ix < self.ghosts.len() {
            if now.saturating_sub(self.ghosts[ix].since) < EXIT {
                ix += 1;
                continue;
            }
            let gone = self.ghosts.remove(ix);
            for ghost in &mut self.ghosts {
                if ghost.after == Some(gone.tab.id) {
                    ghost.after = gone.after;
                }
            }
        }

        let mut slots: Vec<Slot> = tabs
            .iter()
            .map(|tab| Slot {
                id: tab.id,
                shown: self
                    .entering
                    .get(&tab.id)
                    .map_or(1., |since| enter(now, *since)),
                kind: SlotKind::Tab(tab.clone()),
            })
            .collect();
        if let Some(drag) = self.drag
            && let Some(from) = slots.iter().position(|slot| slot.id == drag.id)
        {
            let mut slot = slots.remove(from);
            slot.kind = SlotKind::Placeholder;
            let to = drag.target.unwrap_or(from).min(slots.len());
            slots.insert(to, slot);
        }
        for ghost in &self.ghosts {
            let at = match ghost.after {
                None => 0,
                Some(after) => slots
                    .iter()
                    .position(|slot| slot.id == after)
                    .map_or(slots.len(), |ix| ix + 1),
            };
            let t = now.saturating_sub(ghost.since).as_secs_f32() / EXIT.as_secs_f32();
            slots.insert(
                at,
                Slot {
                    id: ghost.tab.id,
                    kind: SlotKind::Ghost(ghost.tab.clone()),
                    shown: ghost.from * (1. - ease_out_quint()(t.min(1.))),
                },
            );
        }

        let order: Vec<TabId> = slots.iter().map(|slot| slot.id).collect();
        let common = |a: &[TabId], b: &[TabId]| -> Vec<TabId> {
            a.iter().filter(|id| b.contains(id)).copied().collect()
        };
        let moved = common(&self.order, &order) != common(&order, &self.order);
        self.order = order;
        self.tabs = tabs;
        (slots, moved)
    }

    fn animating(&self) -> bool {
        !self.entering.is_empty() || !self.ghosts.is_empty()
    }

    // The dragged tab goes before the first tab whose middle is right of the mouse.
    fn retarget(&mut self, id: TabId, position: Point<Pixels>, inside: bool) {
        let Some(drag) = self.drag.as_mut().filter(|drag| drag.id == id) else {
            return;
        };
        let scrolled = self.scroll.offset().x;
        drag.target = inside.then(|| {
            self.places
                .iter()
                .enumerate()
                .filter(|(_, tab)| tab.is_some_and(|tab| tab != id))
                .filter_map(|(ix, _)| self.scroll.bounds_for_item(ix))
                .filter(|bounds| bounds.center().x + scrolled < position.x)
                .count()
        });
    }

    // Where the tab is laid out, before scrolling.
    fn bounds(&self, id: TabId) -> Option<Bounds<Pixels>> {
        let ix = self.places.iter().position(|tab| *tab == Some(id))?;
        self.scroll.bounds_for_item(ix)
    }

    fn width(&self, id: TabId) -> Pixels {
        self.bounds(id)
            .map_or(px(TAB_WIDTH), |bounds| bounds.size.width)
    }

    // Takes in the strip's new layout, scrolling the active tab into view when another tab became
    // active or the strip changed size. Returns whether it has to be drawn again.
    fn laid_out(&mut self) -> bool {
        let view = self.scroll.bounds();
        let max = self.scroll.max_offset().x;
        let overflowing = max > px(0.);
        let mut changed = overflowing != self.overflowing;
        self.overflowing = overflowing;

        let active = self.tabs.iter().find(|tab| tab.active).map(|tab| tab.id);
        let target = active.map(|id| (id, view.size.width));
        if target == self.revealed || self.drag.is_some() {
            return changed;
        }
        if let Some(tab) = active.and_then(|id| self.bounds(id)) {
            let offset = self.scroll.offset();
            let x = reveal(
                tab.left() - view.left(),
                tab.right() - view.left(),
                view.size.width,
                offset.x,
                max,
            );
            if x != offset.x {
                self.scroll.set_offset(point(x, offset.y));
                changed = true;
            }
        }
        // Opening and closing tabs still move it.
        if !self.animating() {
            self.revealed = target;
        }
        changed
    }
}

// The scroll offset nearest to `offset` that shows a tab clear of the faded edges.
fn reveal(left: Pixels, right: Pixels, width: Pixels, offset: Pixels, max: Pixels) -> Pixels {
    let fade = px(FADE);
    let offset = if left + offset < fade {
        fade - left
    } else if right + offset > width - fade {
        width - fade - right
    } else {
        offset
    };
    offset.clamp(-max, px(0.))
}

fn enter(now: Duration, since: Duration) -> f32 {
    let t = now.saturating_sub(since).as_secs_f32() / ENTER.as_secs_f32();
    ease_out_quint()(t.min(1.))
}

impl RenderOnce for TabBar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = cx.theme().colors.clone();
        let entity = Workspace::global(cx);
        let infos = tab_infos(&entity, cx);
        let state = window.use_keyed_state("tab-bar", cx, |_, _| TabBarState::default());
        let animate = !cx.reduce_motion();
        let dragging = cx.has_active_drag();
        let (slots, moved) = state.update(cx, |state, _| {
            if !dragging {
                state.drag = None;
            }
            let now = state.clock.tick();
            state.sync(infos, now, animate)
        });
        if state.read(cx).animating() {
            window.request_animation_frame();
        }

        let mut tabs: Vec<AnyElement> = Vec::with_capacity(slots.len());
        let mut places: Vec<Option<TabId>> = Vec::with_capacity(slots.len());
        let mut before = 0f32;
        for (ix, slot) in slots.iter().enumerate() {
            let prev = ix.checked_sub(1).map(|ix| &slots[ix]);
            // A closing or opening tab takes one gap with it: its own, or the next tab's when
            // nothing before it is shown.
            let gap = slot.shown.min(before);
            before = before.max(slot.shown);
            let divider =
                prev.is_some_and(|prev| !quiet_edge(prev)) && !quiet_edge(slot) && gap > 0.;
            let content = match &slot.kind {
                SlotKind::Tab(info) => Some(tab_element(
                    info.clone(),
                    state.read(cx).width(info.id),
                    &self.close_keybinding,
                    &self.reopen_keybinding,
                    &entity,
                    &state,
                    &colors,
                )),
                SlotKind::Ghost(info) => Some(
                    tab_body(
                        info.title.clone(),
                        info.icon.clone(),
                        info.active,
                        info.remote,
                    )
                    .size_full()
                    .min_w(px(TAB_MIN_WIDTH))
                    .when(info.active, |this| this.bg(colors.hover))
                    .into_any_element(),
                ),
                SlotKind::Placeholder => None,
            };
            places.push((!matches!(slot.kind, SlotKind::Ghost(_))).then_some(slot.id));
            tabs.push(
                Glide::new(
                    ("tab-slot", slot.id.0),
                    slot_element(slot.shown, gap, divider, content, colors.border),
                )
                .animate(moved)
                .into_any_element(),
            );
        }

        let (scroll, overflowing) = state.update(cx, |state, _| {
            state.places = places;
            (state.scroll.clone(), state.overflowing)
        });
        let workspace = entity.downgrade();
        let on_drop = Rc::new({
            let state = state.clone();
            move |dragged: &DraggedTab, _: &mut Window, cx: &mut App| {
                let target = state
                    .read(cx)
                    .drag
                    .filter(|drag| drag.id == dragged.id)
                    .and_then(|drag| drag.target)
                    .filter(|to| *to != dragged.ix);
                if let Some(to) = target {
                    workspace
                        .update(cx, |workspace, cx| workspace.move_tab(dragged.id, to, cx))
                        .ok();
                }
            }
        });
        let mut space = DRAG_SPACE;
        if overflowing {
            space -= LIST_BUTTON_SPACE;
        }
        div()
            .on_children_prepainted({
                let state = state.clone();
                move |_, window, cx| {
                    if state.update(cx, |state, _| state.laid_out()) {
                        window.request_animation_frame();
                    }
                }
            })
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .gap(px(2.))
            .pl(px(4.))
            .pr(px(space))
            .on_drag_move::<DraggedTab>({
                let state = state.clone();
                move |event, _, cx| {
                    let id = event.drag(cx).id;
                    let position = event.event.position;
                    let inside = event.bounds.contains(&position);
                    state.update(cx, |state, _| state.retarget(id, position, inside));
                }
            })
            .on_drop::<DraggedTab>({
                let on_drop = on_drop.clone();
                move |dragged, window, cx| on_drop(dragged, window, cx)
            })
            .child(
                div()
                    .relative()
                    .min_w_0()
                    .flex()
                    .child(
                        div()
                            .id("tabs")
                            // Keeps the title bar from treating the tabs as part of the window
                            // drag area. On the strip and not each tab, which would keep the
                            // wheel from scrolling it.
                            .occlude()
                            .on_drop::<DraggedTab>(move |dragged, window, cx| {
                                on_drop(dragged, window, cx)
                            })
                            .track_scroll(&scroll)
                            .min_w_0()
                            .h(px(TAB_HEIGHT))
                            .flex()
                            .items_center()
                            .overflow_x_scroll()
                            .children(tabs),
                    )
                    .child(edge_fades(scroll, colors.surface)),
            )
            .children(self.end_slot)
            .when(overflowing, |this| this.child(tab_list(&entity, &state)))
    }
}

fn edge_fades(scroll: ScrollHandle, surface: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let before = -scroll.offset().x;
            let after = scroll.max_offset().x - before;
            let fade = size(px(FADE), bounds.size.height);
            let right = point(bounds.right() - fade.width, bounds.top());
            for (origin, angle, hidden) in [(bounds.origin, 90., before), (right, 270., after)] {
                let strength = (hidden / fade.width).clamp(0., 1.);
                if strength > 0. {
                    let gradient = linear_gradient(
                        angle,
                        linear_color_stop(surface.opacity(strength), 0.),
                        linear_color_stop(surface.opacity(0.), 1.),
                    );
                    window.paint_quad(fill(Bounds::new(origin, fade), gradient));
                }
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

// Every open tab in a menu, for when they don't all fit.
fn tab_list(workspace: &Entity<Workspace>, state: &Entity<TabBarState>) -> impl IntoElement {
    let workspace = workspace.clone();
    let state = state.clone();
    let menu = DropdownMenu::new("tab-list")
        .align(Align::End)
        .trigger_with(|open| {
            Button::new("tab-list-trigger")
                .icon(if open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .variant(ButtonVariant::Ghost)
                .with_tooltip(Tooltip::new("All tabs").side(Side::Bottom))
                .into_any_element()
        })
        .menu(move |_, cx| {
            tab_infos(&workspace, cx).into_iter().fold(
                Menu::new().width(px(260.)).max_height(px(400.)),
                |menu, tab| {
                    let workspace = workspace.downgrade();
                    let state = state.clone();
                    let icon = tab.icon;
                    let item = MenuItem::new(tab.title)
                        .icon_element(move |_, _| tab_icon(icon.clone()))
                        .checked(tab.active);
                    menu.item(item.on_click(move |window, cx| {
                        // Scrolls to it even if it's the active tab already.
                        state.update(cx, |state, cx| {
                            state.revealed = None;
                            cx.notify();
                        });
                        activate(&workspace, tab.id, window, cx);
                    }))
                },
            )
        });
    // Around the menu and not on its trigger, which would keep the click from reaching the menu.
    div()
        .flex_none()
        .occlude()
        .debug_selector(|| "tab-list".into())
        .child(menu)
}

fn activate(workspace: &WeakEntity<Workspace>, id: TabId, window: &mut Window, cx: &mut App) {
    workspace
        .update(cx, |workspace, cx| {
            if let Some(ix) = workspace.tabs().iter().position(|tab| tab.id() == id) {
                workspace.activate(ix, window, cx);
                workspace.focus_active(window, cx);
            }
        })
        .ok();
}

// No divider next to the active tab or the dragged tab's empty place.
fn quiet_edge(slot: &Slot) -> bool {
    match &slot.kind {
        SlotKind::Tab(info) | SlotKind::Ghost(info) => info.active,
        SlotKind::Placeholder => true,
    }
}

fn tab_infos(workspace: &Entity<Workspace>, cx: &App) -> Vec<TabInfo> {
    let workspace = workspace.read(cx);
    let len = workspace.tabs().len();
    workspace
        .tabs()
        .iter()
        .enumerate()
        .map(|(ix, tab)| {
            let client = tab.view().read(cx).client();
            let store = client.host_store().read(cx);
            let (title, tooltip, icon) = match tab.location(cx) {
                Location::Thread(thread) => match store.thread(thread.thread) {
                    Some(thread) => {
                        let title = SharedString::from(thread.title.clone());
                        (
                            title.clone(),
                            title,
                            TabIcon::Thread(store.status(thread), thread.harness.clone()),
                        )
                    }
                    None => (
                        DEFAULT_THREAD_TITLE.into(),
                        DEFAULT_THREAD_TITLE.into(),
                        TabIcon::Unknown,
                    ),
                },
                Location::Subagent(thread, _) => {
                    let view = tab.view().read(cx);
                    let thread = store.thread(thread.thread);
                    let title = view.subagent_title(cx).unwrap_or_else(|| "Subagent".into());
                    let tooltip = match thread {
                        Some(thread) => format!("{} / {title}", thread.title).into(),
                        None => title.clone(),
                    };
                    let icon = thread.map_or(TabIcon::Unknown, |thread| {
                        TabIcon::Thread(view.subagent_status(cx), thread.harness.clone())
                    });
                    (title, tooltip, icon)
                }
                Location::NoProject(..) => (
                    DEFAULT_THREAD_TITLE.into(),
                    DEFAULT_THREAD_TITLE.into(),
                    TabIcon::Unknown,
                ),
                Location::Draft(project, _) => {
                    let tooltip = match store.project(project.project) {
                        Some(project) => format!("New thread in {}", project.name).into(),
                        None => DEFAULT_THREAD_TITLE.into(),
                    };
                    (
                        DEFAULT_THREAD_TITLE.into(),
                        tooltip,
                        TabIcon::Draft(project),
                    )
                }
            };
            let tooltip = match client.is_local() {
                true => tooltip,
                false => format!("{tooltip} · on {}", client.host().name).into(),
            };
            TabInfo {
                id: tab.id(),
                ix,
                title,
                tooltip,
                icon,
                remote: !client.is_local(),
                active: workspace.active_index() == Some(ix),
                closable: workspace.can_close(tab.id(), cx),
                has_right: ix + 1 < len,
                single: len == 1,
            }
        })
        .collect()
}

// A tab's place in the strip: its width and the gap before it scale with `shown`, so tabs
// grow in and shrink away, and the divider sits in the gap.
fn slot_element(
    shown: f32,
    gap: f32,
    divider: bool,
    content: Option<AnyElement>,
    border: Hsla,
) -> impl IntoElement {
    let gap = GAP * gap;
    div()
        .relative()
        .flex_shrink(1.)
        .h(px(TAB_HEIGHT))
        .w(px(TAB_WIDTH * shown))
        .min_w(px(TAB_MIN_WIDTH * shown))
        .ml(px(gap))
        .when(divider, |this| {
            this.child(
                div()
                    .absolute()
                    .top(px((TAB_HEIGHT - 14.) / 2.))
                    .left(px(-(gap + 1.) / 2.))
                    .w(px(1.))
                    .h(px(14.))
                    .bg(border),
            )
        })
        .when_some(content, |this, content| {
            this.child(
                div()
                    .size_full()
                    .when(shown < 1., |this| this.overflow_hidden().opacity(shown))
                    .child(content),
            )
        })
}

fn tab_icon(icon: TabIcon) -> AnyElement {
    match icon {
        TabIcon::Thread(status, harness) => ThreadStatusIcon::new(status)
            .harness(harness)
            .into_any_element(),
        TabIcon::Draft(project) => ProjectIcon::new(project).into_any_element(),
        TabIcon::Unknown => Icon::new(IconName::PenNewSquare)
            .icon_size(IconSize::Small)
            .color(Color::Muted)
            .into_any_element(),
    }
}

fn tab_body(title: SharedString, icon: TabIcon, active: bool, remote: bool) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .pl(px(8.))
        .pr(px(4.))
        .rounded(px(6.))
        .child(tab_icon(icon))
        .child(
            div().flex_1().min_w_0().child(
                Text::new(title)
                    .size(TextSize::Small)
                    .color(if active { Color::Default } else { Color::Muted })
                    .truncate(true),
            ),
        )
        .when(remote, |this| {
            this.child(
                Icon::new(IconName::Devices)
                    .icon_size(IconSize::XSmall)
                    .color(Color::Muted),
            )
        })
}

fn tab_element(
    info: TabInfo,
    width: Pixels,
    close_keybinding: &Option<SharedString>,
    reopen_keybinding: &Option<SharedString>,
    workspace: &Entity<Workspace>,
    state: &Entity<TabBarState>,
    colors: &ThemeColors,
) -> AnyElement {
    let TabInfo {
        id,
        ix,
        title,
        tooltip,
        icon,
        remote,
        active,
        closable,
        has_right,
        single,
    } = info;
    let key = id.0;
    let group = SharedString::from(format!("tab-{key}"));
    let dragged = DraggedTab {
        id,
        ix,
        title: title.clone(),
        icon: icon.clone(),
        remote,
        width,
    };
    let hover = colors.hover;

    let tab = tab_body(title, icon, active, remote)
        .id(("tab", key))
        .group(group.clone())
        .debug_selector(|| format!("tab-{ix}"))
        .size_full()
        .min_w(px(TAB_MIN_WIDTH))
        .cursor_pointer()
        .map(|this| {
            if active {
                this.bg(hover)
            } else {
                this.hover(move |style| style.bg(hover.opacity(0.6)))
            }
        })
        .with_tooltip(Tooltip::new(tooltip).side(Side::Bottom))
        .on_click({
            let workspace = workspace.downgrade();
            move |_, window, cx| activate(&workspace, id, window, cx)
        })
        .on_aux_click({
            let workspace = workspace.downgrade();
            move |event, window, cx| {
                if event.is_middle_click() {
                    workspace
                        .update(cx, |workspace, cx| workspace.close_tab(id, window, cx))
                        .ok();
                }
            }
        })
        .on_drag(dragged, {
            let state = state.clone();
            move |dragged, _, _, cx| {
                state.update(cx, |state, _| {
                    state.drag = Some(Drag {
                        id: dragged.id,
                        target: Some(dragged.ix),
                    });
                });
                cx.new(|_| dragged.clone())
            }
        })
        .when(closable, |this| {
            let workspace = workspace.downgrade();
            let close_hover = colors.border;
            this.child(
                div()
                    .id(("close-tab", key))
                    .flex_none()
                    .size(px(18.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .hover(move |style| style.bg(close_hover))
                    .child(
                        Icon::new(IconName::WindowClose)
                            .icon_size(IconSize::XSmall)
                            .color(Color::Muted),
                    )
                    .when(!active, |this| {
                        this.invisible().group_hover(group, |style| style.visible())
                    })
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        workspace
                            .update(cx, |workspace, cx| workspace.close_tab(id, window, cx))
                            .ok();
                    }),
            )
        });

    let workspace = workspace.downgrade();
    let close_keybinding = close_keybinding.clone();
    let reopen_keybinding = reopen_keybinding.clone();
    ContextMenu::new(("tab-menu", key))
        .size_full()
        .child(tab)
        .menu(move |_, cx| {
            let can_reopen = (workspace.upgrade())
                .is_some_and(|workspace| workspace.read(cx).can_reopen_tab(cx));
            let reopen = workspace.clone();
            let mut reopen_item = MenuItem::new("Reopen closed tab").icon(IconName::Reset);
            if let Some(keys) = reopen_keybinding.clone() {
                reopen_item = reopen_item.keybinding(keys_text(&keys));
            }
            let close = workspace.clone();
            let others = workspace.clone();
            let right = workspace.clone();
            let mut close_item = MenuItem::new("Close tab").icon(IconName::WindowClose);
            if let Some(keys) = close_keybinding.clone() {
                close_item = close_item.keybinding(keys_text(&keys));
            }
            Menu::new()
                .item(close_item.disabled(!closable).on_click(move |window, cx| {
                    close
                        .update(cx, |workspace, cx| workspace.close_tab(id, window, cx))
                        .ok();
                }))
                .item(MenuItem::new("Close other tabs").disabled(single).on_click(
                    move |window, cx| {
                        others
                            .update(cx, |workspace, cx| {
                                workspace.close_other_tabs(id, window, cx)
                            })
                            .ok();
                    },
                ))
                .item(
                    MenuItem::new("Close tabs to the right")
                        .disabled(!has_right)
                        .on_click(move |window, cx| {
                            right
                                .update(cx, |workspace, cx| {
                                    workspace.close_tabs_to_right(id, window, cx)
                                })
                                .ok();
                        }),
                )
                .separator()
                .item(
                    reopen_item
                        .disabled(!can_reopen)
                        .on_click(move |window, cx| {
                            reopen
                                .update(cx, |workspace, cx| workspace.reopen_tab(window, cx))
                                .ok();
                        }),
                )
        })
        .into_any_element()
}
