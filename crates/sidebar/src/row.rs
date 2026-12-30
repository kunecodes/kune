use std::f32::consts::FRAC_PI_2;

use gpui::{
    AnyElement, App, Context, Div, FontWeight, ImageSource, InteractiveElement, IntoElement,
    ParentElement, Pixels, Point, Render, SharedString, Styled, Transformation, Window, div,
    prelude::FluentBuilder, px, radians,
};
use protocol::HarnessId;
use theme::{ActiveTheme, ThemeColors};
use ui::{Color, Icon, IconName, IconSize, MarkSpinner, SansFont, Text, TextSize};

use crate::model::{Fold, Signal};

pub(crate) const ROW: f32 = 28.;
const TWO_LINES: f32 = 42.;
const GAP: f32 = 1.;
const ICON: Pixels = px(16.);
const HARNESS: Pixels = px(12.);
const PAD: Pixels = px(8.);
const ROW_GAP: Pixels = px(6.);
// Where a project's threads start, right of the line down from its icon.
const NESTED: Pixels = px(22.);
const LINE: Pixels = px(15.5);
// Where the threads under a thread start: their marks are below its title, and the line is down
// from its own mark. A project's threads have theirs in the same place as any others.
const UNDER: Pixels = px(40.);
const UNDER_LINE: Pixels = px(35.5);

// What a row shows. Plain data, so a row that went and a dragged one can still be drawn.
#[derive(Clone)]
pub(crate) enum RowView {
    Group(GroupView),
    Host(HostView),
    Project(ProjectView),
    Thread(ThreadView),
    More { label: SharedString, nested: bool },
}

#[derive(Clone)]
pub(crate) struct GroupView {
    pub title: SharedString,
    pub open: bool,
    pub count: Option<usize>,
    pub signal: Option<Signal>,
    pub view_menu: bool,
}

#[derive(Clone)]
pub(crate) struct HostView {
    pub name: SharedString,
    pub open: bool,
    pub dot: Color,
    pub status: SharedString,
}

#[derive(Clone)]
pub(crate) struct ProjectView {
    pub name: SharedString,
    pub icon: Option<ImageSource>,
    pub open: bool,
    pub signal: Option<Signal>,
    pub online: bool,
}

#[derive(Clone)]
pub(crate) struct ThreadView {
    pub title: SharedString,
    pub project: SharedString,
    pub icon: Option<ImageSource>,
    pub harness: HarnessId,
    // Under its project, whose icon it needn't repeat.
    pub nested: bool,
    // Under the thread that started it, in the same project.
    pub under: bool,
    pub fold: Option<Fold>,
    // How many are under it, unless the user doesn't want counts.
    pub show_count: bool,
    pub second_line: Option<SharedString>,
    pub time: Option<SharedString>,
    pub signal: Option<Signal>,
    // How far a new status has faded in.
    pub signal_shown: f32,
    pub muted: bool,
    // Has a message that wasn't sent.
    pub draft: bool,
    pub remote: bool,
    pub online: bool,
}

impl RowView {
    pub fn space_above(&self) -> f32 {
        match self {
            RowView::Group(_) => 12.,
            RowView::Project(_) => 4.,
            RowView::Host(_) | RowView::Thread(_) | RowView::More { .. } => 0.,
        }
    }

    pub fn row_height(&self) -> f32 {
        match self {
            RowView::Thread(thread) if thread.second_line.is_some() => TWO_LINES,
            _ => ROW,
        }
    }

    pub fn height(&self) -> f32 {
        self.space_above() + self.row_height() + GAP
    }

    fn nested(&self) -> bool {
        match self {
            RowView::Thread(thread) => thread.nested,
            RowView::More { nested, .. } => *nested,
            _ => false,
        }
    }

    fn under(&self) -> bool {
        matches!(self, RowView::Thread(thread) if thread.under)
    }

    fn indent(&self) -> Pixels {
        match (self.under(), self.nested()) {
            (true, _) => UNDER,
            (_, true) => NESTED,
            _ => px(0.),
        }
    }

    fn online(&self) -> bool {
        match self {
            RowView::Thread(thread) => thread.online,
            RowView::Project(project) => project.online,
            _ => true,
        }
    }
}

// A row's whole place in the list, with the space above it and the lines of what it's under.
pub(crate) fn slot(view: &RowView, row: Option<AnyElement>, colors: &ThemeColors) -> Div {
    let line = |left: Pixels| {
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .left(left)
            .w(px(1.))
            .bg(colors.border)
    };
    div()
        .relative()
        .h(px(view.height()))
        .pt(px(view.space_above()))
        .pl(view.indent())
        .when(view.nested(), |this| this.child(line(LINE)))
        .when(view.under(), |this| this.child(line(UNDER_LINE)))
        // An offline host's rows stay readable, muted.
        .when(!view.online(), |this| this.opacity(0.5))
        .children(row)
}

