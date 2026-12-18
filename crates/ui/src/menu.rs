use std::rc::Rc;

use gpui::{
    AnimationExt, AnyElement, App, Bounds, Div, ElementId, Entity, FocusHandle, FontWeight,
    InteractiveElement, Interactivity, IntoElement, KeyBinding, MouseButton, MouseDownEvent,
    ParentElement, Pixels, Point, RenderOnce, ScrollHandle, SharedString, Size, Stateful,
    StatefulInteractiveElement, StyleRefinement, Styled, TextRun, Window, actions, deferred, div,
    prelude::FluentBuilder, px,
};
use theme::{ActiveTheme, ThemeColors};

use crate::{
    Align, Anchor, Color, Icon, IconName, IconSize, Placement, Scrollbar, ScrollbarSize, Side,
    Text, TextSize,
    animation::{Presence, enter, inert, slide, slide_in},
};

const CONTEXT: &str = "Menu";
const ROW_TEXT: Pixels = px(13.);
const ROW_PAD: Pixels = px(8.);
const ROW_GAP: Pixels = px(8.);
const TRAILING_PAD: Pixels = px(16.);
const TRAILING_GAP: Pixels = px(6.);
const PANEL_PAD: Pixels = px(4.);
/// Panel padding plus border: how far a submenu's first item sits below its panel's top.
const PANEL_INSET: Pixels = px(5.);

actions!(
    menu,
    [
        SelectNext,
        SelectPrev,
        SelectFirst,
        SelectLast,
        Confirm,
        Cancel,
        OpenSubmenu,
        CloseSubmenu
    ]
);

pub(crate) fn bind_keys(cx: &mut App) {
    let context = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("down", SelectNext, context),
        KeyBinding::new("up", SelectPrev, context),
        KeyBinding::new("home", SelectFirst, context),
        KeyBinding::new("end", SelectLast, context),
        KeyBinding::new("pageup", SelectFirst, context),
        KeyBinding::new("pagedown", SelectLast, context),
        KeyBinding::new("enter", Confirm, context),
        KeyBinding::new("space", Confirm, context),
        KeyBinding::new("right", OpenSubmenu, context),
        KeyBinding::new("left", CloseSubmenu, context),
        KeyBinding::new("escape", Cancel, context),
    ]);
}

type Handler = Rc<dyn Fn(&mut Window, &mut App)>;
type MenuBuilder = Rc<dyn Fn(&mut Window, &mut App) -> Menu>;
type OpenChange = Rc<dyn Fn(bool, &mut Window, &mut App)>;

#[derive(Clone)]
pub struct MenuItem {
    label: SharedString,
    description: Option<SharedString>,
    icon: Option<IconName>,
    icon_element: Option<RenderElement>,
    keybinding: Option<SharedString>,
    checked: bool,
    disabled: bool,
    destructive: bool,
    keep_open: bool,
    submenu: Option<Menu>,
    on_click: Option<Handler>,
}

