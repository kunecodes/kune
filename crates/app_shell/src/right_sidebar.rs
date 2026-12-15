mod panel;

use gpui::{
    AnyElement, App, AppContext, Context, FocusHandle, Focusable, InteractiveElement, IntoElement,
    MouseButton, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled,
    WeakEntity, Window, div, prelude::FluentBuilder, px,
};
use settings::Settings;
use theme::{ActiveTheme, ThemeColors};
use ui::{
    Button, ButtonSize, ButtonVariant, Color, ContextMenu, DropdownMenu, Icon, IconName, IconSize,
    Menu, MenuItem, Side, Text, TextSize, Tooltip, TooltipExt,
};

pub use panel::PanelKind;

use crate::CloseTab;

const CONTEXT: &str = "RightSidebar";
const DEFAULT_TABS: &[PanelKind] = &[PanelKind::Changes, PanelKind::Files, PanelKind::Terminal];
const TAB_STRIP_HEIGHT: gpui::Pixels = px(40.);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PanelTabId(u64);

pub struct PanelTab {
    id: PanelTabId,
    kind: PanelKind,
    number: usize,
}

impl PanelTab {
    pub fn id(&self) -> PanelTabId {
        self.id
    }

    pub fn kind(&self) -> PanelKind {
        self.kind
    }

    pub fn title(&self) -> SharedString {
        match self.number {
            1 => self.kind.label().into(),
            n => format!("{} {n}", self.kind.label()).into(),
        }
    }
}

pub struct RightSidebar {
    tabs: Vec<PanelTab>,
    active: Option<usize>,
    next_id: u64,
    focus_handle: FocusHandle,
}

impl Focusable for RightSidebar {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl RightSidebar {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let saved = &cx.device_settings().workbench;
        let saved_active = saved.right_active_tab;
        let kinds: Vec<(Option<usize>, PanelKind)> = match &saved.right_tabs {
            Some(ids) => ids
                .iter()
                .enumerate()
                .filter_map(|(ix, id)| Some((Some(ix), PanelKind::from_id(id)?)))
                .collect(),
            None => DEFAULT_TABS.iter().map(|kind| (None, *kind)).collect(),
        };

        let mut this = Self {
            tabs: Vec::new(),
            active: None,
            next_id: 0,
            focus_handle: cx.focus_handle(),
        };
        for (saved_ix, kind) in kinds {
            if kind.one_tab_only() && this.tabs.iter().any(|tab| tab.kind == kind) {
                continue;
            }
            if saved_ix.is_some() && saved_ix == saved_active {
                this.active = Some(this.tabs.len());
            }
            this.push(kind);
        }
        if this.active.is_none() && !this.tabs.is_empty() {
            this.active = Some(0);
        }
        this
    }

    pub fn tabs(&self) -> &[PanelTab] {
        &self.tabs
    }

    pub fn active_index(&self) -> Option<usize> {
        self.active
    }

    pub fn active_tab(&self) -> Option<&PanelTab> {
        self.tabs.get(self.active?)
    }

    pub fn open(&mut self, kind: PanelKind, cx: &mut Context<Self>) {
        let existing = kind
            .one_tab_only()
            .then(|| self.tabs.iter().position(|tab| tab.kind == kind))
            .flatten();
        self.active = Some(existing.unwrap_or_else(|| {
            self.push(kind);
            self.tabs.len() - 1
        }));
        self.save(cx);
    }

    pub fn activate(&mut self, id: PanelTabId, cx: &mut Context<Self>) {
        if let Some(ix) = self.index_of(id)
            && self.active != Some(ix)
        {
            self.active = Some(ix);
            self.save(cx);
        }
    }

