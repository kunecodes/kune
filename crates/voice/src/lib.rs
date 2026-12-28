mod corrector;
mod microphone;
mod model;
mod pauses;
mod permission;
mod recognizer;
mod voice;

pub use microphone::{BARS, Levels, Microphones};
pub use model::SIZE;
#[cfg(feature = "test-support")]
pub use voice::{Fake, init_fake};
pub use voice::{Listening, Model, Voice, init};

// Where the system's settings let Kune use the microphone.
#[cfg(target_os = "macos")]
pub const PERMISSION_SETTINGS: Option<&str> =
    Some("x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone");
#[cfg(target_os = "windows")]
pub const PERMISSION_SETTINGS: Option<&str> = Some("ms-settings:privacy-microphone");
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub const PERMISSION_SETTINGS: Option<&str> = None;

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum VoiceError {
    #[error("No microphone found")]
    NoMicrophone,
    #[error("Kune isn't allowed to use the microphone")]
    Denied,
    #[error("Couldn't use the microphone: {0}")]
    Microphone(String),
    #[error("The speech model didn't load. Remove it in Settings and download it again")]
    Model,
    #[error("Couldn't download it: {0}")]
    Network(String),
    #[error("Couldn't save it: {0}")]
    Disk(String),
    #[error("The download was damaged, try again")]
    Damaged,
    #[error("Cancelled")]
    Cancelled,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Heard {
    // Everything said since listening began. Later ones can change earlier words.
    Text(String),
    // The user paused, with `Listening::split` or `cut`. What's said next starts from nothing.
    Said(Said),
    // The last one, once `Listening::finish` has let the last words out.
    Done(String),
    // The chosen microphone isn't there, so it's this one.
    Fallback { chosen: String, used: String },
    // Whether nothing at all comes from the microphone, as when it's muted.
    Silent(bool),
    // It's over.
    Failed(VoiceError),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Said {
    Message(String),
    // Only that, however it's put.
    Stop,
    // Nothing, or only a sound like "um".
    Nothing,
}