impl MenuItem {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            description: None,
            icon: None,
            icon_element: None,
            keybinding: None,
            checked: false,
            disabled: false,
            destructive: false,
            keep_open: false,
            submenu: None,
            on_click: None,
        }
    }

    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Drawn in the icon's place, for one that isn't a plain `IconName`. At most 16px.
    pub fn icon_element(
        mut self,
        render: impl Fn(&mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        self.icon_element = Some(Rc::new(render));
        self
    }

    fn has_icon(&self) -> bool {
        self.icon.is_some() || self.icon_element.is_some()
    }

    /// A muted second line under the label.
    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// Shown muted at the end of the row, as given (`"Ctrl+C"`).
    pub fn keybinding(mut self, keybinding: impl Into<SharedString>) -> Self {
        self.keybinding = Some(keybinding.into());
        self
    }

    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn destructive(mut self, destructive: bool) -> Self {
        self.destructive = destructive;
        self
    }

    // For items whose effect shows in the menu itself.
    pub fn keep_open(mut self, keep_open: bool) -> Self {
        self.keep_open = keep_open;
        self
    }

    /// Opens beside the item on hover, click, right or enter, instead of calling `on_click`.
    pub fn submenu(mut self, submenu: Menu) -> Self {
        self.submenu = Some(submenu);
        self
    }

    /// Called after the menu closes.
    pub fn on_click(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

type RenderElement = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

#[derive(Clone)]
enum Entry {
    Item(MenuItem),
    Separator,
    Header(SharedString),
    Element(RenderElement),
}

#[derive(Clone)]
struct Overlay {
    focus: FocusHandle,
    dismiss: Handler,
    /// Mouse downs here don't dismiss (the trigger, which toggles).
    ignore: Option<Anchor>,
    key: u64,
    /// How much it shows (see `Presence`); still drawn, but inert, while closing.
    shown: f32,
    closing: bool,
}

#[derive(Clone, IntoElement)]
pub struct Menu {
    entries: Vec<Entry>,
    min_width: Pixels,
    width: Option<Pixels>,
    max_height: Option<Pixels>,
    /// Highlighted and scrolled into view when the menu opens.
    initial: Option<usize>,
    overlay: Option<Overlay>,
}

impl Default for Menu {
    fn default() -> Self {
        Self::new()
    }
}

impl Menu {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            min_width: px(160.),
            max_height: None,
            width: None,
            initial: None,
            overlay: None,
        }
    }

    pub fn item(mut self, item: MenuItem) -> Self {
        self.entries.push(Entry::Item(item));
        self
    }

    pub fn separator(mut self) -> Self {
        self.entries.push(Entry::Separator);
        self
    }

    pub fn header(mut self, title: impl Into<SharedString>) -> Self {
        self.entries.push(Entry::Header(title.into()));
        self
    }

    // Not measured for the menu's width; set `min_width` to fit it.
    pub fn element(
        mut self,
        render: impl Fn(&mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        self.entries.push(Entry::Element(Rc::new(render)));
        self
    }

    /// Default 160px; the menu grows to fit its widest row.
    pub fn min_width(mut self, width: Pixels) -> Self {
        self.min_width = width;
        self
    }

    /// Exact width, ignoring `min_width`; long labels truncate.
    pub fn width(mut self, width: Pixels) -> Self {
        self.width = Some(width);
        self
    }

    /// Scrolls past this height. No limit by default.
    pub fn max_height(mut self, height: Pixels) -> Self {
        self.max_height = Some(height);
        self
    }

    /// Opens with the `ix`th entry highlighted and scrolled into view.
    pub(crate) fn initial(mut self, ix: Option<usize>) -> Self {
        self.initial = ix;
        self
    }

    fn overlay(mut self, overlay: Overlay) -> Self {
        self.overlay = Some(overlay);
        self
    }

    /// The submenu reached by opening the items at `path`, one per level.
    fn submenu_at(&self, path: &[usize]) -> Option<&Menu> {
        let mut menu = self;
        for &ix in path {
            match menu.entries.get(ix) {
                Some(Entry::Item(MenuItem {
                    submenu: Some(submenu),
                    ..
                })) => menu = submenu,
                _ => return None,
            }
        }
        Some(menu)
    }

    fn item_at(&self, ix: usize) -> Option<&MenuItem> {
        match self.entries.get(ix) {
            Some(Entry::Item(item)) => Some(item),
            _ => None,
        }
    }

    /// The width that fits every row without truncating, as if each item were checked when
    /// `reserve_check` (a select, whose check moves between items).
    pub(crate) fn natural_width(&self, reserve_check: bool, window: &Window) -> Pixels {
        let measure = |text: &SharedString, size: Pixels| {
            let style = window.text_style();
            let run = TextRun {
                len: text.len(),
                font: style.font(),
                color: style.color,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            window
                .text_system()
                .shape_line(text.clone(), size, &[run], None)
                .width
        };
        let icons = self
            .entries
            .iter()
            .any(|entry| matches!(entry, Entry::Item(item) if item.has_icon()));
        let rows = self.entries.iter().filter_map(|entry| match entry {
            Entry::Item(item) => Some(item),
            _ => None,
        });
        let widest = rows
            .map(|item| {
                let mut text = measure(&item.label, ROW_TEXT);
                if let Some(description) = &item.description {
                    text = text.max(measure(description, TextSize::XSmall.px()));
                }
                let mut trailing: Vec<Pixels> = Vec::new();
                if let Some(keys) = &item.keybinding {
                    trailing.push(measure(keys, TextSize::Small.px()));
                }
                if item.checked || reserve_check {
                    trailing.push(IconSize::Small.px());
                }
                if item.submenu.is_some() {
                    trailing.push(IconSize::XSmall.px());
                }
                let trailing = match trailing.len() {
                    0 => Pixels::ZERO,
                    n => {
                        ROW_GAP
                            + TRAILING_PAD
                            + trailing.into_iter().fold(Pixels::ZERO, |sum, w| sum + w)
                            + TRAILING_GAP * (n - 1) as f32
                    }
                };
                let icon = match icons {
                    true => IconSize::Small.px() + ROW_GAP,
                    false => Pixels::ZERO,
                };
                icon + text + trailing
            })
            .fold(Pixels::ZERO, Pixels::max);
        // Row padding, panel padding and border, both sides; a pixel spare for rounding.
        widest + (ROW_PAD + PANEL_PAD + px(1.)) * 2. + px(1.)
    }

    /// The next enabled item after `from` (or the first, without one), wrapping around.
    fn step(&self, from: Option<usize>, forward: bool) -> Option<usize> {
        let items: Vec<usize> = (0..self.entries.len())
            .filter(|&ix| self.item_at(ix).is_some_and(|item| !item.disabled))
            .collect();
        let len = items.len();
        if len == 0 {
            return None;
        }
        let ix = match from.and_then(|from| items.iter().position(|&ix| ix == from)) {
            Some(pos) if forward => (pos + 1) % len,
            Some(pos) => (pos + len - 1) % len,
            None if forward => 0,
            None => len - 1,
        };
        Some(items[ix])
    }
}

struct State {
    focus: FocusHandle,
    focused: bool,
    /// The highlighted item in each open level: the menu, then each open submenu.
    highlight: Vec<Option<usize>>,
    /// `open[level]` is the item in that level whose submenu is open.
    open: Vec<usize>,
    /// The level the arrow keys act on.
    active: usize,
    scroll: Vec<ScrollHandle>,
    panels: Vec<Anchor>,
}

impl State {
    fn new(cx: &mut App) -> Self {
        Self {
            focus: cx.focus_handle(),
            focused: false,
            highlight: vec![None],
            open: Vec::new(),
            active: 0,
            scroll: vec![ScrollHandle::new()],
            panels: vec![Anchor::new()],
        }
    }

    /// Closes the submenus below `level`.
    fn close_below(&mut self, level: usize) {
        self.open.truncate(level);
        self.highlight.truncate(level + 1);
        self.scroll.truncate(level + 1);
        self.panels.truncate(level + 1);
        self.active = self.active.min(level);
    }

    fn open_submenu(&mut self, level: usize, ix: usize) {
        if self.open.get(level) == Some(&ix) {
            return;
        }
        self.close_below(level);
        self.open.push(ix);
        self.highlight.push(None);
        self.scroll.push(ScrollHandle::new());
        self.panels.push(Anchor::new());
    }
}

#[derive(Clone)]
struct Ctx {
    state: Entity<State>,
    root: Rc<Menu>,
    dismiss: Option<Handler>,
    shown: f32,
    closing: bool,
}

impl Ctx {
    fn item(&self, level: usize, ix: usize, cx: &App) -> Option<MenuItem> {
        let state = self.state.read(cx);
        self.root
            .submenu_at(state.open.get(..level)?)?
            .item_at(ix)
            .cloned()
    }

    /// The active level and its highlighted item.
    fn highlighted(&self, cx: &App) -> (usize, Option<usize>) {
        let state = self.state.read(cx);
        (state.active, state.highlight[state.active])
    }

    fn navigate(&self, pick: impl Fn(&Menu, Option<usize>) -> Option<usize>, cx: &mut App) {
        self.state.update(cx, |state, cx| {
            let level = state.active;
            let Some(menu) = self.root.submenu_at(&state.open[..level]) else {
                return;
            };
            let Some(ix) = pick(menu, state.highlight[level]) else {
                return;
            };
            state.close_below(level);
            state.highlight[level] = Some(ix);
            state.scroll[level].scroll_to_item(ix);
            cx.notify();
        });
    }

    fn activate(&self, level: usize, ix: usize, keyboard: bool, window: &mut Window, cx: &mut App) {
        let Some(item) = self.item(level, ix, cx).filter(|item| !item.disabled) else {
            return;
        };
        if let Some(submenu) = &item.submenu {
            let first = submenu.step(None, true);
            self.state.update(cx, |state, cx| {
                state.open_submenu(level, ix);
                state.highlight[level] = Some(ix);
                if keyboard {
                    state.active = level + 1;
                    state.highlight[level + 1] = first;
                }
                cx.notify();
            });
            return;
        }
        if let Some(dismiss) = self.dismiss.as_ref().filter(|_| !item.keep_open) {
            dismiss(window, cx);
        }
        if let Some(on_click) = &item.on_click {
            on_click(window, cx);
        }
    }

    fn hover(&self, level: usize, ix: usize, cx: &mut App) {
        let Some(item) = self.item(level, ix, cx) else {
            return;
        };
        self.state.update(cx, |state, cx| {
            let before = (state.highlight.clone(), state.open.clone(), state.active);
            state.active = level;
            if item.disabled {
                state.highlight[level] = None;
                state.close_below(level);
            } else {
                state.highlight[level] = Some(ix);
                match item.submenu {
                    Some(_) => state.open_submenu(level, ix),
                    None => state.close_below(level),
                }
            }
            if before != (state.highlight.clone(), state.open.clone(), state.active) {
                cx.notify();
            }
        });
    }

    fn unhover(&self, level: usize, ix: usize, cx: &mut App) {
        // Going inert unhovers everything; keep the picked row lit while it fades.
        if self.closing {
            return;
        }
        self.state.update(cx, |state, cx| {
            if state.highlight.get(level) == Some(&Some(ix)) && state.open.get(level) != Some(&ix) {
                state.highlight[level] = None;
                cx.notify();
            }
        });
    }

    fn panel(&self, menu: &Menu, level: usize, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        let colors = cx.theme().colors.clone();
        let (highlight, open, scroll, anchor) = {
            let state = self.state.read(cx);
            (
                state.highlight[level],
                state.open.get(level).copied(),
                state.scroll[level].clone(),
                state.panels[level].clone(),
            )
        };
        let icons = menu
            .entries
            .iter()
            .any(|entry| matches!(entry, Entry::Item(item) if item.has_icon()));
        let rows: Vec<AnyElement> = menu
            .entries
            .iter()
            .enumerate()
            .map(|(ix, entry)| match entry {
                Entry::Header(title) => div()
                    .px(px(8.))
                    .pt(px(6.))
                    .pb(px(2.))
                    .child(
                        Text::new(title.clone())
                            .size(TextSize::XSmall)
                            .color(Color::Muted)
                            .weight(FontWeight::MEDIUM),
                    )
                    .into_any_element(),
                Entry::Separator => div()
                    .mx(px(-4.))
                    .my(px(4.))
                    .h(px(1.))
                    .flex_none()
                    .bg(colors.border)
                    .into_any_element(),
                Entry::Element(render) => render(window, cx),
                Entry::Item(item) => {
                    let row = Row {
                        level,
                        ix,
                        highlighted: highlight == Some(ix),
                        open: open == Some(ix),
                        icons,
                    };
                    self.row(item, row, &colors, window, cx)
                }
            })
            .collect();

        div()
            .id(("menu-panel", level))
            .relative()
            .flex()
            .flex_col()
            .flex_none()
            .map(|this| match menu.width {
                Some(width) => this.w(width),
                None => this.min_w(menu.min_width),
            })
            .bg(colors.raised)
            .border_1()
            .border_color(colors.border)
            .rounded(px(8.))
            .shadow_lg()
            .occlude()
            .child(
                div()
                    .id("menu-list")
                    .flex()
                    .flex_col()
                    .p(PANEL_PAD)
                    .when_some(menu.max_height, |this, height| this.max_h(height - px(2.)))
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    .children(rows),
            )
            .child(Scrollbar::vertical(&scroll).size(ScrollbarSize::Small))
            .child(anchor.probe())
    }

    fn row(
        &self,
        item: &MenuItem,
        row: Row,
        colors: &ThemeColors,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let Row { level, ix, .. } = row;
        let (fg, icon_fg, highlight_bg) = if item.destructive {
            (colors.danger, colors.danger, colors.danger.opacity(0.15))
        } else {
            (colors.text, colors.muted, colors.hover)
        };
        let trailing = item.keybinding.is_some() || item.checked || item.submenu.is_some();

        div()
            .id(("menu-item", ix))
            .flex()
            .flex_none()
            .items_center()
            .gap(ROW_GAP)
            .map(|this| match item.description {
                Some(_) => this.min_h(px(28.)).py(px(6.)),
                None => this.h(px(28.)),
            })
            .px(ROW_PAD)
            .rounded(px(5.))
            .text_size(ROW_TEXT)
            .text_color(fg)
            .whitespace_nowrap()
            .when(row.highlighted || row.open, |this| this.bg(highlight_bg))
            .when(item.disabled, |this| this.opacity(0.5))
            .when(row.icons, |this| {
                this.child(
                    div()
                        .flex()
                        .flex_none()
                        .size(IconSize::Small.px())
                        .children(match &item.icon_element {
                            Some(render) => Some(render(window, cx)),
                            None => item.icon.map(|icon| {
                                Icon::new(icon)
                                    .icon_size(IconSize::Small)
                                    .text_color(icon_fg)
                                    .into_any_element()
                            }),
                        }),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(div().truncate().child(item.label.clone()))
                    .children(item.description.clone().map(|description| {
                        Text::new(description)
                            .size(TextSize::XSmall)
                            .color(Color::Muted)
                            .truncate(true)
                    })),
            )
            .when(trailing, |this| {
                this.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(TRAILING_GAP)
                        .pl(TRAILING_PAD)
                        .children(
                            item.keybinding.clone().map(|keys| {
                                Text::new(keys).size(TextSize::Small).color(Color::Muted)
                            }),
                        )
                        .when(item.checked, |this| {
                            this.child(
                                Icon::new(IconName::Check)
                                    .icon_size(IconSize::Small)
                                    .text_color(fg),
                            )
                        })
                        .when(item.submenu.is_some(), |this| {
                            this.child(
                                Icon::new(IconName::ChevronRight)
                                    .icon_size(IconSize::XSmall)
                                    .text_color(colors.muted),
                            )
                        }),
                )
            })
            .on_mouse_move({
                let ctx = self.clone();
                move |_, _, cx| ctx.hover(level, ix, cx)
            })
            .on_hover({
                let ctx = self.clone();
                move |hovered, _, cx| {
                    if !hovered {
                        ctx.unhover(level, ix, cx);
                    }
                }
            })
            .when(!item.disabled, |this| {
                let ctx = self.clone();
                this.cursor_pointer()
                    .on_click(move |_, window, cx| ctx.activate(level, ix, false, window, cx))
            })
            .when_some(
                item.submenu.as_ref().filter(|_| row.open),
                |this, submenu| {
                    // Deferred draws don't inherit opacity or inertness from the root panel.
                    let shown = self.shown;
                    let panel = self.panel(submenu, level + 1, window, cx).with_animation(
                        ("submenu-fade", ix),
                        enter(),
                        move |panel, delta| panel.opacity(delta * shown),
                    );
                    let placement = Placement::beside_parent(PANEL_INSET, panel)
                        .side(Side::Right)
                        .align(Align::Start);
                    this.child(
                        deferred(inert(
                            slide_in(placement, ("submenu-slide", ix)),
                            self.closing,
                        ))
                        .with_priority(level + 2),
                    )
                },
            )
            .into_any_element()
    }
}

#[derive(Clone, Copy)]
struct Row {
    level: usize,
    ix: usize,
    highlighted: bool,
    open: bool,
    icons: bool,
}

impl RenderOnce for Menu {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let overlay = self.overlay.take();
        let key = overlay.as_ref().map_or(0, |overlay| overlay.key);
        let state = window.use_keyed_state(
            ElementId::NamedInteger("ui-menu".into(), key),
            cx,
            |_, cx| {
                let state = State::new(cx);
                if let Some(ix) = self.initial {
                    state.scroll[0].scroll_to_item(ix);
                }
                State {
                    highlight: vec![self.initial],
                    ..state
                }
            },
        );
        let root = Rc::new(self);

        // The menu is rebuilt every frame; close submenus it no longer has.
        let focus = state.update(cx, |state, cx| {
            let valid = (0..=state.open.len())
                .rev()
                .find(|&n| root.submenu_at(&state.open[..n]).is_some())
                .unwrap_or(0);
            state.close_below(valid);
            match &overlay {
                Some(overlay) => overlay.focus.clone(),
                None => {
                    if !state.focused {
                        state.focused = true;
                        window.focus(&state.focus, cx);
                    }
                    state.focus.clone()
                }
            }
        });

        let ctx = Ctx {
            state,
            root: root.clone(),
            dismiss: overlay.as_ref().map(|overlay| overlay.dismiss.clone()),
            shown: overlay.as_ref().map_or(1., |overlay| overlay.shown),
            closing: overlay.as_ref().is_some_and(|overlay| overlay.closing),
        };
        ctx.panel(&root, 0, window, cx)
            .key_context(CONTEXT)
            .track_focus(&focus)
            .on_action({
                let ctx = ctx.clone();
                move |_: &SelectNext, _, cx| ctx.navigate(|menu, ix| menu.step(ix, true), cx)
            })
            .on_action({
                let ctx = ctx.clone();
                move |_: &SelectPrev, _, cx| ctx.navigate(|menu, ix| menu.step(ix, false), cx)
            })
            .on_action({
                let ctx = ctx.clone();
                move |_: &SelectFirst, _, cx| ctx.navigate(|menu, _| menu.step(None, true), cx)
            })
            .on_action({
                let ctx = ctx.clone();
                move |_: &SelectLast, _, cx| ctx.navigate(|menu, _| menu.step(None, false), cx)
            })
            .on_action({
                let ctx = ctx.clone();
                move |_: &Confirm, window, cx| {
                    let (level, highlight) = ctx.highlighted(cx);
                    match highlight {
                        Some(ix) => ctx.activate(level, ix, true, window, cx),
                        None => cx.propagate(),
                    }
                }
            })
            .on_action({
                let ctx = ctx.clone();
                move |_: &OpenSubmenu, window, cx| {
                    let (level, highlight) = ctx.highlighted(cx);
                    let target = highlight.filter(|&ix| {
                        ctx.item(level, ix, cx)
                            .is_some_and(|item| item.submenu.is_some() && !item.disabled)
                    });
                    match target {
                        Some(ix) => ctx.activate(level, ix, true, window, cx),
                        None => cx.propagate(),
                    }
                }
            })
            .on_action({
                let ctx = ctx.clone();
                move |_: &CloseSubmenu, _, cx| {
                    let closed = ctx.state.update(cx, |state, cx| {
                        let level = match state.active {
                            0 if state.open.is_empty() => return false,
                            0 => 0,
                            active => active - 1,
                        };
                        state.close_below(level);
                        cx.notify();
                        true
                    });
                    if !closed {
                        cx.propagate();
                    }
                }
            })
            .on_action({
                let ctx = ctx.clone();
                move |_: &Cancel, window, cx| {
                    let closed = ctx.state.update(cx, |state, cx| {
                        let Some(level) = state.open.len().checked_sub(1) else {
                            return false;
                        };
                        state.close_below(level);
                        cx.notify();
                        true
                    });
                    match &ctx.dismiss {
                        _ if closed => {}
                        Some(dismiss) => dismiss(window, cx),
                        None => cx.propagate(),
                    }
                }
            })
            .opacity(ctx.shown)
            .when_some(
                overlay.filter(|overlay| !overlay.closing),
                |this, overlay| {
                    let state = ctx.state.clone();
                    this.on_mouse_down_out(move |event: &MouseDownEvent, window, cx| {
                        let inside = |anchor: &Anchor| {
                            anchor
                                .bounds()
                                .is_some_and(|bounds| bounds.contains(&event.position))
                        };
                        if !state.read(cx).panels.iter().any(inside)
                            && !overlay.ignore.as_ref().is_some_and(inside)
                        {
                            (overlay.dismiss)(window, cx);
                        }
                    })
                },
            )
    }
}

struct OverlayState {
    open: bool,
    was_open: bool,
    position: Point<Pixels>,
    /// Bumped on every open so the menu starts fresh, even when reopened in the same frame.
    key: u64,
    focus: FocusHandle,
    restore: Option<FocusHandle>,
    trigger: Anchor,
    presence: Presence,
}

impl OverlayState {
    fn new(cx: &mut App) -> Self {
        Self {
            open: false,
            was_open: false,
            position: Point::default(),
            key: 0,
            focus: cx.focus_handle(),
            restore: None,
            trigger: Anchor::new(),
            presence: Presence::default(),
        }
    }
}

fn set_open(
    state: &Entity<OverlayState>,
    open: bool,
    position: Option<Point<Pixels>>,
    cx: &mut App,
) {
    state.update(cx, |state, cx| {
        if open {
            state.key += 1;
        }
        state.open = open;
        if let Some(position) = position {
            state.position = position;
        }
        cx.notify();
    });
}

fn sync(state: &Entity<OverlayState>, window: &mut Window, cx: &mut App) -> Option<Overlay> {
    state.update(cx, |this, cx| {
        if this.open && !this.was_open {
            this.restore = window.focused(cx);
            window.focus(&this.focus, cx);
        } else if !this.open && this.was_open {
            if this.focus.contains_focused(window, cx)
                && let Some(restore) = this.restore.take()
            {
                window.focus(&restore, cx);
            }
            this.restore = None;
        }
        this.was_open = this.open;
        let shown = this.presence.step(this.open, window, cx);
        (shown > 0.).then(|| Overlay {
            focus: this.focus.clone(),
            dismiss: Rc::new({
                let state = state.clone();
                move |_, cx| set_open(&state, false, None, cx)
            }),
            ignore: None,
            key: this.key,
            shown,
            closing: !this.open,
        })
    })
}

#[derive(IntoElement)]
pub struct DropdownMenu {
    id: ElementId,
    trigger: Option<TriggerBuilder>,
    menu: Option<MenuBuilder>,
    side: Side,
    align: Align,
    full_width: bool,
    match_trigger_width: bool,
}

type TriggerBuilder = Box<dyn FnOnce(bool) -> AnyElement>;

impl DropdownMenu {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            trigger: None,
            menu: None,
            side: Side::Bottom,
            align: Align::Start,
            full_width: false,
            match_trigger_width: false,
        }
    }

    pub fn trigger(mut self, trigger: impl IntoElement) -> Self {
        let trigger = trigger.into_any_element();
        self.trigger = Some(Box::new(move |_| trigger));
        self
    }

    /// A trigger drawn knowing whether the menu is open.
    pub fn trigger_with(mut self, trigger: impl FnOnce(bool) -> AnyElement + 'static) -> Self {
        self.trigger = Some(Box::new(trigger));
        self
    }

    /// Makes the menu exactly as wide as the trigger (otherwise at least as wide).
    pub(crate) fn match_trigger_width(mut self, matched: bool) -> Self {
        self.match_trigger_width = matched;
        self
    }

    /// Stretches the trigger to the parent's width.
    pub(crate) fn full_width(mut self, full_width: bool) -> Self {
        self.full_width = full_width;
        self
    }

    /// Builds the menu; called only while it shows (open or closing).
    pub fn menu(mut self, menu: impl Fn(&mut Window, &mut App) -> Menu + 'static) -> Self {
        self.menu = Some(Rc::new(menu));
        self
    }

    /// Default `Bottom`.
    pub fn side(mut self, side: Side) -> Self {
        self.side = side;
        self
    }

    /// Default `Start`.
    pub fn align(mut self, align: Align) -> Self {
        self.align = align;
        self
    }
}

