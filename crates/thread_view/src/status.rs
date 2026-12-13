use gpui::{App, IntoElement, ParentElement, RenderOnce, Styled, Window, div, px};
use protocol::ThreadStatus;
use ui::{Color, Icon, IconName, IconSize, Spinner};

/// A thread's status at icon size: a spinner while running, an amber dot while it waits for
/// an approval, a red dot after an error, and a muted chat bubble otherwise.
#[derive(IntoElement)]
pub struct ThreadStatusIcon {
    status: ThreadStatus,
}

impl ThreadStatusIcon {
    pub fn new(status: ThreadStatus) -> Self {
        Self { status }
    }
}

impl RenderOnce for ThreadStatusIcon {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let size = IconSize::Small;
        let dot = |color: Color| {
            div()
                .size(px(7.))
                .rounded_full()
                .bg(color.hsla(cx))
                .into_any_element()
        };
        let content = match self.status {
            ThreadStatus::Running => Spinner::new()
                .size(size)
                .color(Color::Muted)
                .into_any_element(),
            ThreadStatus::AwaitingApproval => dot(Color::Warning),
            ThreadStatus::Errored => dot(Color::Danger),
            ThreadStatus::Idle | ThreadStatus::Unknown => Icon::new(IconName::ChatRound)
                .icon_size(size)
                .color(Color::Muted)
                .into_any_element(),
        };
        div()
            .size(size.px())
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .child(content)
    }
}