pub(crate) fn lay_out<E: Styled>(row: E, view: &RowView) -> E {
    row.w_full()
        .h(px(view.row_height()))
        .flex_none()
        .flex()
        .items_center()
        .gap(ROW_GAP)
        .pl(PAD)
        .pr(px(6.))
        .rounded(px(6.))
}

pub(crate) fn chevron(open: bool) -> Icon {
    let icon = Icon::new(IconName::ChevronRight)
        .icon_size(IconSize::XSmall)
        .color(Color::Muted);
    match open {
        true => icon.transform(Transformation::rotate(radians(FRAC_PI_2))),
        false => icon,
    }
}

fn centered(size: Pixels) -> Div {
    div()
        .flex_none()
        .size(size)
        .flex()
        .items_center()
        .justify_center()
}

pub(crate) fn icon_box(icon: impl IntoElement) -> Div {
    centered(ICON).child(icon)
}

pub(crate) fn dot(color: Color, cx: &App) -> Div {
    centered(ICON).child(div().size(px(6.)).rounded_full().bg(color.hsla(cx)))
}

fn signal_mark(signal: Signal, cx: &App) -> AnyElement {
    let color = match signal {
        Signal::Running => {
            return icon_box(MarkSpinner::new("signal")).into_any_element();
        }
        Signal::Unread => Color::Info,
        Signal::Failed => Color::Danger,
        Signal::Waiting => Color::Warning,
    };
    dot(color, cx).into_any_element()
}

pub(crate) fn project_mark(icon: Option<ImageSource>, name: &str, cx: &App) -> AnyElement {
    icon_box(project_icon::mark(icon, name, cx)).into_any_element()
}

pub(crate) fn label(text: SharedString, color: Color) -> AnyElement {
    Text::new(text)
        .size(TextSize::Small)
        .color(color)
        .truncate(true)
        .into_any_element()
}

pub(crate) fn header_label(text: SharedString) -> AnyElement {
    Text::new(text)
        .size(TextSize::XSmall)
        .weight(FontWeight::MEDIUM)
        .color(Color::Muted)
        .truncate(true)
        .into_any_element()
}

fn small(text: SharedString) -> Text {
    Text::new(text).size(TextSize::XSmall).color(Color::Muted)
}

pub(crate) fn title_color(view: &ThreadView, selected: bool) -> Color {
    let calls = matches!(
        view.signal,
        Some(Signal::Unread | Signal::Waiting | Signal::Failed)
    );
    match selected || calls {
        true => Color::Default,
        false => Color::Muted,
    }
}

pub(crate) fn thread_title(view: &ThreadView, selected: bool) -> AnyElement {
    let title = label(view.title.clone(), title_color(view, selected));
    div().min_w_0().child(title).into_any_element()
}

// How many threads are under it, and the chevron that shows them. While they show, only the
// chevron, and only with `hovered`.
pub(crate) fn thread_fold(view: &ThreadView, hovered: bool) -> Option<Div> {
    let fold = view.fold.filter(|fold| !fold.open || hovered)?;
    let count = (view.show_count && !fold.open).then(|| count(fold.count));
    Some(
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(3.))
            .children(count)
            .child(chevron(fold.open)),
    )
}

// `actions` take the place of the status and time while the row is hovered.
pub(crate) fn thread_content(
    view: &ThreadView,
    title: AnyElement,
    fold: Option<AnyElement>,
    actions: Option<AnyElement>,
    cx: &App,
) -> Vec<AnyElement> {
    let mark = |name: IconName| {
        Icon::new(name)
            .icon_size(IconSize::XSmall)
            .color(Color::Muted)
    };
    let two_lines = view.second_line.is_some();
    let signal = (view.signal).map(|signal| {
        let mark = signal_mark(signal, cx);
        div()
            .opacity(view.signal_shown)
            .child(mark)
            .into_any_element()
    });
    // Takes the time's place, but stays beside a status on a single line.
    let draft = || small("Draft".into());
    let time = match view.draft {
        true => two_lines.then(draft),
        false => view.time.clone().map(small),
    };
    let (first, second) = match two_lines {
        true => (signal, time),
        false => (
            signal.or_else(|| time.map(IntoElement::into_any_element)),
            None,
        ),
    };
    let first = match actions {
        Some(actions) => actions,
        None => div()
            .flex()
            .items_center()
            .gap(px(4.))
            // Holds its line when there's nothing on it, so every time is on the second.
            .when(two_lines, |this| this.h(ICON))
            .when(view.muted, |this| this.child(mark(IconName::BellOff)))
            .when(view.draft && !two_lines, |this| this.child(draft()))
            .children(first)
            .into_any_element(),
    };
    let title = div()
        .flex()
        .items_center()
        .gap(px(5.))
        .child(title)
        .when(view.remote, |this| {
            this.child(div().flex_none().child(mark(IconName::Devices)))
        })
        .children(fold);
    let text = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .child(title)
        .children((view.second_line.clone()).map(|line| small(line).truncate(true)));
    let trailing = div()
        .flex_none()
        .flex()
        .flex_col()
        .items_end()
        .justify_center()
        .child(first)
        .children(second);
    let icon =
        (!view.nested && !view.under).then(|| project_mark(view.icon.clone(), &view.project, cx));
    // Marks without a color of their own would outshine a muted title.
    let harness = model_picker::harness_mark(&view.harness)
        .icon_size(IconSize::XSmall)
        .color(Color::Muted);
    let harness = centered(HARNESS).child(harness).into_any_element();
    (icon.into_iter())
        .chain([
            harness,
            text.into_any_element(),
            trailing.into_any_element(),
        ])
        .collect()
}

