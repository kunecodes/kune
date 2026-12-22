use gpui::{
    InteractiveElement, IntoElement, ParentElement, Pixels, SharedString, Styled, TextRun, Window,
    div, px,
};
use protocol::ActionRequest;
use ui::{Color, Icon, IconName, IconSize, Text, TextSize};

const SIZE: TextSize = TextSize::Small;

// What an agent's own approval request says below its reason.
pub(crate) fn body(action: &ActionRequest, window: &Window) -> impl IntoElement {
    let labels = (action.details.iter())
        .map(|detail| text_width(detail.label.clone().into(), window))
        .fold(px(0.), Pixels::max)
        .ceil();
    let details = (!action.details.is_empty()).then(|| {
        div()
            .debug_selector(|| "approval-details".into())
            .py(px(4.))
            .flex()
            .flex_col()
            .gap(px(2.))
            .children(action.details.iter().map(|detail| {
                div()
                    .flex()
                    .gap(px(16.))
                    .child(
                        div()
                            .flex_none()
                            .w(labels)
                            .whitespace_nowrap()
                            .child(muted(&detail.label)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(plain(&detail.value).monospace(detail.code)),
                    )
            }))
    });
    let warning = (action.warning.as_ref()).map(|warning| {
        div()
            .debug_selector(|| "approval-warning".into())
            .flex()
            .gap(px(6.))
            .child(
                Icon::new(IconName::DangerTriangle)
                    .icon_size(IconSize::Small)
                    .color(Color::Danger)
                    .mt(px(3.)),
            )
            .child(div().flex_1().min_w_0().child(plain(warning)))
    });
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .children(details)
        .children(warning)
}

fn plain(text: &str) -> Text {
    Text::new(text.to_owned()).size(SIZE)
}

fn muted(text: &str) -> Text {
    plain(text).color(Color::Muted)
}

fn text_width(text: SharedString, window: &Window) -> Pixels {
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
        .shape_line(text, SIZE.px(), &[run], None)
        .width
}
