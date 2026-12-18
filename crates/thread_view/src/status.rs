use gpui::{App, IntoElement, ParentElement, RenderOnce, Styled, Window, div, px};
use protocol::{HarnessId, ThreadStatus};
use ui::{Color, Icon, IconName, IconSize, MarkSpinner, MarkSpinnerMode, harness_icon};

#[derive(IntoElement)]
pub struct ThreadStatusIcon {
    status: ThreadStatus,
    harness: Option<HarnessId>,
}

impl ThreadStatusIcon {
    pub fn new(status: ThreadStatus) -> Self {
        Self {
            status,
            harness: None,
        }
    }

    pub fn harness(mut self, harness: HarnessId) -> Self {
        self.harness = Some(harness);
        self
    }
}

pub(super) fn thread_icon(harness: Option<&HarnessId>) -> Icon {
    harness
        .and_then(|harness| harness_icon(harness.as_str()))
        .unwrap_or_else(|| {
            Icon::new(IconName::ChatRound)
                .icon_size(IconSize::Small)
                .color(Color::Muted)
        })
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
            ThreadStatus::Running => MarkSpinner::new("thread-status-mark").into_any_element(),
            ThreadStatus::AwaitingApproval => MarkSpinner::new("thread-status-mark")
                .mode(MarkSpinnerMode::Waiting)
                .color(Color::Warning)
                .into_any_element(),
            ThreadStatus::Errored => dot(Color::Danger),
            ThreadStatus::Idle | ThreadStatus::Unknown => {
                thread_icon(self.harness.as_ref()).into_any_element()
            }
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
