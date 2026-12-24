mod error;
mod handoff;
mod install;
mod manifest;
mod release;
mod source;
mod updater;

pub use error::UpdateError;
pub use handoff::{Baton, Predecessor, Stand, Successor};
pub use install::Swapped;
pub use release::{Release, build_channel};
pub use semver::Version;
pub use updater::{Job, Updater, UpdaterEvent, When, init, working};
