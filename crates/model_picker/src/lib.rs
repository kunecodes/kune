use std::{rc::Rc, sync::Arc, time::Duration};

use gpui::{
    Animation, AnimationExt, AnyElement, App, AppContext, Context, ElementId, Entity, Focusable,
    FontWeight, InteractiveElement, IntoElement, KeyBinding, MouseButton, MouseDownEvent,
    ParentElement, Pixels, RenderOnce, ScrollHandle, SharedString, StatefulInteractiveElement,
    Styled, Subscription, Window, actions, deferred, div, ease_out_quint, point,
    prelude::FluentBuilder, px,
};
use protocol::{Effort, HarnessId, HarnessInfo, ModelInfo, RunConfig};
use settings::Settings;
use theme::ActiveTheme;
use ui::{
    Align, Anchor, Icon, IconName, IconSize, IconSwap, InputSize, Placement, Popover, Roll, Side,
    TextInput, TextInputEvent, Tooltip, TooltipExt, harness_icon,
};

actions!(model_picker, [SelectNext, SelectPrev, PageDown, PageUp]);

const CONTEXT: &str = "ModelPicker";

const CHIP: Pixels = px(28.);
const WIDTH: Pixels = px(288.);
const SIDE_WIDTH: Pixels = px(160.);
const PAD: Pixels = px(4.);
const ROW: Pixels = px(28.);
const ROW_GAP: Pixels = px(2.);
// Tabs and scrolling count in rows.
const PITCH: f32 = 30.;
const VISIBLE_ROWS: usize = 7;
const TEXT: Pixels = px(13.);
// Its panel's padding and border: how far a footer row sits in from the card's edge.
const INSET: Pixels = px(5.);

pub fn init(cx: &mut App) {
    let context = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("down", SelectNext, context),
        KeyBinding::new("up", SelectPrev, context),
        KeyBinding::new("pagedown", PageDown, context),
        KeyBinding::new("pageup", PageUp, context),
    ]);
}

type OnOpen = Rc<dyn Fn(&mut App)>;
type OnChange = Rc<dyn Fn(&RunConfig, &mut Window, &mut App)>;
type OnSwitch = Rc<dyn Fn(&HarnessId, &RunConfig, &mut Window, &mut App)>;
type TriggerFn = Box<dyn FnOnce(&TriggerState, &App) -> AnyElement>;

pub struct TriggerState<'a> {
    pub harness: &'a HarnessInfo,
    pub model: &'a ModelInfo,
    // Fitted to the harness.
    pub config: &'a RunConfig,
    pub open: bool,
}

// A model chip and its card: the harness's models (starred first) with a search above and the
// picked model's fast mode and effort below, each opening its choices in a card beside it.
// Picking a model keeps the card open so its effort can be set next. With `switchable`, other
// harnesses' models are listed too, and picking one switches harness.
#[derive(IntoElement)]
pub struct ModelPicker {
    id: ElementId,
    harness: HarnessInfo,
    config: RunConfig,
    harnesses: Vec<HarnessInfo>,
    radius: Pixels,
    model_only: bool,
    slim: bool,
    side: Side,
    align: Align,
    trigger: Option<TriggerFn>,
    on_open: Option<OnOpen>,
    on_change: Option<OnChange>,
    on_switch: Option<OnSwitch>,
}

impl ModelPicker {
    pub fn new(id: impl Into<ElementId>, harness: HarnessInfo, config: &RunConfig) -> Self {
        let config = harness.fit(config);
        Self {
            id: id.into(),
            harness,
            config,
            harnesses: Vec::new(),
            radius: px(6.),
            model_only: false,
            slim: false,
            side: Side::Top,
            align: Align::End,
            trigger: None,
            on_open: None,
            on_change: None,
            on_switch: None,
        }
    }

