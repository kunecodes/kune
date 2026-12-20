mod rows;

use std::{
    ops::Range,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use client::{Branches, Client, ClientError, ConnectionStatus, GitWatch, Hosts, ProjectRef};
use gpui::{
    Animation, AnimationExt, AnyElement, App, AppContext, Bounds, Context, Div, ElementId, Entity,
    Focusable, Hsla, InteractiveElement, IntoElement, KeyBinding, MouseButton, MouseDownEvent,
    ParentElement, Pixels, RenderOnce, ScrollStrategy, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Subscription, Task, UniformListScrollHandle, Window,
    actions, deferred, div, ease_out_quint, prelude::FluentBuilder, px, uniform_list,
};
use project_icon::ProjectIcon;
use protocol::{DeviceId, ErrorCode, FileRoot, GitHead, Project, Timestamp, WorktreeBase};
use theme::ActiveTheme;
use ui::{
    Align, Anchor, Color, Icon, IconName, IconSize, InputSize, Placement, Popover, Presence,
    Scrollbar, Side, Spinner, Text, TextInput, TextInputEvent, TextSize, Tooltip, TooltipExt,
    inert, relative_time, slide,
};

use crate::rows::{BranchRow, base_name, base_rows, branch_rows, matches};

actions!(
    project_picker,
    [SelectNext, SelectPrev, PageDown, PageUp, NextPlace, Back]
);

const CONTEXT: &str = "ProjectPicker";
const FIND_BRANCH: &str = "Find or create a branch";

const OFFSET: Pixels = px(8.);
const CHIP: Pixels = px(28.);
const TEXT: Pixels = px(13.);
const PAD: Pixels = px(6.);
const PLACE: Pixels = px(32.);
const ROW: Pixels = px(32.);
const BRANCH_ROWS: usize = 6;
// The least of them in a short window.
const MIN_BRANCH_ROWS: usize = 2;
const WIDTH: Pixels = px(300.);
const SIDE_ROWS: usize = 8;
const SIDE_WIDTH: Pixels = px(220.);
const SLOT: Pixels = px(30.);
// Resting on a row this long opens its choices; passing over it doesn't.
const HOVER_DELAY: Duration = Duration::from_millis(160);
// A click this soon after that was meant to open them, not to close them again.
const CLICK_GRACE: Duration = Duration::from_millis(400);
const FADE: Duration = Duration::from_millis(160);
// The side card going from one row to the other.
const MOVE: Duration = Duration::from_millis(200);
// What the line leaves free around an icon.
const GAP: Pixels = px(22.);
const NAME_WIDTH: Pixels = px(180.);
// About what fits in a row; a longer name shows whole in a tooltip.
const LONG_NAME: usize = 28;

pub fn init(cx: &mut App) {
    let context = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("down", SelectNext, context),
        KeyBinding::new("up", SelectPrev, context),
        KeyBinding::new("pagedown", PageDown, context),
        KeyBinding::new("pageup", PageUp, context),
        // As deep as the input's own `tab`.
        KeyBinding::new("tab", NextPlace, Some("ProjectPicker > TextInput")),
        KeyBinding::new("escape", Back, context),
    ]);
}

type OnPick = Rc<dyn Fn(ProjectRef, &mut Window, &mut App)>;
type OnSwitched = Rc<dyn Fn(&mut App)>;
type OnToggle = Rc<dyn Fn(&mut App)>;
type OnBase = Rc<dyn Fn(String, &mut App)>;

#[derive(IntoElement)]
pub struct ProjectPicker {
    id: ElementId,
    client: Client,
    root: FileRoot,
    worktree: Option<WorktreeBase>,
    on_pick: Option<OnPick>,
    on_switched: Option<OnSwitched>,
    on_toggle: Option<OnToggle>,
    on_base: Option<OnBase>,
}

impl ProjectPicker {
    pub fn new(id: impl Into<ElementId>, client: Client, root: FileRoot) -> Self {
        Self {
            id: id.into(),
            client,
            root,
            worktree: None,
            on_pick: None,
            on_switched: None,
            on_toggle: None,
            on_base: None,
        }
    }

