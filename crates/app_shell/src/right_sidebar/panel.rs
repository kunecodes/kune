use gpui::{Action, App, SharedString};
use ui::IconName;

use crate::{NewTerminal, ToggleChanges, ToggleHistory};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelKind {
    Terminal,
    File,
    Changes,
    History,
}

impl PanelKind {
    // The ones that open empty: a file's is opened with it.
    pub const ALL: &[PanelKind] = &[PanelKind::Terminal, PanelKind::Changes, PanelKind::History];

    pub fn label(self) -> &'static str {
        match self {
            PanelKind::Terminal => "Terminal",
            PanelKind::File => "File",
            PanelKind::Changes => "Changes",
            PanelKind::History => "History",
        }
    }

    pub fn icon(self) -> IconName {
        match self {
            PanelKind::Terminal => IconName::ToolShell,
            PanelKind::File => IconName::File,
            PanelKind::Changes => IconName::Changes,
            PanelKind::History => IconName::History,
        }
    }

    // The shortcut that opens one.
    pub fn keys(self, cx: &App) -> Option<SharedString> {
        let action: &dyn Action = match self {
            PanelKind::Terminal => &NewTerminal,
            PanelKind::File => return None,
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
