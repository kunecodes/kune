use identity::Identity;

/// Everything the host needs from outside. The app fills it from its settings; the host never
/// reads the `settings` crate, so it can run without GPUI.
pub struct HostConfig {
    pub identity: Identity,
}

impl HostConfig {
    pub fn new(identity: Identity) -> Self {
        Self { identity }
    }
}