    pub fn close(&mut self, id: PanelTabId, cx: &mut Context<Self>) {
        let Some(ix) = self.index_of(id) else {
            return;
        };
        self.tabs.remove(ix);
        self.active = match self.active {
            _ if self.tabs.is_empty() => None,
            Some(active) if active > ix => Some(active - 1),
            Some(active) if active == ix => Some(ix.min(self.tabs.len() - 1)),
            active => active,
        };
        self.save(cx);
    }

    pub fn close_active(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.active_tab().map(|tab| tab.id) {
            self.close(id, cx);
        }
    }

    pub fn close_others(&mut self, id: PanelTabId, cx: &mut Context<Self>) {
        self.tabs.retain(|tab| tab.id == id);
        self.active = (!self.tabs.is_empty()).then_some(0);
        self.save(cx);
    }

    pub fn close_to_right(&mut self, id: PanelTabId, cx: &mut Context<Self>) {
        let Some(ix) = self.index_of(id) else {
            return;
        };
        self.tabs.truncate(ix + 1);
        if self.active.is_some_and(|active| active > ix) {
            self.active = Some(ix);
        }
        self.save(cx);
    }

    pub fn move_tab(&mut self, id: PanelTabId, to: usize, cx: &mut Context<Self>) {
        let Some(from) = self.index_of(id) else {
            return;
        };
        let to = to.min(self.tabs.len() - 1);
        if from == to {
            return;
        }
        let active_id = self.active_tab().map(|tab| tab.id);
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active = active_id.and_then(|id| self.index_of(id));
        self.save(cx);
    }

    fn index_of(&self, id: PanelTabId) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.id == id)
    }

    fn push(&mut self, kind: PanelKind) {
        let number = (1..)
            .find(|n| {
                !self
                    .tabs
                    .iter()
                    .any(|tab| tab.kind == kind && tab.number == *n)
            })
            .unwrap_or(1);
        self.tabs.push(PanelTab {
            id: PanelTabId(self.next_id),
            kind,
            number,
        });
        self.next_id += 1;
    }

    fn save(&self, cx: &mut Context<Self>) {
        let ids = self
            .tabs
            .iter()
            .map(|tab| tab.kind.id().to_owned())
            .collect();
        let active = self.active;
        cx.update_device_settings(|settings| {
            settings.workbench.right_tabs = Some(ids);
            settings.workbench.right_active_tab = active;
        });
        cx.notify();
    }
}

impl Render for RightSidebar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors.clone();
        let this = cx.entity().downgrade();
        let close_keybinding = keymap::keys_for(&CloseTab, cx);
        let content = match self.active_tab() {
            Some(tab) => panel::mock_content(tab.kind, tab.title()).into_any_element(),
            None => empty_state(&this).into_any_element(),
        };

        div()
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &CloseTab, _, cx| this.close_active(cx)))
            // Something inside that took focus on this click (a future terminal) keeps it.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    if !this.focus_handle.contains_focused(window, cx) {
                        window.focus(&this.focus_handle, cx);
                    }
                }),
            )
            .size_full()
            .flex()
            .flex_col()
            .child(self.tab_strip(&this, close_keybinding, &colors))
            .child(div().flex_1().min_h_0().child(content))
    }
}

impl RightSidebar {
    fn tab_strip(
        &self,
        this: &WeakEntity<Self>,
        close_keybinding: Option<SharedString>,
        colors: &ThemeColors,
    ) -> impl IntoElement {
        let len = self.tabs.len();
        let mut tabs: Vec<AnyElement> = Vec::with_capacity(len * 2);
        for (ix, tab) in self.tabs.iter().enumerate() {
            if ix > 0 {
                let hidden = self.active == Some(ix) || self.active == Some(ix - 1);
                tabs.push(
                    div()
                        .flex_none()
                        .w(px(1.))
                        .h(px(14.))
                        .when(!hidden, |el| el.bg(colors.border))
                        .into_any_element(),
                );
            }
            tabs.push(tab_element(
                TabInfo {
                    id: tab.id,
                    ix,
                    kind: tab.kind,
                    title: tab.title(),
                    active: self.active == Some(ix),
                    has_right: ix + 1 < len,
                    single: len == 1,
                },
                &close_keybinding,
                this,
                colors,
            ));
        }

        div()
            .flex_none()
            .h(TAB_STRIP_HEIGHT)
            .flex()
            .items_center()
            .gap(px(2.))
            .px(px(6.))
            .border_b_1()
            .border_color(colors.border)
            .child(
                div()
                    .id("right-sidebar-tabs")
                    .min_w_0()
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .overflow_x_scroll()
                    .children(tabs),
            )
            .child(new_tab_menu(this))
    }
}

