use gpui::Context;
use protocol::{FileRoot, GitBranch, GitHead};

// From `Client::list_branches`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Branches {
    // `None` when the root isn't in a git repository.
    pub head: Option<GitHead>,
    pub branches: Vec<GitBranch>,
}

// From `Client::watch_git`: where the root's HEAD is, kept current by the host. Notifies when it
// changes.
pub struct GitWatch {
    root: FileRoot,
    head: Option<Option<GitHead>>,
}

impl GitWatch {
    pub(crate) fn new(root: FileRoot) -> Self {
        Self { root, head: None }
    }

    pub fn root(&self) -> FileRoot {
        self.root
    }

    // `None` until the host says, and when the root isn't in a git repository.
    pub fn head(&self) -> Option<&GitHead> {
        self.head.as_ref()?.as_ref()
    }

    pub(crate) fn set_head(&mut self, head: Option<GitHead>, cx: &mut Context<Self>) {
        let head = Some(head);
        if self.head != head {
            self.head = head;
            cx.notify();
        }
    }
}
