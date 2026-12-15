use gpui::{IntoElement, ParentElement, SharedString, Styled, div, px};
use ui::{Color, Icon, IconName, IconSize, Text, TextSize};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelKind {
    Changes,
    Files,
    Terminal,
    Browser,
}

impl PanelKind {
    pub const ALL: &[PanelKind] = &[
        PanelKind::Changes,
        PanelKind::Files,
        PanelKind::Terminal,
        PanelKind::Browser,
    ];

    pub fn label(self) -> &'static str {
        match self {
            PanelKind::Changes => "Changes",
            PanelKind::Files => "Files",
            PanelKind::Terminal => "Terminal",
            PanelKind::Browser => "Browser",
        }
    }

    pub fn icon(self) -> IconName {
        match self {
            PanelKind::Changes => IconName::ToolEdit,
            PanelKind::Files => IconName::Folder,
            PanelKind::Terminal => IconName::ToolShell,
            PanelKind::Browser => IconName::ToolFetch,
        }
    }

    fn description(self) -> &'static str {
        match self {
            PanelKind::Changes => "The thread's changes to review, file by file",
            PanelKind::Files => "The project's files",
            PanelKind::Terminal => "A shell in the project's folder",
            PanelKind::Browser => "A web page, like your dev server",
        }
    }

    pub fn one_tab_only(self) -> bool {
        matches!(self, PanelKind::Changes | PanelKind::Files)
    }

    // Saved in `device.json`; don't rename.
    pub fn id(self) -> &'static str {
        match self {
            PanelKind::Changes => "changes",
            PanelKind::Files => "files",
            PanelKind::Terminal => "terminal",
            PanelKind::Browser => "browser",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|kind| kind.id() == id)
    }
}

pub(super) fn mock_content(kind: PanelKind, title: SharedString) -> impl IntoElement {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .px(px(24.))
        .child(
            Icon::new(kind.icon())
                .icon_size(IconSize::Large)
                .color(Color::Muted),
        )
        .child(Text::new(title).weight(gpui::FontWeight::MEDIUM))
        .child(
            Text::new(kind.description())
                .size(TextSize::Small)
                .color(Color::Muted),
        )
}