impl RenderOnce for DropdownMenu {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id.clone(), cx, |_, cx| OverlayState::new(cx));
        let overlay = sync(&state, window, cx);
        let trigger = state.read(cx).trigger.clone();
        let open = overlay.as_ref().is_some_and(|overlay| !overlay.closing);

        // A stretching parent (a flex column) stretches the outer box; the inner one hugs the
        // trigger, so only the trigger toggles and the menu measures the trigger itself.
        let inner = div()
            .id(self.id)
            .relative()
            .flex()
            .map(|this| match self.full_width {
                true => this.flex_1(),
                false => this.flex_none(),
            })
            .children(self.trigger.map(|trigger| trigger(open)))
            .child(trigger.probe())
            .on_click({
                let state = state.clone();
                move |_, _, cx| {
                    let open = !state.read(cx).open;
                    set_open(&state, open, None, cx);
                }
            })
            .when_some(self.menu.zip(overlay), |this, (menu, overlay)| {
                let (shown, closing) = (overlay.shown, overlay.closing);
                let mut menu = menu(window, cx);
                if let Some(bounds) = trigger.bounds() {
                    match self.match_trigger_width {
                        true => menu.width = Some(bounds.size.width),
                        false => menu.min_width = menu.min_width.max(bounds.size.width),
                    }
                }
                let menu = menu.overlay(Overlay {
                    ignore: Some(trigger),
                    ..overlay
                });
                let placement = Placement::beside_parent(px(0.), menu)
                    .side(self.side)
                    .align(self.align);
                this.child(deferred(inert(slide(placement, shown), closing)).with_priority(1))
            });

        div()
            .flex()
            .flex_none()
            .when(self.full_width, |this| this.w_full())
            .child(inner)
    }
}