    // Every harness to pick from, in the order they're listed (the current one among them).
    // `on_switch` gets another harness and its fitted config, keeping the effort, fast mode
    // and access where it takes them.
    pub fn switchable(
        mut self,
        harnesses: Vec<HarnessInfo>,
        on_switch: impl Fn(&HarnessId, &RunConfig, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.harnesses = harnesses;
        self.on_switch = Some(Rc::new(on_switch));
        self
    }

    pub fn radius(mut self, radius: Pixels) -> Self {
        self.radius = radius;
        self
    }

    pub fn model_only(mut self, model_only: bool) -> Self {
        self.model_only = model_only;
        self
    }

    // A quieter chip: all muted, no harness mark.
    pub fn slim(mut self, slim: bool) -> Self {
        self.slim = slim;
        self
    }

    pub fn placement(mut self, side: Side, align: Align) -> Self {
        self.side = side;
        self.align = align;
        self
    }

    pub fn trigger(
        mut self,
        trigger: impl FnOnce(&TriggerState, &App) -> AnyElement + 'static,
    ) -> Self {
        self.trigger = Some(Box::new(trigger));
        self
    }

    pub fn on_open(mut self, handler: impl Fn(&mut App) + 'static) -> Self {
        self.on_open = Some(Rc::new(handler));
        self
    }

    pub fn on_change(
        mut self,
        handler: impl Fn(&RunConfig, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for ModelPicker {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Some(model) = self.harness.model(&self.config).cloned() else {
            return div().into_any_element();
        };
        let key = ElementId::NamedChild(Arc::new(self.id.clone()), "model-picker".into());
        let state = window.use_keyed_state(key, cx, State::new);
        let mut harnesses: Vec<HarnessInfo> = (self.harnesses.into_iter())
            .filter(|harness| !harness.models.is_empty())
            .collect();
        match harnesses.iter().position(|h| h.id == self.harness.id) {
            Some(ix) => harnesses[ix] = self.harness.clone(),
            None => harnesses.insert(0, self.harness.clone()),
        }
        let props = Rc::new(Props {
            harness: self.harness,
            harnesses,
            config: self.config,
            model,
            model_only: self.model_only,
            on_change: self.on_change,
            on_switch: self.on_switch,
        });
        let (open, anchor) = state.update(cx, |state, _| {
            state.props = Some(props.clone());
            (state.open, state.trigger.clone())
        });
        let trigger = match self.trigger {
            Some(trigger) => {
                let trigger_state = TriggerState {
                    harness: &props.harness,
                    model: &props.model,
                    config: &props.config,
                    open,
                };
                div()
                    .flex_none()
                    .child(trigger(&trigger_state, cx))
                    .child(anchor.probe())
                    .into_any_element()
            }
            None if self.slim => {
                slim_chip(&props, self.radius, open, anchor, cx).into_any_element()
            }
            None => chip(&props, self.radius, anchor, cx).into_any_element(),
        };

        let content = state.clone();
        let on_open = self.on_open;
        Popover::new(self.id)
            .side(self.side)
            .align(self.align)
            .offset(px(8.))
            .open(open)
            .dismiss_on_outside_click(false)
            .on_open_change(move |open, _, cx| {
                state.update(cx, |state, cx| state.set_open(open, cx));
                if let Some(on_open) = on_open.as_ref().filter(|_| open) {
                    on_open(cx);
                }
            })
            .trigger(trigger)
            .content(move |window, cx| content.update(cx, |state, cx| state.card(window, cx)))
            .into_any_element()
    }
}

struct Props {
    harness: HarnessInfo,
    // Those with models, the current one among them.
    harnesses: Vec<HarnessInfo>,
    // Fitted to the harness.
    config: RunConfig,
    model: ModelInfo,
    model_only: bool,
    on_change: Option<OnChange>,
    on_switch: Option<OnSwitch>,
}

#[derive(Clone)]
struct Row {
    // Its index in `Props::harnesses`.
    harness: usize,
    model: ModelInfo,
    starred: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    Starred,
    Harness(usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SideCard {
    Fast,
    Effort,
}

struct State {
    props: Option<Rc<Props>>,
    open: bool,
    search: Entity<TextInput>,
    // The row under the pointer or the arrow keys.
    active: usize,
    side: Option<SideCard>,
    scroll: ScrollHandle,
    trigger: Anchor,
    fast_row: Anchor,
    effort_row: Anchor,
    side_card: Anchor,
    // Set on open; the search takes focus once the card is drawn, after the popover
    // has focused its panel.
    focus_search: bool,
    _search: Subscription,
}

impl State {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            TextInput::new(window, cx)
                .size(InputSize::Medium)
                .padding_x(px(0.))
                .bordered(false)
                .filled(false)
                .placeholder("Search models…")
        });
        let _search = cx.subscribe_in(&search, window, |this, _, event, window, cx| match event {
            TextInputEvent::Changed => {
                this.active = 0;
                this.scroll.set_offset(point(px(0.), px(0.)));
                cx.notify();
            }
            TextInputEvent::Submitted => {
                if let Some(row) = this.shown(cx).get(this.active).cloned() {
                    this.pick(&row, window, cx);
                }
            }
            _ => {}
        });
        Self {
            props: None,
            open: false,
            search,
            active: 0,
            side: None,
            scroll: ScrollHandle::new(),
            trigger: Anchor::new(),
            fast_row: Anchor::new(),
            effort_row: Anchor::new(),
            side_card: Anchor::new(),
            focus_search: false,
            _search,
        }
    }

    // Opens on the current model: at the top of the list when it's near there, else centred.
    fn set_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if open && !self.open {
            self.search.update(cx, |search, cx| search.set_text("", cx));
            let selected = self.selected(&self.shown(cx)).unwrap_or(0);
            self.active = selected;
            let top = match selected {
                ix if ix + 2 >= VISIBLE_ROWS => (ix - VISIBLE_ROWS / 2) as f32 * PITCH,
                _ => 0.,
            };
            self.scroll.set_offset(point(px(0.), px(-top)));
            self.focus_search = true;
        }
        if !open {
            self.side = None;
        }
        self.open = open;
        cx.notify();
    }

    // Starred models first, then each harness's, in its order.
    fn rows(&self, cx: &App) -> (Vec<Row>, Vec<(Group, usize)>) {
        let Some(props) = &self.props else {
            return Default::default();
        };
        let starred = &cx.settings().starred_models;
        let (first, rest): (Vec<Row>, Vec<Row>) = (props.harnesses.iter().enumerate())
            .flat_map(|(harness, info)| {
                info.models.iter().map(move |model| Row {
                    harness,
                    model: model.clone(),
                    starred: starred.contains(&model.id),
                })
            })
            .partition(|row| row.starred);
        let mut groups = Vec::new();
        if !first.is_empty() {
            groups.push((Group::Starred, 0));
        }
        for (ix, row) in rest.iter().enumerate() {
            if ix == 0 || rest[ix - 1].harness != row.harness {
                groups.push((Group::Harness(row.harness), first.len() + ix));
            }
        }
        (first.into_iter().chain(rest).collect(), groups)
    }

    fn query(&self, cx: &App) -> String {
        self.search.read(cx).value().trim().to_lowercase()
    }

    // The search matches the label, the ID and the harness's name.
    fn shown(&self, cx: &App) -> Vec<Row> {
        let query = self.query(cx);
        let (rows, _) = self.rows(cx);
        let Some(props) = &self.props else {
            return rows;
        };
        if query.is_empty() {
            return rows;
        }
        rows.into_iter()
            .filter(|row| {
                let harness = &props.harnesses[row.harness].name;
                format!("{} {} {harness}", row.model.label, row.model.id)
                    .to_lowercase()
                    .contains(&query)
            })
            .collect()
    }

    fn selected(&self, rows: &[Row]) -> Option<usize> {
        let props = self.props.as_ref()?;
        rows.iter().position(|row| {
            props.harnesses[row.harness].id == props.harness.id && row.model.id == props.model.id
        })
    }

    fn change(&self, config: RunConfig, window: &mut Window, cx: &mut App) {
        let Some(props) = &self.props else {
            return;
        };
        let config = props.harness.fit(&config);
        if config != props.config
            && let Some(on_change) = &props.on_change
        {
            on_change(&config, window, cx);
        }
    }

    // Keeps the effort and fast mode where the new model takes them.
    fn pick(&mut self, row: &Row, window: &mut Window, cx: &mut Context<Self>) {
        let Some(props) = self.props.clone() else {
            return;
        };
        if props.model_only {
            self.set_open(false, cx);
        }
        let harness = &props.harnesses[row.harness];
        let switching = harness.id != props.harness.id;
        if !switching && row.model.id == props.model.id {
            return;
        }
        self.side = None;
        let config = RunConfig {
            model: Some(row.model.id.clone()),
            ..props.config.clone()
        };
        match (switching, &props.on_switch) {
            (true, Some(on_switch)) => on_switch(&harness.id, &harness.fit(&config), window, cx),
            (true, None) => {}
            (false, _) => self.change(config, window, cx),
        }
        cx.notify();
    }

    fn toggle_star(&mut self, id: &str, cx: &mut Context<Self>) {
        let id = id.to_owned();
        cx.update_settings(move |settings| {
            let starred = &mut settings.starred_models;
            match starred.iter().position(|s| *s == id) {
                Some(ix) => _ = starred.remove(ix),
                None => starred.push(id),
            }
        });
        cx.notify();
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        let len = self.shown(cx).len();
        if len == 0 {
            return;
        }
        let next = (self.active as isize + delta).clamp(0, len as isize - 1) as usize;
        self.active = next;
        self.scroll.scroll_to_item(next);
        cx.notify();
    }

    fn select_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        self.step(1, cx);
    }