// Fainter than the title, to read as a note on it.
fn count(count: usize) -> Div {
    (div().flex_none().opacity(0.6)).child(small(count.to_string().into()))
}

pub(crate) fn group_content(
    view: &GroupView,
    title: AnyElement,
    chevron_shown: impl FnOnce(Div) -> Div,
    cx: &App,
) -> Vec<AnyElement> {
    let count = view.count.map(count);
    let start = div()
        .flex_1()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(5.))
        .child(div().min_w_0().child(title))
        .children(count)
        .child(chevron_shown(div().flex_none()).child(chevron(view.open)));
    let signal = view.signal.map(|signal| signal_mark(signal, cx));
    [start.into_any_element()]
        .into_iter()
        .chain(signal)
        .collect()
}

pub(crate) fn project_content(view: &ProjectView, icon: AnyElement, cx: &App) -> Vec<AnyElement> {
    let name = Text::new(view.name.clone())
        .size(TextSize::Small)
        .weight(FontWeight::MEDIUM)
        .truncate(true);
    let name = div().flex_1().min_w_0().child(name).into_any_element();
    let signal = view.signal.map(|signal| signal_mark(signal, cx));
    [icon, name].into_iter().chain(signal).collect()
}

pub(crate) fn more_content(text: SharedString, nested: bool, selected: bool) -> AnyElement {
    let color = match selected {
        true => Color::Default,
        false => Color::Muted,
    };
    // In line with the titles above it.
    div()
        .pl(HARNESS + ROW_GAP)
        .when(!nested, |this| this.ml(ICON + ROW_GAP))
        .child(label(text, color))
        .into_any_element()
}

// A row nothing can be done with: one on its way out, or held by the mouse.
pub(crate) fn still(view: &RowView, cx: &App) -> Div {
    let row = lay_out(div(), view);
    match view {
        RowView::Group(group) => row.children(group_content(
            group,
            header_label(group.title.clone()),
            |chevron| chevron.invisible(),
            cx,
        )),
        RowView::Host(host) => row
            .child(icon_box(chevron(host.open)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(header_label(host.name.clone())),
            )
            .child(dot(host.dot, cx)),
        RowView::Project(project) => {
            let icon = project_mark(project.icon.clone(), &project.name, cx);
            row.children(project_content(project, icon, cx))
        }
        RowView::Thread(thread) => {
            let title = thread_title(thread, false);
            let fold = thread_fold(thread, false).map(IntoElement::into_any_element);
            row.children(thread_content(thread, title, fold, None, cx))
        }
        RowView::More { label, nested } => row.child(more_content(label.clone(), *nested, false)),
    }
}

// What follows the mouse: the row, with the threads under it. It only goes up and
// down, like the list.
pub(crate) struct DragPreview {
    pub rows: Vec<RowView>,
    pub left: Pixels,
    pub width: Pixels,
    pub grab: Point<Pixels>,
}

impl Render for DragPreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors.clone();
        let shift = self.left - (window.mouse_position().x - self.grab.x);
        let rows = self.rows.iter().enumerate().map(|(ix, view)| {
            let row = still(view, cx);
            let row = match ix {
                // The row was grabbed, not the space above it.
                0 => div()
                    .h(px(view.row_height() + GAP))
                    .pl(view.indent())
                    .child(row.bg(colors.hover).shadow_md()),
                _ => slot(view, Some(row.into_any_element()), &colors),
            };
            row.id(ix)
        });
        div()
            .sans()
            .relative()
            .left(shift)
            .w(self.width)
            .flex()
            .flex_col()
            .text_color(colors.text)
            .opacity(0.95)
            .children(rows)
    }
}
