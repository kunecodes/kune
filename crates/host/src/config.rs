use identity::Identity;

pub struct HostConfig {
    pub identity: Identity,
}

impl HostConfig {
    pub fn new(identity: Identity) -> Self {
        Self { identity }
    }
}