    fn select_prev(&mut self, _: &SelectPrev, _: &mut Window, cx: &mut Context<Self>) {
        self.step(-1, cx);
    }

    fn page_down(&mut self, _: &PageDown, _: &mut Window, cx: &mut Context<Self>) {
        self.step(VISIBLE_ROWS as isize, cx);
    }

    fn page_up(&mut self, _: &PageUp, _: &mut Window, cx: &mut Context<Self>) {
        self.step(-(VISIBLE_ROWS as isize), cx);
    }

    fn hover(&mut self, ix: usize, cx: &mut Context<Self>) {
        if self.active != ix {
            self.active = ix;
            cx.notify();
        }
    }

    fn toggle_side(&mut self, side: SideCard, cx: &mut Context<Self>) {
        self.side = (self.side != Some(side)).then_some(side);
        cx.notify();
    }

    fn card(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(props) = self.props.clone() else {
            return div().into_any_element();
        };
        if std::mem::take(&mut self.focus_search) {
            window.focus(&self.search.focus_handle(cx), cx);
        }
        let colors = cx.theme().colors.clone();
        let searching = !self.query(cx).is_empty();
        let (_, groups) = self.rows(cx);
        let shown = self.shown(cx);
        self.active = self.active.min(shown.len().saturating_sub(1));
        let selected = self.selected(&shown);

        // Searching flattens the list, so the tabs step aside; one group has nothing to jump
        // between.
        let tabs = (!searching && groups.len() > 1).then(|| {
            let viewed = (groups.iter().rev())
                .find(|(_, start)| *start <= self.active)
                .map(|(group, _)| *group);
            div()
                .flex()
                .items_center()
                .gap(px(2.))
                .px(PAD)
                .children(groups.iter().map(|&(group, start)| {
                    let lit = viewed == Some(group);
                    let (icon, label): (AnyElement, SharedString) = match group {
                        Group::Starred => (
                            Icon::new(IconName::StarFilled)
                                .icon_size(IconSize::Small)
                                .into_any_element(),
                            "Starred".into(),
                        ),
                        Group::Harness(ix) => (
                            harness_mark(&props.harnesses[ix].id).into_any_element(),
                            props.harnesses[ix].name.clone().into(),
                        ),
                    };
                    let hover = colors.hover;
                    div()
                        .id(match group {
                            Group::Starred => ElementId::Name("model-tab-starred".into()),
                            Group::Harness(ix) => ("model-tab-harness", ix).into(),
                        })
                        .size(ROW)
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(6.))
                        .cursor_pointer()
                        .map(|this| match lit {
                            true => this.bg(colors.hover).text_color(colors.text),
                            false => this
                                .text_color(colors.muted)
                                .opacity(0.6)
                                .hover(move |style| style.bg(hover.opacity(0.6)).opacity(1.)),
                        })
                        .child(icon)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.scroll
                                .set_offset(point(px(0.), px(-(start as f32) * PITCH)));
                            this.active = start;
                            cx.notify();
                        }))
                        .with_tooltip(Tooltip::new(label).side(Side::Top))
                }))
        });

        let search = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(12.))
            .border_b_1()
            .border_color(colors.border.opacity(0.8))
            .child(
                Icon::new(IconName::Search)
                    .icon_size(IconSize::Small)
                    .text_color(colors.muted),
            )
            .child(div().flex_1().min_w_0().child(self.search.clone()));

        let rows: Vec<AnyElement> = (shown.iter().enumerate())
            .map(|(ix, row)| self.row(ix, row, Some(ix) == selected, &props, cx))
            .collect();
        let list = if rows.is_empty() {
            div()
                .py(px(12.))
                .flex()
                .justify_center()
                .text_size(TEXT)
                .text_color(colors.muted)
                .child("No models match")
                .into_any_element()
        } else {
            div()
                .id("model-list")
                .max_h(px(VISIBLE_ROWS as f32 * PITCH))
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .flex()
                .flex_col()
                .gap(ROW_GAP)
                .px(PAD)
                .children(rows)
                .into_any_element()
        };

        // Fast mode and effort belong to the picked model, not the highlighted one.
        let model = &props.model;
        let effort = props.config.effort.filter(|_| !model.efforts.is_empty());
        let footer = (!props.model_only && (model.fast_mode || effort.is_some())).then(|| {
            div()
                .flex()
                .flex_col()
                .gap(ROW_GAP)
                .px(PAD)
                .pt(PAD)
                .border_t_1()
                .border_color(colors.border.opacity(0.8))
                .when(model.fast_mode, |this| {
                    let value = if props.config.fast_mode { "On" } else { "Off" };
                    this.child(self.footer_row(SideCard::Fast, "Fast mode", value, cx))
                })
                .children(effort.map(|effort| {
                    self.footer_row(SideCard::Effort, "Reasoning", effort_label(effort), cx)
                }))
        });

        let side = self.side.and_then(|side| self.side_card(side, &props, cx));

        let state = cx.entity();
        let search_focus = self.search.focus_handle(cx);
        div()
            .key_context(CONTEXT)
            // The popover's panel takes focus on a press inside it; the keys belong to the search.
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                window.focus(&search_focus, cx);
                window.prevent_default();
            })
            .on_action(cx.listener(Self::select_next))
            .on_action(cx.listener(Self::select_prev))
            .on_action(cx.listener(Self::page_down))
            .on_action(cx.listener(Self::page_up))
            .w(WIDTH)
            .flex()
            .flex_col()
            .gap(PAD)
            .py(PAD)
            .children(tabs)
            .child(search)
            .child(list)
            .children(footer)
            .children(side)
            .on_mouse_down_out(move |event: &MouseDownEvent, _, cx| {
                let inside = |anchor: &Anchor| {
                    (anchor.bounds()).is_some_and(|bounds| bounds.contains(&event.position))
                };
                let this = state.read(cx);
                // The trigger toggles on its own click.
                if inside(&this.trigger) || (this.side.is_some() && inside(&this.side_card)) {
                    return;
                }
                state.update(cx, |state, cx| state.set_open(false, cx));
            })
            .into_any_element()
    }

    fn row(
        &self,
        ix: usize,
        row: &Row,
        selected: bool,
        props: &Props,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().colors.clone();
        let active = ix == self.active;
        let model = row.model.clone();
        let id = model.id.clone();
        let picked = row.clone();
        let star_color = if row.starred {
            colors.text
        } else {
            colors.muted
        };
        div()
            .id(("model-row", ix))
            .flex_none()
            .h(ROW)
            .flex()
            .items_center()
            .gap(px(8.))
            .pl(px(8.))
            .pr(px(2.))
            .rounded(px(6.))
            .text_size(TEXT)
            .text_color(colors.text)
            .whitespace_nowrap()
            .cursor_pointer()
            // The picked model is filled; the one under the pointer or the arrow keys, lighter.
            .map(|this| match (selected, active) {
                (true, _) => this.bg(colors.hover),
                (false, true) => this.bg(colors.hover.opacity(0.5)),
                _ => this,
            })
            .child(harness_mark(&props.harnesses[row.harness].id))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .line_height(ROW)
                    .gap(px(6.))
                    .overflow_hidden()
                    .child(div().flex_none().child(model.label.clone()))
                    // The row under the pointer or the arrow keys says what it is.
                    .children(
                        model
                            .description
                            .clone()
                            .filter(|_| active)
                            .map(|description| {
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(11.))
                                    .text_color(colors.muted)
                                    .child(description)
                            }),
                    ),
            )
            .child(
                div()
                    .id(("model-star", ix))
                    .flex_none()
                    .size(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    // Quiet until the row is hovered or the model is starred.
                    .when(!row.starred && !active, |this| this.opacity(0.))
                    .child(
                        Icon::new(if row.starred {
                            IconName::StarFilled
                        } else {
                            IconName::Star
                        })
                        .icon_size(IconSize::Small)
                        .text_color(star_color),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.toggle_star(&id, cx);
                    })),
            )
            .on_mouse_move(cx.listener(move |this, _, _, cx| this.hover(ix, cx)))
            .on_click(cx.listener(move |this, _, window, cx| this.pick(&picked, window, cx)))
            .into_any_element()
    }

    fn footer_row(
        &self,
        side: SideCard,
        label: &'static str,
        value: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().colors.clone();
        let expanded = self.side == Some(side);
        let hover = colors.hover;
        let anchor = match side {
            SideCard::Fast => &self.fast_row,
            SideCard::Effort => &self.effort_row,
        };
        div()
            .id(match side {
                SideCard::Fast => "model-fast-mode",
                SideCard::Effort => "model-effort",
            })
            .h(ROW)
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(8.))
            .rounded(px(6.))
            .text_size(TEXT)
            .text_color(colors.text)
            .cursor_pointer()
            .when(expanded, |this| this.bg(hover))
            .hover(move |style| style.bg(hover))
            .child(label)
            .child(div().ml_auto().text_color(colors.muted).child(value))
            .child(
                Icon::new(IconName::ChevronRight)
                    .icon_size(IconSize::XSmall)
                    .text_color(colors.muted),
            )
            .child(anchor.probe())
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_side(side, cx)))
            .into_any_element()
    }

    // Beside the card, level with the row that opened it.
    fn side_card(
        &self,
        side: SideCard,
        props: &Props,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let colors = cx.theme().colors.clone();
        let (row, label, options): (_, _, Vec<(&'static str, RunConfig, bool)>) = match side {
            SideCard::Fast => {
                let with = |fast_mode| RunConfig {
                    fast_mode,
                    ..props.config.clone()
                };
                let on = props.config.fast_mode;
                (
                    &self.fast_row,
                    "Fast mode",
                    vec![("On", with(true), on), ("Off", with(false), !on)],
                )
            }
            // Highest first, so the list reads the way the effort grows.
            SideCard::Effort => (
                &self.effort_row,
                "Reasoning effort",
                (props.model.efforts.iter().rev())
                    .map(|&effort| {
                        let config = RunConfig {
                            effort: Some(effort),
                            ..props.config.clone()
                        };
                        (
                            effort_label(effort),
                            config,
                            props.config.effort == Some(effort),
                        )
                    })
                    .collect(),
            ),
        };
        let target = row.bounds()?.dilate(INSET);
        let hover = colors.hover;
        let card = div()
            .id(label)
            .occlude()
            .w(SIDE_WIDTH)
            .flex()
            .flex_col()
            .p(PAD)
            .gap(ROW_GAP)
            .bg(colors.raised)
            .border_1()
            .border_color(colors.border)
            .rounded(px(8.))
            .shadow_lg()
            .children(
                options
                    .into_iter()
                    .enumerate()
                    .map(|(ix, (label, config, checked))| {
                        div()
                            .id(("side-option", ix))
                            .h(ROW)
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .px(px(8.))
                            .rounded(px(6.))
                            .text_size(TEXT)
                            .text_color(colors.text)
                            .cursor_pointer()
                            .hover(move |style| style.bg(hover))
                            .child(div().flex_1().child(label))
                            .when(checked, |this| {
                                this.child(Icon::new(IconName::Check).icon_size(IconSize::Small))
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.side = None;
                                this.change(config.clone(), window, cx);
                                cx.notify();
                            }))
                    }),
            )
            .child(self.side_card.probe())
            .with_animation(
                label,
                Animation::new(Duration::from_millis(150)).with_easing(ease_out_quint()),
                |card, delta| card.opacity(delta),
            );
        let placement = Placement::new(target, card)
            .side(Side::Left)
            .align(Align::End)
            .offset(px(6.));
        Some(deferred(placement).with_priority(2).into_any_element())
    }
}

