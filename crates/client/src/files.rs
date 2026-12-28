use gpui::EventEmitter;
use protocol::{FileMatch, FileRoot};

// From `Client::search_files`.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct FileMatches {
    pub matches: Vec<FileMatch>,
    pub truncated: bool,
    pub incomplete: bool,
}

// From `Client::read_file`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileText {
    // In bytes.
    pub size: u64,
    // `None` if it isn't text, or too large to send.
    pub text: Option<String>,
    // What `Client::write_file` writes over, `None` if it can't.
    pub version: Option<String>,
}

// From `Client::watch_files`: emits `FilesChanged` whenever the host reports changes, and a
// `rescan` after every reconnect.
pub struct FileWatch {
    root: FileRoot,
}

// Paths are relative to the root, with `/` between names. `rescan`: anything shown may be stale.
#[derive(Clone, Debug)]
pub struct FilesChanged {
    pub paths: Vec<String>,
    pub rescan: bool,
}

impl EventEmitter<FilesChanged> for FileWatch {}

impl FileWatch {
    pub(crate) fn new(root: FileRoot) -> Self {
        Self { root }
    }

    pub fn root(&self) -> FileRoot {
        self.root
    }
}
