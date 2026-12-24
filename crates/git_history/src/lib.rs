mod changes;
mod commits;
mod details;
mod files;
mod graph;
mod links;
mod repositories;
#[cfg(test)]
mod tests;
mod view;

pub use changes::ChangesView;
pub use view::{Ask, HistoryEvent, HistoryView};