fn chip(props: &Props, radius: Pixels, anchor: Anchor, cx: &App) -> impl IntoElement {
    let colors = &cx.theme().colors;
    let (hover, text) = (colors.hover, colors.text);
    let bolt = move |icon: Icon| icon.icon_size(IconSize::Small).text_color(text);
    div()
        .id("model-picker-trigger")
        .group("model-picker-trigger")
        .flex_none()
        .h(CHIP)
        .px(px(8.))
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded(radius)
        .text_size(TEXT)
        .text_color(colors.muted)
        .whitespace_nowrap()
        .cursor_pointer()
        .hover(move |style| style.bg(hover).text_color(text))
        .child(mark(props, bolt))
        .child(
            div()
                .flex()
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(text)
                        .child(model_word(props)),
                )
                .child(effort_word(props)),
        )
        .child(
            Icon::new(IconName::ChevronDown)
                .icon_size(IconSize::XSmall)
                .text_color(colors.muted)
                .group_hover("model-picker-trigger", move |style| style.text_color(text)),
        )
        .child(anchor.probe())
}

fn slim_chip(
    props: &Props,
    radius: Pixels,
    open: bool,
    anchor: Anchor,
    cx: &App,
) -> impl IntoElement {
    let colors = &cx.theme().colors;
    let (hover, text) = (colors.hover, colors.text);
    let color = if open { text } else { colors.muted };
    let group = "model-picker-trigger";
    let quiet = move |icon: Icon| {
        icon.icon_size(IconSize::Small)
            .text_color(color)
            .group_hover(group, move |style| style.text_color(text))
    };
    div()
        .id("model-picker-trigger")
        .group(group)
        .flex_none()
        .h(CHIP)
        .px(px(8.))
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded(radius)
        .text_size(TEXT)
        .text_color(color)
        .whitespace_nowrap()
        .cursor_pointer()
        .when(open, |this| this.bg(hover))
        .hover(move |style| style.bg(hover).text_color(text))
        .child(mark(props, quiet))
        .child(
            div()
                .flex()
                .child(model_word(props))
                .child(effort_word(props)),
        )
        .child(anchor.probe())
}

