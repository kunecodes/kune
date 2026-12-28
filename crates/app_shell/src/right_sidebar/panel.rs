use gpui::{Action, App, SharedString};
use ui::IconName;

use crate::{NewTerminal, ToggleChanges, ToggleHistory};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelKind {
    Terminal,
    File,
    Changes,
    History,
    // One an agent made. It isn't saved, so it has no `id` to come back from.
    Page,
}

impl PanelKind {
    // The ones that open empty: a file's or a page's is opened with it.
    pub const ALL: &[PanelKind] = &[PanelKind::Terminal, PanelKind::Changes, PanelKind::History];

    pub fn label(self) -> &'static str {
        match self {
            PanelKind::Terminal => "Terminal",
            PanelKind::File => "File",
            PanelKind::Changes => "Changes",
            PanelKind::History => "History",
            PanelKind::Page => "Page",
        }
    }

    pub fn icon(self) -> IconName {
        match self {
            PanelKind::Terminal => IconName::ToolShell,
            PanelKind::File => IconName::File,
            PanelKind::Changes => IconName::Changes,
            PanelKind::History => IconName::History,
            PanelKind::Page => IconName::Globe,
        }
    }

    // The shortcut that opens one.
    pub fn keys(self, cx: &App) -> Option<SharedString> {
        let action: &dyn Action = match self {
            PanelKind::Terminal => &NewTerminal,
            PanelKind::File | PanelKind::Page => return None,
            PanelKind::Changes => &ToggleChanges,
            PanelKind::History => &ToggleHistory,
        };
        keymap::keys_for(action, cx)
    }

    // Saved in `device.json`; don't rename.
    pub fn id(self) -> &'static str {
        match self {
            PanelKind::Terminal => "terminal",
            PanelKind::File => "file",
            PanelKind::Changes => "changes",
            PanelKind::History => "history",
            PanelKind::Page => "page",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        [
            PanelKind::Terminal,
            PanelKind::File,
            PanelKind::Changes,
            PanelKind::History,
        ]
        .into_iter()
        .find(|kind| kind.id() == id)
    }
}
