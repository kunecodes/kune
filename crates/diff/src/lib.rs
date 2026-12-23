mod model;
mod view;

pub use model::{
    Change, Diff, Highlighting, Highlights, Hunk, Line, LineKind, changes, differs, line_changes,
};
pub use view::DiffView;