#[derive(IntoElement)]
pub struct ContextMenu {
    id: ElementId,
    base: Stateful<Div>,
    menu: Option<MenuBuilder>,
    on_open_change: Option<OpenChange>,
}

impl ContextMenu {
    pub fn new(id: impl Into<ElementId>) -> Self {
        let id = id.into();
        Self {
            base: div().id(id.clone()),
            id,
            menu: None,
            on_open_change: None,
        }
    }

    pub fn on_open_change(
        mut self,
        handler: impl Fn(bool, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_open_change = Some(Rc::new(handler));
        self
    }

    /// Builds the menu; called only while it shows (open or closing).
    pub fn menu(mut self, menu: impl Fn(&mut Window, &mut App) -> Menu + 'static) -> Self {
        self.menu = Some(Rc::new(menu));
        self
    }
}

impl ParentElement for ContextMenu {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.base.extend(elements);
    }
}

impl Styled for ContextMenu {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl InteractiveElement for ContextMenu {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}

impl RenderOnce for ContextMenu {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id.clone(), cx, |_, cx| OverlayState::new(cx));
        let (open, was_open) = (state.read(cx).open, state.read(cx).was_open);
        let overlay = sync(&state, window, cx);
        let position = state.read(cx).position;
        if open != was_open
            && let Some(handler) = self.on_open_change
        {
            window.defer(cx, move |window, cx| handler(open, window, cx));
        }

