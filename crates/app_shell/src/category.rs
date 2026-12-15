use gpui::Action;
use ui::IconName;

use crate::ShowThreads;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Category {
    #[default]
    Threads,
}

impl Category {
    pub const ALL: &[Category] = &[Category::Threads];

    pub fn label(self) -> &'static str {
        match self {
            Category::Threads => "Threads",
        }
    }

    pub fn icon(self) -> IconName {
        match self {
            Category::Threads => IconName::ChatRound,
        }
    }

    pub fn action(self) -> Box<dyn Action> {
        match self {
            Category::Threads => Box::new(ShowThreads),
        }
    }

    // Saved in `device.json`; don't rename.
    pub fn id(self) -> &'static str {
        match self {
            Category::Threads => "threads",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|category| category.id() == id)
    }
}
