use gpui::{
    App, Div, InteractiveElement, IntoElement, ParentElement, Pixels, SharedString, Styled,
    TextRun, Window, div, px,
};
use protocol::ActionDetail;
use theme::ActiveTheme;
use ui::{Color, Icon, IconName, IconSize, Text, TextSize};

const SIZE: TextSize = TextSize::Medium;

// Sets what an approval is about apart from the question.
pub(crate) fn panel(cx: &App) -> Div {
    let colors = &cx.theme().colors;
    div()
        .mt(px(6.))
        .mb(px(3.))
        .px(px(10.))
        .py(px(7.))
        .rounded(px(7.))
        .border_1()
        .border_color(colors.border)
        .bg(colors.surface)
}

// What an agent's own approval request lists below its reason.
pub(crate) fn facts(details: &[ActionDetail], window: &Window, cx: &App) -> Option<Div> {
    let labels = (details.iter())
        .map(|detail| text_width(detail.label.clone().into(), SIZE, window))
        .fold(px(0.), Pixels::max)
        .ceil();
    let rows = details.iter().map(|detail| {
        let value = Text::new(detail.value.clone()).color(Color::Soft);
        let value = match detail.code {
            true => value.size(TextSize::Small).monospace(true),
            false => value.size(SIZE),
        };
        div()
            .flex()
            .gap(px(14.))
            .child(
                div()
                    .flex_none()
                    .w(labels)
                    .whitespace_nowrap()
                    .child(Text::new(detail.label.clone()).color(Color::Muted)),
            )
            .child(div().flex_1().min_w_0().child(value))
    });
    (!details.is_empty()).then(|| {
        panel(cx)
            .debug_selector(|| "approval-details".into())
            .flex()
            .flex_col()
            .children(rows)
    })
}

pub(crate) fn warning(text: &str) -> impl IntoElement {
    div()
        .debug_selector(|| "approval-warning".into())
        .flex()
        .gap(px(7.))
        .child(
            Icon::new(IconName::DangerTriangle)
                .icon_size(IconSize::Small)
                .color(Color::Danger)
                .mt(px(3.)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(Text::new(text.to_owned()).color(Color::Soft)),
        )
}

pub(crate) fn text_width(text: SharedString, size: TextSize, window: &Window) -> Pixels {
    let style = window.text_style();
    let run = TextRun {
        len: text.len(),
        font: style.font(),
        color: style.color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    (window.text_system())
        .shape_line(text, size.px(), &[run], None)
        .width
}