    pub fn on_pick(
        mut self,
        handler: impl Fn(ProjectRef, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_pick = Some(Rc::new(handler));
        self
    }

    // A draft that gets a worktree, and what that starts from. For a folder none can be made of,
    // it shows the folder itself.
    pub fn worktree(mut self, base: Option<WorktreeBase>) -> Self {
        self.worktree = base;
        self
    }

    pub fn on_toggle_worktree(mut self, handler: impl Fn(&mut App) + 'static) -> Self {
        self.on_toggle = Some(Rc::new(handler));
        self
    }

    pub fn on_base(mut self, handler: impl Fn(String, &mut App) + 'static) -> Self {
        self.on_base = Some(Rc::new(handler));
        self
    }

    pub fn on_switched(mut self, handler: impl Fn(&mut App) + 'static) -> Self {
        self.on_switched = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for ProjectPicker {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let store = self.client.host_store();
        let Some(project) = store.read(cx).project(self.root.project_id).cloned() else {
            return div().into_any_element();
        };
        let key = ElementId::NamedChild(Arc::new(self.id.clone()), "project-picker".into());
        let state = window.use_keyed_state(key, cx, State::new);
        let props = Rc::new(Props {
            client: self.client,
            root: self.root,
            project,
            worktree: self.worktree,
            on_pick: self.on_pick,
            on_switched: self.on_switched,
            on_toggle: self.on_toggle,
            on_base: self.on_base,
        });
        let (open, shown, anchor) = state.update(cx, |state, cx| {
            state.sync(props.clone(), cx);
            let head = state.head(cx);
            let shown = Shown {
                worktree: state.worktree(cx).is_some(),
                branch: match state.worktree(cx) {
                    Some(_) => state.base(cx),
                    None => head.as_ref().and_then(head_name),
                },
            };
            state.fresh.note(&props, &shown);
            (state.open, shown, state.trigger.clone())
        });
        let chip = state.update(cx, |state, cx| {
            let enabled = state.enabled(window, cx);
            chip(&props, shown, open, enabled, &state.fresh, anchor, cx)
        });
        if props.on_pick.is_none() {
            return chip;
        }
        let content = state.clone();
        Popover::new(self.id)
            .side(Side::Top)
            .align(Align::Start)
            .offset(OFFSET)
            .shrink(true)
            .open(open)
            .dismiss_on_outside_click(false)
            .on_open_change(move |open, _, cx| {
                state.update(cx, |state, cx| state.set_open(open, cx));
            })
            .trigger(chip)
            .content(move |window, cx| content.update(cx, |state, cx| state.card(window, cx)))
            .into_any_element()
    }
}

struct Props {
    client: Client,
    root: FileRoot,
    project: Project,
    worktree: Option<WorktreeBase>,
    on_pick: Option<OnPick>,
    on_switched: Option<OnSwitched>,
    on_toggle: Option<OnToggle>,
    on_base: Option<OnBase>,
}

impl Props {
    fn target(&self) -> (DeviceId, FileRoot) {
        (self.client.host_id(), self.root)
    }

    fn project_ref(&self) -> ProjectRef {
        self.client.project_ref(self.project.id)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Place {
    Device,
    Project,
}

struct List {
    active: usize,
    scroll: UniformListScrollHandle,
}

impl List {
    fn new() -> Self {
        Self {
            active: 0,
            scroll: UniformListScrollHandle::new(),
        }
    }

    fn go_to(&mut self, ix: usize) {
        self.active = ix;
        self.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
    }
}

// Counts how often a name has changed, so a new one fades in but the first doesn't.
struct Fresh<T> {
    last: Option<T>,
    times: usize,
}

impl<T> Default for Fresh<T> {
    fn default() -> Self {
        Self {
            last: None,
            times: 0,
        }
    }
}

impl<T: PartialEq> Fresh<T> {
    fn note(&mut self, value: T) {
        if self.last.as_ref().is_some_and(|last| *last != value) {
            self.times += 1;
        }
        self.last = Some(value);
    }
}

// What the chip says besides the project.
struct Shown {
    worktree: bool,
    // For a new worktree, the one it starts from.
    branch: Option<String>,
}

#[derive(Default)]
struct Names {
    device: Fresh<DeviceId>,
    project: Fresh<ProjectRef>,
    branch: Fresh<Option<String>>,
    worktree: Fresh<bool>,
}

impl Names {
    fn note(&mut self, props: &Props, shown: &Shown) {
        self.device.note(props.client.host_id());
        self.project.note(props.project_ref());
        self.branch.note(shown.branch.clone());
        self.worktree.note(shown.worktree);
    }
}

enum Found {
    Loading,
    Ready(Branches),
    Failed(SharedString),
}

struct State {
    props: Option<Rc<Props>>,
    open: bool,
    trigger: Anchor,
    // The place whose choices show beside the card. While they do, the keys are theirs.
    side: Option<Place>,
    side_card: Anchor,
    // Still drawn while it fades out.
    side_last: Option<Place>,
    side_shown: Presence,
    // From the device's row to the project's.
    side_at: Presence,
    enabled: Option<Presence>,
    fresh: Names,
    // How often a branch list came where there was none.
    arrived: usize,
    hover: Option<(Place, Task<()>)>,
    hover_opened: Option<Instant>,
    device_row: Anchor,
    project_row: Anchor,
    devices: List,
    projects: List,
    branches: List,
    project_search: Entity<TextInput>,
    branch_search: Entity<TextInput>,
    git: Option<(Entity<GitWatch>, Subscription)>,
    found: Found,
    load: Option<Task<()>>,
    switching: Option<(BranchRow, Task<()>)>,
    error: Option<SharedString>,
    // The search takes focus once the card is drawn, after the popover has focused its panel.
    focus_search: bool,
    _searches: [Subscription; 2],
}

impl State {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut search = |placeholder| {
            cx.new(|cx| {
                TextInput::new(window, cx)
                    .size(InputSize::Medium)
                    .padding_x(px(0.))
                    .bordered(false)
                    .filled(false)
                    .placeholder(placeholder)
            })
        };
        let project_search = search("Find a project");
        let branch_search = search(FIND_BRANCH);
        let _searches = [
            cx.subscribe_in(
                &project_search,
                window,
                |this, _, event, window, cx| match event {
                    TextInputEvent::Changed => {
                        this.projects.go_to(0);
                        cx.notify();
                    }
                    TextInputEvent::Submitted => this.confirm(window, cx),
                    _ => {}
                },
            ),
            cx.subscribe_in(
                &branch_search,
                window,
                |this, _, event, window, cx| match event {
                    TextInputEvent::Changed => {
                        this.side = None;
                        this.branches.go_to(0);
                        cx.notify();
                    }
                    TextInputEvent::Submitted => this.confirm(window, cx),
                    _ => {}
                },
            ),
        ];
        Self {
            props: None,
            open: false,
            trigger: Anchor::new(),
            side: None,
            side_card: Anchor::new(),
            side_last: None,
            side_shown: Presence::default(),
            side_at: Presence::with_timing(MOVE, MOVE, |t| ease_out_quint()(t)),
            enabled: None,
            fresh: Names::default(),
            arrived: 0,
            hover: None,
            hover_opened: None,
            device_row: Anchor::new(),
            project_row: Anchor::new(),
            devices: List::new(),
            projects: List::new(),
            branches: List::new(),
            project_search,
            branch_search,
            git: None,
            found: Found::Loading,
            load: None,
            switching: None,
            error: None,
            focus_search: false,
            _searches,
        }
    }

    fn sync(&mut self, props: Rc<Props>, cx: &mut Context<Self>) {
        let moved = self.props.as_ref().map(|props| props.target()) != Some(props.target());
        let was = self.props.as_ref().is_some_and(|p| p.worktree.is_some());
        if was != props.worktree.is_some() {
            let placeholder = match was {
                true => FIND_BRANCH,
                false => "Start from a branch",
            };
            (self.branch_search).update(cx, |search, cx| search.set_placeholder(placeholder, cx));
            self.reset_branches(cx);
            self.error = None;
        }
        self.props = Some(props.clone());
        if props.on_pick.is_none() {
            self.open = false;
        }
        if !moved {
            return;
        }
        let watch = props.client.watch_git(props.root, cx);
        let follow = cx.observe(&watch, |this, _, cx| {
            if this.open {
                this.load(cx);
            }
            cx.notify();
        });
        self.git = Some((watch, follow));
        self.found = Found::Loading;
        self.load = None;
        self.switching = None;
        self.error = None;
        if self.open {
            self.load(cx);
        }
    }

    fn head(&self, cx: &App) -> Option<GitHead> {
        self.git.as_ref()?.0.read(cx).head().cloned()
    }

    // Why no worktree can be made; `None` too while that isn't known yet.
    fn no_worktree(&self, cx: &App) -> Option<&'static str> {
        let git = self.git.as_ref()?.0.read(cx);
        if git.has_commit() != Some(false) {
            return None;
        }
        Some(match git.head() {
            Some(_) => "A worktree needs a commit to start from",
            None => "Worktrees need a Git repository",
        })
    }

    fn worktree(&self, cx: &App) -> Option<&WorktreeBase> {
        let base = self.props.as_ref()?.worktree.as_ref()?;
        (self.no_worktree(cx).is_none()).then_some(base)
    }

    // The branch the new worktree starts from, once that's known.
    fn base(&self, cx: &App) -> Option<String> {
        let head = self.git.as_ref()?.0.read(cx).head();
        let default = match &self.found {
            Found::Ready(found) => found.default.as_deref(),
            _ => None,
        };
        let head = head.and_then(head_name);
        base_name(self.worktree(cx)?, head.as_deref(), default).map(str::to_owned)
    }

    // How far the chip is from being disabled; it starts where it is.
    fn enabled(&mut self, window: &mut Window, cx: &App) -> f32 {
        let enabled = (self.props.as_ref()).is_some_and(|props| props.on_pick.is_some());
        self.enabled
            .get_or_insert_with(|| {
                let mut presence = Presence::default();
                presence.snap(enabled);
                presence
            })
            .step(enabled, window, cx)
    }

    fn set_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if open && !self.open {
            self.side_last = None;
            self.side_shown.snap(false);
            self.reset_branches(cx);
            self.error = None;
            self.focus_search = true;
            self.load(cx);
        }
        self.side = None;
        self.hover = None;
        self.open = open;
        cx.notify();
    }

    // Why a place can't be changed.
    fn locked(&self, place: Place, cx: &App) -> Option<&'static str> {
        match place {
            Place::Device if devices(cx).len() < 2 => {
                Some("Connect other devices in Settings, under Devices")
            }
            Place::Project if self.project_count(cx) < 2 => Some("Add projects from the sidebar"),
            _ => None,
        }
    }