fn new_tab_menu(this: &WeakEntity<RightSidebar>) -> impl IntoElement {
    let this = this.clone();
    DropdownMenu::new("right-sidebar-new-tab")
        .trigger(
            Button::new("right-sidebar-new-tab-trigger")
                .icon(IconName::Plus)
                .variant(ButtonVariant::Ghost)
                .with_tooltip(Tooltip::new("New tab").side(Side::Bottom)),
        )
        .menu(move |_, _| {
            PanelKind::ALL.iter().fold(Menu::new(), |menu, kind| {
                let this = this.clone();
                let kind = *kind;
                menu.item(
                    MenuItem::new(kind.label())
                        .icon(kind.icon())
                        .on_click(move |_, cx| {
                            this.update(cx, |this, cx| this.open(kind, cx)).ok();
                        }),
                )
            })
        })
}

fn empty_state(this: &WeakEntity<RightSidebar>) -> impl IntoElement {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(12.))
        .child(
            Text::new("No open tabs")
                .size(TextSize::Small)
                .color(Color::Muted),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .justify_center()
                .gap(px(4.))
                .children(PanelKind::ALL.iter().map(|kind| {
                    let this = this.clone();
                    let kind = *kind;
                    Button::new(SharedString::from(format!(
                        "right-sidebar-open-{}",
                        kind.id()
                    )))
                    .icon(kind.icon())
                    .label(kind.label())
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Small)
                    .on_click(move |_, _, cx| {
                        this.update(cx, |this, cx| this.open(kind, cx)).ok();
                    })
                })),
        )
}

struct TabInfo {
    id: PanelTabId,
    ix: usize,
    kind: PanelKind,
    title: SharedString,
    active: bool,
    has_right: bool,
    single: bool,
}

#[derive(Clone)]
struct DraggedPanelTab {
    id: PanelTabId,
    ix: usize,
    kind: PanelKind,
    title: SharedString,
}

impl Render for DraggedPanelTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = &cx.theme().colors;
        div()
            .font_family(ui::SANS)
            .h(px(28.))
            .max_w(px(200.))
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(8.))
            .rounded(px(6.))
            .bg(colors.hover)
            .shadow_md()
            .opacity(0.9)
            .child(
                Icon::new(self.kind.icon())
                    .icon_size(IconSize::Small)
                    .color(Color::Muted),
            )
            .child(
                Text::new(self.title.clone())
                    .size(TextSize::Small)
                    .truncate(true),
            )
    }
}

fn drop_zone(
    id: PanelTabId,
    ix: usize,
    after: bool,
    this: &WeakEntity<RightSidebar>,
    colors: &ThemeColors,
) -> impl IntoElement {
    let accent = colors.accent;
    let target = move |dragged: &DraggedPanelTab| {
        let to = if after { ix + 1 } else { ix };
        let to = if dragged.ix < to { to - 1 } else { to };
        (dragged.id != id && to != dragged.ix).then_some(to)
    };
    let this = this.clone();
    div()
        .id(("right-tab-drop", id.0 * 2 + after as u64))
        .absolute()
        .top_0()
        .bottom_0()
        .w_1_2()
        .map(|el| if after { el.right_0() } else { el.left_0() })
        .drag_over::<DraggedPanelTab>(move |style, dragged, _, _| {
            if target(dragged).is_none() {
                style
            } else if after {
                style.border_r_2().border_color(accent)
            } else {
                style.border_l_2().border_color(accent)
            }
        })
        .on_drop(move |dragged: &DraggedPanelTab, _, cx| {
            if let Some(to) = target(dragged) {
                this.update(cx, |this, cx| this.move_tab(dragged.id, to, cx))
                    .ok();
            }
        })
}

