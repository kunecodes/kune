use gpui::{
    App, Div, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement, Stateful, Styled,
    div, img, px,
};
use protocol::{GitCommitFile, GitLines, GitStatus};
use theme::ActiveTheme;
use ui::{Color, Icon, IconName, IconSize, Text, TextSize};

pub(crate) const ROW: gpui::Pixels = px(28.);
// Of a file's diff, until the rest is asked for.
pub(crate) const FIRST_LINES: usize = 400;

// A changed file's row, without its counts, which go last.
pub(crate) fn file_row(
    id: impl Into<ElementId>,
    file: &GitCommitFile,
    open: bool,
    cx: &App,
) -> Stateful<Div> {
    let hover = cx.theme().colors.hover;
    let (folder, name) = file.path.rsplit_once('/').unwrap_or(("", &file.path));
    let color = match file.status {
        GitStatus::New => Color::Success,
        GitStatus::Deleted => Color::Danger,
        _ => Color::Default,
    };
    div()
        .id(id)
        .h(ROW)
        .w_full()
        .flex()
        .items_center()
        .gap(px(6.))
        .pl(px(6.))
        .pr(px(8.))
        .rounded(px(5.))
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .child(
            Icon::new(match open {
                true => IconName::ChevronDown,
                false => IconName::ChevronRight,
            })
            .icon_size(IconSize::XSmall)
            .color(Color::Muted),
        )
        .child(
            img(assets::file_icon(name, false))
                .size(px(16.))
                .flex_none(),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(
                    div().flex_none().max_w_full().child(
                        Text::new(name.to_owned())
                            .size(TextSize::Small)
                            .color(color)
                            .strikethrough(file.status == GitStatus::Deleted)
                            .truncate(true),
                    ),
                )
                .child(
                    div().min_w_0().child(
                        Text::new(folder.to_owned())
                            .size(TextSize::XSmall)
                            .color(Color::Muted)
                            .truncate(true),
                    ),
                ),
        )
}

pub(crate) fn renamed(file: &GitCommitFile) -> Option<String> {
    (file.from.as_ref()).map(|from| format!("{from} → {}", file.path))
}

pub(crate) fn total(files: &[GitCommitFile]) -> GitLines {
    let none = GitLines {
        added: 0,
        removed: 0,
    };
    (files.iter().filter_map(|file| file.lines)).fold(none, |sum, lines| GitLines {
        added: sum.added.saturating_add(lines.added),
        removed: sum.removed.saturating_add(lines.removed),
    })
}

pub(crate) fn counts(lines: GitLines, cx: &App) -> impl IntoElement + use<> {
    let syntax = &cx.theme().syntax;
    let count = |sign: &str, n: u32, color: Hsla| {
        (n > 0).then(|| div().text_color(color).child(format!("{sign}{n}")))
    };
    div()
        .flex_none()
        .flex()
        .gap(px(5.))
        .text_size(TextSize::XSmall.px())
        .children(count("+", lines.added, syntax.inserted))
        .children(count("−", lines.removed, syntax.deleted))
}