    fn hover(&mut self, place: Place, hovered: bool, cx: &mut Context<Self>) {
        if !hovered {
            // The next row may have been entered before this one is left.
            self.hover.take_if(|(over, _)| *over == place);
            return;
        }
        self.hover = (self.side != Some(place)).then(|| {
            let open = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(HOVER_DELAY).await;
                this.update(cx, |this, cx| {
                    this.show_side(Some(place), cx);
                    this.hover_opened = Some(cx.background_executor().now());
                })
                .ok();
            });
            (place, open)
        });
    }

    fn click_place(&mut self, place: Place, cx: &mut Context<Self>) {
        self.hover = None;
        let now = cx.background_executor().now();
        let just_opened =
            (self.hover_opened.take()).is_some_and(|at| now.duration_since(at) < CLICK_GRACE);
        let close = self.side == Some(place) && !just_opened;
        self.show_side((!close).then_some(place), cx);
    }

    fn reset_branches(&mut self, cx: &mut Context<Self>) {
        (self.branch_search).update(cx, |search, cx| search.set_text("", cx));
        self.branches.go_to(0);
    }

    // Starts on the row of what's picked.
    fn show_side(&mut self, side: Option<Place>, cx: &mut Context<Self>) {
        let Some(props) = self.props.clone() else {
            return;
        };
        self.side = side.filter(|place| self.locked(*place, cx).is_none());
        self.focus_search = true;
        match self.side {
            Some(Place::Device) => {
                let current = (devices(cx).iter())
                    .position(|client| client.host_id() == props.client.host_id());
                self.devices.go_to(current.unwrap_or(0));
            }
            Some(Place::Project) => {
                (self.project_search).update(cx, |search, cx| search.set_text("", cx));
                let current = (self.shown_projects(cx).iter())
                    .position(|project| project.id == props.project.id);
                self.projects.go_to(current.unwrap_or(0));
            }
            None => {}
        }
        cx.notify();
    }

    // What's listed stays until the answer comes.
    fn load(&mut self, cx: &mut Context<Self>) {
        let Some(props) = &self.props else {
            return;
        };
        let request = props.client.list_branches(props.root, cx);
        self.load = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |this, cx| {
                if matches!(this.found, Found::Loading) {
                    this.arrived += 1;
                }
                this.found = match result {
                    Ok(branches) => Found::Ready(branches),
                    Err(error) => Found::Failed(message(error)),
                };
                cx.notify();
            })
            .ok();
        }));
    }

    fn project_count(&self, cx: &App) -> usize {
        (self.props.as_ref()).map_or(0, |props| project_count(&props.client, cx))
    }

    fn shown_projects(&self, cx: &App) -> Vec<Project> {
        let Some(props) = &self.props else {
            return Vec::new();
        };
        let query = self.project_search.read(cx).value().trim().to_owned();
        (props.client.host_store().read(cx).projects().iter())
            .filter(|project| matches(&project.name, &query))
            .cloned()
            .collect()
    }

    fn shown_branches(&self, cx: &App) -> Vec<BranchRow> {
        match &self.found {
            Found::Ready(found) => {
                let query = self.branch_search.read(cx).value().trim();
                match self.worktree(cx) {
                    Some(_) => base_rows(found, self.base(cx).as_deref(), query),
                    None => branch_rows(found, query),
                }
            }
            _ => Vec::new(),
        }
    }

    // The project of the same name there, or else its first.
    fn pick_device(&mut self, client: &Client, window: &mut Window, cx: &mut Context<Self>) {
        let Some(props) = self
            .props
            .clone()
            .filter(|_| unusable(client, cx).is_none())
        else {
            return;
        };
        if client.host_id() == props.client.host_id() {
            return self.show_side(None, cx);
        }
        let store = client.host_store();
        let projects = store.read(cx).projects();
        let project = (projects.iter())
            .find(|project| project.name == props.project.name)
            .or(projects.first())
            .map(|project| client.project_ref(project.id));
        if let Some(project) = project {
            self.pick_project(project, window, cx);
        }
    }

    // The card stays open, for a branch to be picked next.
    fn pick_project(&mut self, project: ProjectRef, window: &mut Window, cx: &mut Context<Self>) {
        let Some(props) = self.props.clone() else {
            return;
        };
        self.show_side(None, cx);
        if props.project_ref() != project
            && let Some(on_pick) = &props.on_pick
        {
            self.reset_branches(cx);
            on_pick(project, window, cx);
        }
    }

    fn pick_branch(&mut self, row: BranchRow, cx: &mut Context<Self>) {
        let Some(props) = self.props.clone().filter(|_| self.switching.is_none()) else {
            return;
        };
        if self.worktree(cx).is_some() {
            if let (BranchRow::Branch { branch, .. }, Some(on_base)) = (row, &props.on_base) {
                on_base(branch.name, cx);
            }
            return self.set_open(false, cx);
        }
        let (client, root) = (&props.client, props.root);
        let request = match &row {
            BranchRow::Branch { current: true, .. } => return self.set_open(false, cx),
            BranchRow::Branch { branch, .. } if branch.elsewhere => return,
            BranchRow::Branch { branch, .. } => {
                client.switch_branch(root, branch.name.clone(), branch.remote, cx)
            }
            BranchRow::Create(name) => client.create_branch(root, name.clone(), cx),
        };
        self.side = None;
        self.error = None;
        let task = cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |this, cx| {
                this.switching = None;
                match result {
                    Ok(()) => {
                        this.set_open(false, cx);
                        if let Some(on_switched) = &props.on_switched {
                            on_switched(cx);
                        }
                    }
                    Err(error) => {
                        this.error = Some(message(error));
                        this.load(cx);
                    }
                }
                cx.notify();
            })
            .ok();
        });
        self.switching = Some((row, task));
        cx.notify();
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.side {
            Some(Place::Device) => {
                if let Some(client) = devices(cx).get(self.devices.active) {
                    self.pick_device(client, window, cx);
                }
            }
            Some(Place::Project) => {
                let project = self.shown_projects(cx).get(self.projects.active).cloned();
                if let Some((project, props)) = project.zip(self.props.clone()) {
                    self.pick_project(props.client.project_ref(project.id), window, cx);
                }
            }
            None => {
                if let Some(row) = self.shown_branches(cx).get(self.branches.active).cloned() {
                    self.pick_branch(row, cx);
                }
            }
        }
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        let (list, count) = match self.side {
            Some(Place::Device) => (&mut self.devices, devices(cx).len()),
            Some(Place::Project) => {
                let count = self.shown_projects(cx).len();
                (&mut self.projects, count)
            }
            None => {
                let count = self.shown_branches(cx).len();
                (&mut self.branches, count)
            }
        };
        let Some(last) = count.checked_sub(1) else {
            return;
        };
        list.go_to((list.active as isize + delta).clamp(0, last as isize) as usize);
        cx.notify();
    }

    fn select_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        self.step(1, cx);
    }

    fn select_prev(&mut self, _: &SelectPrev, _: &mut Window, cx: &mut Context<Self>) {
        self.step(-1, cx);
    }

    fn page_down(&mut self, _: &PageDown, _: &mut Window, cx: &mut Context<Self>) {
        self.step(BRANCH_ROWS as isize, cx);
    }

    fn page_up(&mut self, _: &PageUp, _: &mut Window, cx: &mut Context<Self>) {
        self.step(-(BRANCH_ROWS as isize), cx);
    }

    fn next_place(&mut self, _: &NextPlace, _: &mut Window, cx: &mut Context<Self>) {
        let after = match self.side {
            None => &[Place::Device, Place::Project][..],
            Some(Place::Device) => &[Place::Project],
            Some(Place::Project) => &[],
        };
        let next = (after.iter()).find(|place| self.locked(**place, cx).is_none());
        self.show_side(next.copied(), cx);
    }

    // With nothing beside the card, the popover's own escape closes it.
    fn back(&mut self, _: &Back, _: &mut Window, cx: &mut Context<Self>) {
        match self.side {
            Some(_) => self.show_side(None, cx),
            None => cx.propagate(),
        }
    }

    // As many rows as fit between the chip and the top of the window.
    fn branch_room(&self) -> usize {
        const EDGE: Pixels = px(8.);
        // The most an error takes.
        const ERROR: Pixels = px(56.);
        let Some(trigger) = self.trigger.bounds() else {
            return BRANCH_ROWS;
        };
        let places = PLACE * 4. + PAD * 2. + px(2.);
        let error = self.error.as_ref().map_or(Pixels::ZERO, |_| ERROR);
        let room = trigger.top() - OFFSET - EDGE - places - error;
        ((room / ROW).max(0.) as usize).clamp(MIN_BRANCH_ROWS, BRANCH_ROWS)
    }

    fn search(&self, cx: &App) -> &Entity<TextInput> {
        match self.side {
            Some(Place::Project) if self.project_count(cx) > SIDE_ROWS => &self.project_search,
            _ => &self.branch_search,
        }
    }

    // Nothing in it moves or changes size, whatever is picked or searched for.
    fn card(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(props) = self.props.clone() else {
            return div().into_any_element();
        };
        let focus = self.search(cx).focus_handle(cx);
        if std::mem::take(&mut self.focus_search) {
            window.focus(&focus, cx);
        }
        let colors = cx.theme().colors.clone();
        let device_icon = match props.client.is_local() {
            true => IconName::Monitor,
            false => IconName::Devices,
        };
        let device = self.place_row(Place::Device, quiet(device_icon), &props, cx);
        let project_icon = ProjectIcon::new(props.project_ref()).into_any_element();
        let project = self.place_row(Place::Project, project_icon, &props, cx);
        let search = div()
            .flex()
            .items_center()
            .child(rail(true, false, quiet(IconName::GitBranch), colors.border))
            // The input draws its text 3px in.
            .child(
                (div().flex_1().min_w_0().pl(px(5.)).pr(px(8.))).child(self.branch_search.clone()),
            );
        let rows = self.branch_room();
        let branches = (div().flex_none().h(ROW * rows as f32)).child(self.branch_list(cx));
        // At the top, where the card grows without moving its rows.
        let error = self.error.clone().map(|error| {
            div()
                .px(px(14.))
                .py(px(8.))
                .border_b_1()
                .border_color(colors.border)
                .line_clamp(2)
                .child(Text::new(error).size(TextSize::Small).color(Color::Danger))
                .with_animation("project-picker-error", fade(), |this, shown| {
                    this.opacity(shown)
                })
        });
        let side = self.side_card(&props, window, cx);
        if self.side.is_some() && side.is_none() {
            // Its row hasn't been drawn yet to place it by.
            window.request_animation_frame();
        }

        let state = cx.entity();
        div()
            .debug_selector(|| "project-picker-card".into())
            .key_context(CONTEXT)
            .on_action(cx.listener(Self::select_next))
            .on_action(cx.listener(Self::select_prev))
            .on_action(cx.listener(Self::page_down))
            .on_action(cx.listener(Self::page_up))
            .on_action(cx.listener(Self::next_place))
            .on_action(cx.listener(Self::back))
            // The popover's panel takes focus on a press inside it; the keys belong to the search.
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                window.focus(&focus, cx);
                window.prevent_default();
            })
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
            .w(WIDTH)
            .flex()
            .flex_col()
            .children(error)
            .child(
                div()
                    .p(PAD)
                    .flex()
                    .flex_col()
                    .child(device)
                    .child(project)
                    .child(self.checkout_row(&props, cx))
                    .child(search)
                    .child(branches),
            )
            .children(side)
            .into_any_element()
    }

    fn place_row(
        &self,
        place: Place,
        icon: AnyElement,
        props: &Props,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().colors.clone();
        let (id, label, anchor) = match place {
            Place::Device => ("device", device_name(&props.client), &self.device_row),
            Place::Project => (
                "project",
                props.project.name.clone().into(),
                &self.project_row,
            ),
        };
        let times = match place {
            Place::Device => self.fresh.device.times,
            Place::Project => self.fresh.project.times,
        };
        let locked = self.locked(place, cx);
        let movable = locked.is_none();
        let open = self.side == Some(place);
        let hover = colors.hover;
        place_line(
            rail(place != Place::Device, true, icon, colors.border),
            fade_new(name(label), "project-picker-name", times),
            movable.then_some(IconName::ChevronRight),
        )
        .id(id)
        .debug_selector(move || format!("project-picker-place-{id}"))
        .text_color(if movable { colors.text } else { colors.muted })
        .child(anchor.probe())
        .when(open, |this| this.bg(hover))
        .when(movable, |this| {
            this.cursor_pointer()
                .hover(move |style| style.bg(hover))
                .on_hover(
                    cx.listener(move |this, hovered: &bool, _, cx| this.hover(place, *hovered, cx)),
                )
                .on_click(cx.listener(move |this, _, _, cx| this.click_place(place, cx)))
        })
        .when_some(locked, |this, why| {
            this.with_tooltip(Tooltip::new(why).side(Side::Right))
        })
        .into_any_element()
    }

    fn checkout_row(&self, props: &Props, cx: &App) -> AnyElement {
        let colors = &cx.theme().colors;
        let (icon, label) = match self.worktree(cx) {
            Some(_) => (IconName::Worktree, "New worktree"),
            None => (IconName::Folder, "Local checkout"),
        };
        let locked = self.no_worktree(cx);
        let on_toggle = props.on_toggle.clone().filter(|_| locked.is_none());
        let movable = on_toggle.is_some();
        let hover = colors.hover;
        place_line(
            rail(true, true, quiet(icon), colors.border),
            fade_new(
                name(label),
                "project-picker-checkout",
                self.fresh.worktree.times,
            ),
            movable.then_some(IconName::ChevronsUpDown),
        )
        .id("checkout")
        .debug_selector(|| "project-picker-place-checkout".into())
        .text_color(if movable { colors.text } else { colors.muted })
        .when_some(on_toggle, |this, on_toggle| {
            this.cursor_pointer()
                .hover(move |style| style.bg(hover))
                .on_click(move |_, _, cx| on_toggle(cx))
        })
        .when_some(locked, |this, why| {
            this.with_tooltip(Tooltip::new(why).side(Side::Right))
        })
        .into_any_element()
    }

    fn side_rows(&self, place: Place, cx: &App) -> (usize, bool) {
        let count = match place {
            Place::Device => devices(cx).len(),
            Place::Project => self.project_count(cx),
        };
        let search = place == Place::Project && count > SIDE_ROWS;
        (count.clamp(1, SIDE_ROWS), search)
    }

    // Beside the card, level with the row that opened it. One card for both: it moves from row to
    // row and takes the height of what it holds.
    fn side_card(
        &mut self,
        props: &Props,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if let Some(side) = self.side {
            if self.side_last.is_none() {
                self.side_at.snap(side == Place::Project);
            }
            self.side_last = Some(side);
        }
        let place = self.side_last?;
        let (device, project) = (self.device_row.bounds()?, self.project_row.bounds()?);
        let shown = self.side_shown.step(self.side.is_some(), window, cx);
        if self.side.is_none() && shown == 0. {
            self.side_last = None;
            return None;
        }
        let at = self.side_at.step(place == Place::Project, window, cx);
        let between = |device: Pixels, project: Pixels| device + (project - device) * at;
        let height = |place| {
            let (rows, search) = self.side_rows(place, cx);
            ROW * (rows + usize::from(search)) as f32
        };
        let height = between(height(Place::Device), height(Place::Project));
        let target = Bounds {
            origin: gpui::point(device.left(), between(device.top(), project.top())),
            size: device.size,
        }
        .dilate(PAD + px(1.));

        let colors = cx.theme().colors.clone();
        let (rows, search) = self.side_rows(place, cx);
        let (list, settled) = match place {
            Place::Device => (self.device_list(props, cx), 1. - at),
            Place::Project => (self.project_list(props, cx), at),
        };
        let search = search.then(|| {
            div()
                .flex_none()
                .h(ROW)
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(8.))
                .child(quiet(IconName::Search))
                .child((div().flex_1().min_w_0()).child(self.project_search.clone()))
        });
        let focus = self.search(cx).focus_handle(cx);
        let card = div()
            .id("project-picker-side")
            .debug_selector(|| "project-picker-side".into())
            .occlude()
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                window.focus(&focus, cx);
                window.prevent_default();
            })
            .w(SIDE_WIDTH)
            .flex()
            .flex_col()
            .p(PAD)
            .bg(colors.raised)
            .border_1()
            .border_color(colors.border)
            .rounded(px(8.))
            .shadow_lg()
            .opacity(shown)
            .child(
                div()
                    .h(height)
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .opacity(settled)
                    .children(search)
                    .child((div().flex_none().h(ROW * rows as f32)).child(list)),
            )
            .child(self.side_card.probe());
        let placement = Placement::new(target, card)
            .side(Side::Right)
            .align(Align::Start)
            .offset(px(6.));
        let card = inert(slide(placement, shown), self.side.is_none());
        Some(deferred(card).with_priority(2).into_any_element())
    }

    fn device_list(&self, props: &Props, cx: &mut Context<Self>) -> AnyElement {
        let devices = devices(cx);
        let current = props.client.host_id();
        let count = devices.len();
        let rows = cx.processor(move |this, range: Range<usize>, _, cx| {
            range
                .filter_map(|ix| {
                    let client = devices.get(ix)?.clone();
                    let icon = match client.is_local() {
                        true => IconName::Monitor,
                        false => IconName::Devices,
                    };
                    let unusable = unusable(&client, cx);
                    let row = row("project-picker-device", ix, ix == this.devices.active, cx)
                        .child(quiet(icon))
                        .child(name(device_name(&client)))
                        .when(client.host_id() == current, |this| this.child(check()))
                        .when_some(unusable, |this, why| {
                            this.opacity(0.5).cursor_default().child(note(why))
                        })
                        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                            if *hovered {
                                this.devices.active = ix;
                                cx.notify();
                            }
                        }))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.pick_device(&client, window, cx)
                        }));
                    Some(row)
                })
                .collect()
        });
        listed("project-picker-devices", count, &self.devices, rows)
    }

    fn project_list(&self, props: &Props, cx: &mut Context<Self>) -> AnyElement {
        let projects = self.shown_projects(cx);
        if projects.is_empty() {
            return notice("No projects match");
        }
        let client = props.client.clone();
        let current = props.project.id;
        let count = projects.len();
        let rows = cx.processor(move |this, range: Range<usize>, _, cx| {
            range
                .filter_map(|ix| {
                    let project = projects.get(ix)?;
                    let at = client.project_ref(project.id);
                    let row =
                        row("project-picker-project", ix, ix == this.projects.active, cx)
                            .child(ProjectIcon::new(at))
                            .child(name(project.name.clone()))
                            .when(project.id == current, |this| this.child(check()))
                            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                                if *hovered {
                                    this.projects.active = ix;
                                    cx.notify();
                                }
                            }))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.pick_project(at, window, cx)
                            }))
                            .with_tooltip(Tooltip::new(project.root.to_string()).side(Side::Right));
                    Some(row)
                })
                .collect()
        });
        listed("project-picker-projects", count, &self.projects, rows)
    }

    fn branch_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let found = match &self.found {
            Found::Loading => {
                // Not for an answer that comes at once.
                let late = Animation::new(FADE * 2).with_easing(|t| (t * 2. - 1.).max(0.));
                let spinner = Spinner::new().size(IconSize::Small).color(Color::Muted);
                return centered((div().child(spinner)).with_animation(
                    "project-picker-loading",
                    late,
                    |this, shown| this.opacity(shown),
                ));
            }
            Found::Failed(error) => return notice(error.clone()),
            Found::Ready(found) => found,
        };
        let Some(head) = &found.head else {
            return notice("Not a Git repository");
        };
        let from: Option<SharedString> =
            (head.branch.clone().or(head.commit.clone())).map(|from| format!("from {from}").into());
        let shown = self.shown_branches(cx);
        if shown.is_empty() {
            return notice("No branches match");
        }
        let count = shown.len();
        let rows = cx.processor(move |this, range: Range<usize>, _, cx| {
            range
                .filter_map(|ix| Some(this.branch_row(ix, shown.get(ix)?, from.clone(), cx)))
                .collect()
        });
        div()
            .size_full()
            .child(listed(
                "project-picker-branches",
                count,
                &self.branches,
                rows,
            ))
            .with_animation(
                ("project-picker-arrived", self.arrived),
                fade(),
                |this, shown| this.opacity(shown),
            )
            .into_any_element()
    }

    fn branch_row(
        &self,
        ix: usize,
        shown: &BranchRow,
        from: Option<SharedString>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let busy = (self.switching.as_ref()).is_some_and(|(switching, _)| switching == shown);
        let (label, current, elsewhere, aside): (SharedString, _, _, Option<SharedString>) =
            match shown {
                BranchRow::Branch { branch, current } => {
                    let aside = match branch.elsewhere {
                        true => Some("In a worktree".into()),
                        // Zero for a branch with no commit yet.
                        false => (branch.updated_at.0 > 0)
                            .then(|| relative_time(branch.updated_at.0, Timestamp::now().0).into()),
                    };
                    let label = branch.name.clone().into();
                    (label, *current, branch.elsewhere, aside)
                }
                BranchRow::Create(name) => (format!("Create “{name}”").into(), false, false, from),
            };
        let mark = match shown {
            _ if busy => Some(
                Spinner::new()
                    .size(IconSize::Small)
                    .color(Color::Muted)
                    .into_any_element(),
            ),
            BranchRow::Create(_) => Some(quiet(IconName::Plus)),
            BranchRow::Branch { .. } => current.then(|| check().into_any_element()),
        };
        let lit = self.side.is_none() && ix == self.branches.active;
        let picked = shown.clone();
        let hover = cx.theme().colors.hover;
        row("project-picker-branch", ix, lit, cx)
            .when(self.side.is_some(), |this| {
                this.hover(move |style| style.bg(hover))
            })
            .pl(px(0.))
            .when(elsewhere, |this| this.opacity(0.5).cursor_default())
            .child(slot().children(mark))
            .child(name(label.clone()).text_ellipsis_middle())
            .children(aside.map(note))
            .when(label.chars().count() > LONG_NAME, |this| {
                this.with_tooltip(Tooltip::new(label).side(Side::Right))
            })
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered {
                    this.branches.active = ix;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, _, cx| this.pick_branch(picked.clone(), cx)))
    }
}

