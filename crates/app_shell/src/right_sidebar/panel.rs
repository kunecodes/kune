use ui::IconName;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelKind {
    Terminal,
}

impl PanelKind {
    pub const ALL: &[PanelKind] = &[PanelKind::Terminal];

    pub fn label(self) -> &'static str {
        match self {
            PanelKind::Terminal => "Terminal",
        }
    }

    pub fn icon(self) -> IconName {
        match self {
            PanelKind::Terminal => IconName::ToolShell,
        }
    }

    // Saved in `device.json`; don't rename.
    pub fn id(self) -> &'static str {
        match self {
            PanelKind::Terminal => "terminal",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|kind| kind.id() == id)
    }
}