// The harness's mark, which keeps its brand color, or a bolt in fast mode.
fn mark(props: &Props, bolt: impl Fn(Icon) -> Icon + 'static) -> impl IntoElement {
    let fast = props.config.fast_mode && !props.model_only;
    let harness = (!fast).then(|| props.harness.id.clone());
    IconSwap::new("model-picker-mark", harness, move |harness| match harness {
        Some(id) => harness_mark(id),
        None => bolt(Icon::new(IconName::Bolt)),
    })
}

// Rolls the way the models are listed.
fn model_word(props: &Props) -> Roll {
    let rank = (props.harnesses.iter())
        .flat_map(|harness| (harness.models.iter()).map(move |model| (&harness.id, &model.id)))
        .position(|listed| listed == (&props.harness.id, &props.model.id));
    Roll::new(
        "model-picker-model",
        props.model.label.clone(),
        rank.unwrap_or(0),
    )
}

// Drawn without an effort too, so the last one can roll away.
fn effort_word(props: &Props) -> Roll {
    let effort =
        (props.config.effort).filter(|_| !props.model_only && !props.model.efforts.is_empty());
    Roll::new(
        "model-picker-effort",
        effort.map_or("", effort_label),
        effort.map_or(0, |effort| effort as usize + 1),
    )
    .lead(px(6.))
}

pub fn harness_mark(id: &HarnessId) -> Icon {
    harness_icon(id.as_str())
        .unwrap_or_else(|| Icon::new(IconName::ChatRound).icon_size(IconSize::Small))
}

pub fn effort_label(effort: Effort) -> &'static str {
    match effort {
        Effort::Low => "Low",
        Effort::Medium => "Medium",
        Effort::High => "High",
        Effort::XHigh => "Extra high",
        Effort::Max => "Max",
        Effort::Unknown => "Unknown",
    }
}