        self.base
            .on_mouse_down(MouseButton::Right, {
                let state = state.clone();
                move |event, _, cx| {
                    cx.stop_propagation();
                    set_open(&state, true, Some(event.position), cx);
                }
            })
            .when_some(self.menu.zip(overlay), |this, (menu, overlay)| {
                let (shown, closing) = (overlay.shown, overlay.closing);
                let menu = menu(window, cx).overlay(overlay);
                let placement = Placement::new(Bounds::new(position, Size::default()), menu)
                    .side(Side::Bottom)
                    .align(Align::Start)
                    .offset(px(0.));
                this.child(deferred(inert(slide(placement, shown), closing)).with_priority(1))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn menu() -> Menu {
        Menu::new()
            .header("Agent")
            .item(MenuItem::new("Rename"))
            .item(MenuItem::new("Pause").disabled(true))
            .separator()
            .item(MenuItem::new("Move to").submenu(Menu::new().item(MenuItem::new("Workspace"))))
            .item(MenuItem::new("Delete").destructive(true))
    }

    #[test]
    fn steps_over_headers_separators_and_disabled_items() {
        let menu = menu();
        assert_eq!(menu.step(None, true), Some(1));
        assert_eq!(menu.step(Some(1), true), Some(4));
        assert_eq!(menu.step(Some(5), true), Some(1));
        assert_eq!(menu.step(None, false), Some(5));
        assert_eq!(menu.step(Some(1), false), Some(5));
    }

    #[test]
    fn finds_submenus_by_path() {
        let menu = menu();
        assert!(
            menu.submenu_at(&[4])
                .is_some_and(|sub| sub.entries.len() == 1)
        );
        assert!(menu.submenu_at(&[1]).is_none());
        assert!(menu.submenu_at(&[9]).is_none());
    }
}