fn devices(cx: &App) -> Vec<Client> {
    Hosts::global(cx).read(cx).clients().cloned().collect()
}

fn head_name(head: &GitHead) -> Option<String> {
    head.branch.clone().or(head.commit.clone())
}

fn fade() -> Animation {
    Animation::new(FADE).with_easing(ease_out_quint())
}

fn fade_new(label: Div, id: &'static str, times: usize) -> AnyElement {
    match times {
        0 => label.into_any_element(),
        _ => label
            .with_animation((id, times), fade(), |this, shown| this.opacity(shown))
            .into_any_element(),
    }
}

fn device_name(client: &Client) -> SharedString {
    match client.is_local() {
        true => "This device".into(),
        false => client.host().name.clone().into(),
    }
}

fn project_count(client: &Client, cx: &App) -> usize {
    client.host_store().read(cx).projects().len()
}

fn unusable(client: &Client, cx: &App) -> Option<&'static str> {
    match client.status().read(cx) {
        ConnectionStatus::Connected { .. } if project_count(client, cx) == 0 => Some("No projects"),
        ConnectionStatus::Connected { .. } => None,
        _ => Some("Offline"),
    }
}

fn quiet(icon: IconName) -> AnyElement {
    Icon::new(icon)
        .icon_size(IconSize::Small)
        .color(Color::Muted)
        .into_any_element()
}

