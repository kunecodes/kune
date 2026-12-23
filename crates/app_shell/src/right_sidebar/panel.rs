use ui::IconName;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelKind {
    Terminal,
    File,
}

impl PanelKind {
    // The ones that open empty: a file's is opened with it.
    pub const ALL: &[PanelKind] = &[PanelKind::Terminal];

    pub fn label(self) -> &'static str {
        match self {
            PanelKind::Terminal => "Terminal",
            PanelKind::File => "File",
        }
    }

    pub fn icon(self) -> IconName {
        match self {
            PanelKind::Terminal => IconName::ToolShell,
            PanelKind::File => IconName::File,
        }
    }

    // Saved in `device.json`; don't rename.
    pub fn id(self) -> &'static str {
        match self {
            PanelKind::Terminal => "terminal",
            PanelKind::File => "file",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        [PanelKind::Terminal, PanelKind::File]
            .into_iter()
            .find(|kind| kind.id() == id)
    }
}
