mod error;
mod host_link;
mod noise;
mod socket;
pub mod xeddsa;

pub use error::LinkError;
pub use host_link::{
    HANDSHAKE_TIMEOUT, HostLink, HostTarget, LocalDevice, connect_to_host, connect_to_host_within,
};
pub use noise::{Handshake, Session};
pub use socket::{Keepalive, LOGIN_TIMEOUT, Socket};

#[cfg(feature = "test-support")]
mod test_relay;
#[cfg(feature = "test-support")]
pub use test_relay::TestRelay;