fn check() -> Icon {
    Icon::new(IconName::Check).icon_size(IconSize::Small)
}

// The column the icons stand in.
fn slot() -> Div {
    div()
        .flex_none()
        .w(SLOT)
        .flex()
        .items_center()
        .justify_center()
}

// An icon with the line that joins the places, from the device down to the branch.
fn rail(above: bool, below: bool, icon: AnyElement, line: Hsla) -> Div {
    let segment = || {
        div()
            .absolute()
            .left((SLOT - px(1.)) / 2.)
            .w(px(1.))
            .h((PLACE - GAP) / 2.)
            .bg(line)
    };
    slot()
        .relative()
        .h(PLACE)
        .when(above, |this| this.child(segment().top_0()))
        .when(below, |this| this.child(segment().bottom_0()))
        .child(icon)
}

// `more` hints at what a click does; nothing, if the place can't be changed.
fn place_line(rail: Div, label: AnyElement, more: Option<IconName>) -> Div {
    div()
        .flex_none()
        .h(PLACE)
        .flex()
        .items_center()
        .gap(px(8.))
        .pr(px(8.))
        .rounded(px(6.))
        .text_size(TEXT)
        .child(rail)
        .child(label)
        .child(
            Icon::new(more.unwrap_or(IconName::ChevronRight))
                .icon_size(IconSize::XSmall)
                .color(Color::Muted)
                .when(more.is_none(), |this| this.invisible()),
        )
}

