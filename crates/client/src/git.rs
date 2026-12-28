use gpui::Context;
use protocol::{FileRoot, GitBranch, GitCommit, GitCommitFile, GitHead};

// From `Client::list_branches`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Branches {
    // `None` when the root isn't in a git repository.
    pub head: Option<GitHead>,
    pub branches: Vec<GitBranch>,
    // The repository's default one. `None` from a host that doesn't say.
    pub default: Option<String>,
}

// From `Client::list_commits`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Commits {
    pub commits: Vec<GitCommit>,
    pub more: bool,
}

// From `Client::commit_details`. `more`: not all of its files are here.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct CommitDetails {
    pub message: String,
    pub files: Vec<GitCommitFile>,
    pub more: bool,
}

// From `Client::changed_files` and `turn_changes`. `more`: not all of the files are here.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ChangedFiles {
    // Of the project's folder in the repository, where the files' paths start.
    pub prefix: String,
    pub files: Vec<GitCommitFile>,
    pub more: bool,
    // The branch they're compared with, for `ChangesScope::Branch`.
    pub base: Option<String>,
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

    // `None` until the host says.
    pub fn is_repository(&self) -> Option<bool> {
        self.head.as_ref().map(Option::is_some)
    }

    // Whether a worktree can be made of it, which takes a commit; `None` until the host says.
    pub fn has_commit(&self) -> Option<bool> {
        let head = self.head.as_ref()?.as_ref();
        Some(head.is_some_and(|head| head.commit.is_some()))
    }

    pub(crate) fn set_head(&mut self, head: Option<GitHead>, cx: &mut Context<Self>) {
        let head = Some(head);
        if self.head != head {
            self.head = head;
            cx.notify();
        }
    }
}
