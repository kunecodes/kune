mod model;
mod view;

pub use model::{Diff, Highlighting, Highlights, Hunk, Line, LineKind, differs, line_changes};
pub use view::DiffView;