// The mouse and the keys move the same highlight, so only one row is ever lit.
fn row(id: &'static str, ix: usize, lit: bool, cx: &App) -> Stateful<Div> {
    let colors = &cx.theme().colors;
    div()
        .id((id, ix))
        .debug_selector(move || format!("{id}-{ix}"))
        .w_full()
        .h(ROW)
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(8.))
        .rounded(px(6.))
        .text_size(TEXT)
        .text_color(colors.text)
        .cursor_pointer()
        .when(lit, |this| this.bg(colors.hover))
}

fn note(text: impl Into<SharedString>) -> Div {
    div().flex_none().max_w(px(110.)).child(
        Text::new(text)
            .size(TextSize::XSmall)
            .color(Color::Muted)
            .truncate(true),
    )
}

fn name(name: impl Into<SharedString>) -> Div {
    div().flex_1().min_w_0().truncate().child(name.into())
}

fn listed(
    id: &'static str,
    count: usize,
    list: &List,
    rows: impl Fn(Range<usize>, &mut Window, &mut App) -> Vec<Stateful<Div>> + 'static,
) -> AnyElement {
    div()
        .relative()
        .size_full()
        .child(
            uniform_list(id, count, rows)
                .track_scroll(&list.scroll)
                .size_full(),
        )
        .child(Scrollbar::vertical(&list.scroll.0.borrow().base_handle))
        .into_any_element()
}