fn tab_element(
    info: TabInfo,
    close_keybinding: &Option<SharedString>,
    this: &WeakEntity<RightSidebar>,
    colors: &ThemeColors,
) -> AnyElement {
    let TabInfo {
        id,
        ix,
        kind,
        title,
        active,
        has_right,
        single,
    } = info;
    let key = id.0;
    let group = SharedString::from(format!("right-tab-{key}"));
    let dragged = DraggedPanelTab {
        id,
        ix,
        kind,
        title: title.clone(),
    };
    let hover = colors.hover;
    let close_hover = colors.border;

    let tab = div()
        .id(("right-tab", key))
        .group(group.clone())
        .relative()
        .h_full()
        .flex()
        .items_center()
        .gap(px(6.))
        .pl(px(8.))
        .pr(px(4.))
        .rounded(px(6.))
        .cursor_pointer()
        .map(|el| {
            if active {
                el.bg(hover)
            } else {
                el.hover(move |style| style.bg(hover.opacity(0.6)))
            }
        })
        .on_click({
            let this = this.clone();
            move |_, _, cx| {
                this.update(cx, |this, cx| this.activate(id, cx)).ok();
            }
        })
        .on_aux_click({
            let this = this.clone();
            move |event, _, cx| {
                if event.is_middle_click() {
                    this.update(cx, |this, cx| this.close(id, cx)).ok();
                }
            }
        })
        .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
        .child(drop_zone(id, ix, false, this, colors))
        .child(drop_zone(id, ix, true, this, colors))
        .child(
            Icon::new(kind.icon())
                .icon_size(IconSize::Small)
                .color(if active { Color::Default } else { Color::Muted }),
        )
        .child(
            div().min_w_0().child(
                Text::new(title)
                    .size(TextSize::Small)
                    .color(if active { Color::Default } else { Color::Muted })
                    .truncate(true),
            ),
        )
        .child(
            div()
                .id(("close-right-tab", key))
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
                .when(!active, |el| {
                    el.invisible().group_hover(group, |style| style.visible())
                })
                .on_click({
                    let this = this.clone();
                    move |_, _, cx| {
                        cx.stop_propagation();
                        this.update(cx, |this, cx| this.close(id, cx)).ok();
                    }
                }),
        );

    let this = this.clone();
    let close_keybinding = close_keybinding.clone();
    ContextMenu::new(("right-tab-menu", key))
        .h_full()
        .flex_none()
        .max_w(px(160.))
        .child(tab)
        .menu(move |_, _| {
            let close = this.clone();
            let others = this.clone();
            let right = this.clone();
            let mut close_item = MenuItem::new("Close tab").icon(IconName::WindowClose);
            if let Some(keys) = close_keybinding.clone() {
                close_item = close_item.keybinding(keys);
            }
            Menu::new()
                .item(close_item.on_click(move |_, cx| {
                    close.update(cx, |this, cx| this.close(id, cx)).ok();
                }))
                .item(
                    MenuItem::new("Close other tabs")
                        .disabled(single)
                        .on_click(move |_, cx| {
                            others.update(cx, |this, cx| this.close_others(id, cx)).ok();
                        }),
                )
                .item(
                    MenuItem::new("Close tabs to the right")
                        .disabled(!has_right)
                        .on_click(move |_, cx| {
                            right
                                .update(cx, |this, cx| this.close_to_right(id, cx))
                                .ok();
                        }),
                )
        })
        .into_any_element()
}