fn centered(child: impl IntoElement) -> AnyElement {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .px(px(12.))
        .child(child)
        .into_any_element()
}

fn notice(text: impl Into<SharedString>) -> AnyElement {
    let text = Text::new(text).size(TextSize::Small).color(Color::Muted);
    centered(div().text_center().child(text))
}

fn message(error: ClientError) -> SharedString {
    match error {
        ClientError::Command(error) if error.code == ErrorCode::Unsupported => {
            "Update Kune on this device to switch branches".into()
        }
        // A host older than this one sends git's whole output.
        ClientError::Command(error) => {
            let line = error.message.lines().next().unwrap_or_default();
            line.to_owned().into()
        }
        error => error.to_string().into(),
    }
}

fn chip(
    props: &Props,
    Shown { worktree, branch }: Shown,
    open: bool,
    enabled_by: f32,
    fresh: &Names,
    anchor: Anchor,
    cx: &App,
) -> AnyElement {
    const ID: &str = "project-picker-trigger";
    let colors = &cx.theme().colors;
    let (hover, text) = (colors.hover, colors.text);
    let color = if open { text } else { colors.muted };
    let enabled = props.on_pick.is_some();
    let icon = |icon| {
        Icon::new(icon)
            .icon_size(IconSize::Small)
            .text_color(color)
            .when(enabled, |this| {
                this.group_hover(ID, move |style| style.text_color(text))
            })
    };
    let label = |text: String, id, times| {
        let label = div()
            .min_w_0()
            .max_w(NAME_WIDTH)
            .truncate()
            .when(id == "branch", |this| this.text_ellipsis_middle());
        fade_new(label.child(SharedString::from(text)), id, times)
    };
    let then = || {
        Icon::new(IconName::ChevronRight)
            .icon_size(IconSize::XSmall)
            .color(Color::Muted)
    };
    let device = (enabled && !props.client.is_local()).then(|| props.client.host().name.clone());
    // A thread's own root is its worktree.
    let branch_icon = match worktree || props.root.thread_id.is_some() {
        true => IconName::Worktree,
        false => IconName::GitBranch,
    };
    div()
        .id(ID)
        .debug_selector(|| ID.into())
        .group(ID)
        .min_w_0()
        .h(CHIP)
        .px(px(6.))
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded(px(8.))
        .text_size(TEXT)
        .text_color(color)
        .whitespace_nowrap()
        .opacity(0.6 + 0.4 * enabled_by)
        .when(open, |this| this.bg(hover))
        .map(|this| match enabled {
            true => this
                .cursor_pointer()
                .hover(move |style| style.bg(hover).text_color(text))
                // Or the press takes the focus from the composer, which gets it back on closing.
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default()),
            false => this.with_tooltip(Tooltip::new("Can’t be changed once a thread has started")),
        })
        .when_some(device, |this, device| {
            this.child(icon(IconName::Devices))
                .child(label(device, "device", fresh.device.times))
                .child(then())
        })
        .child(ProjectIcon::new(props.project_ref()))
        .child(label(
            props.project.name.clone(),
            "project",
            fresh.project.times,
        ))
        .when_some(branch, |this, branch| {
            this.child(then()).child(icon(branch_icon)).child(label(
                branch,
                "branch",
                fresh.branch.times,
            ))
        })
        .child(anchor.probe())
        .into_any_element()
}
