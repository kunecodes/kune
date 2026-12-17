use std::collections::HashMap;

use protocol::{
    DeviceId,
    relay::{ChannelId, FrameKind, RelayFrame},
};
use tokio::sync::mpsc;

use crate::channel::Frame;

const FRAMES_PER_CHANNEL: usize = 256;
pub(crate) const INCOMING_PER_PEER: usize = 16;
pub(crate) const INCOMING_TOTAL: usize = 64;

// A channel from either end: A→B channel 7 and B→A channel 7 are different channels.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct Key {
    peer: DeviceId,
    channel: ChannelId,
    we_initiated: bool,
}

pub(crate) enum Routed {
    Delivered,
    Dropped,
    // A handshake this device won't take: not accepting, or over the channel limits.
    Refused,
    // A handshake opening a channel to this device.
    Incoming(Frame, mpsc::Receiver<Frame>),
}

#[derive(Default)]
pub(crate) struct Mux {
    channels: HashMap<Key, mpsc::Sender<Frame>>,
}

impl Mux {
    pub fn open(&mut self, peer: DeviceId, channel: ChannelId) -> mpsc::Receiver<Frame> {
        let (tx, rx) = mpsc::channel(FRAMES_PER_CHANNEL);
        let key = Key {
            peer,
            channel,
            we_initiated: true,
        };
        self.channels.insert(key, tx);
        rx
    }

    pub fn route(&mut self, frame: RelayFrame, accepting: bool) -> Routed {
        let key = Key {
            peer: frame.peer,
            channel: frame.channel,
            we_initiated: !frame.initiator,
        };
        let incoming = Frame {
            kind: frame.kind,
            payload: frame.payload,
        };
        if let Some(tx) = self.channels.get(&key) {
            // A channel that can't keep up has lost a frame, and with it its nonces: it's dead.
            if incoming.kind == FrameKind::Abort || tx.try_send(incoming).is_err() {
                self.channels.remove(&key);
                return Routed::Dropped;
            }
            return Routed::Delivered;
        }
        // Anything else for an unknown channel is left over from an older one.
        if incoming.kind != FrameKind::Handshake || !frame.initiator {
            return Routed::Dropped;
        }
        if !accepting {
            return Routed::Refused;
        }
        self.prune();
        let incoming_from = |peer: Option<DeviceId>| {
            self.channels
                .keys()
                .filter(|key| !key.we_initiated && peer.is_none_or(|peer| key.peer == peer))
                .count()
        };
        if incoming_from(Some(key.peer)) >= INCOMING_PER_PEER
            || incoming_from(None) >= INCOMING_TOTAL
        {
            return Routed::Refused;
        }
        let (tx, rx) = mpsc::channel(FRAMES_PER_CHANNEL);
        self.channels.insert(key, tx);
        Routed::Incoming(incoming, rx)
    }

    pub fn close_peer(&mut self, peer: DeviceId) {
        self.channels.retain(|key, _| key.peer != peer);
    }

    // One direction only: `peer`'s (or every device's) channels that this device opened, or
    // that they opened to it.
    pub fn close(&mut self, peer: Option<DeviceId>, we_initiated: bool) {
        self.channels.retain(|key, _| {
            key.we_initiated != we_initiated || peer.is_some_and(|peer| key.peer != peer)
        });
    }

    pub fn close_channel(&mut self, peer: DeviceId, channel: ChannelId) {
        self.channels
            .retain(|key, _| key.peer != peer || key.channel != channel);
    }

    pub fn clear(&mut self) {
        self.channels.clear();
    }

    fn prune(&mut self) {
        self.channels.retain(|_, tx| !tx.is_closed());
    }
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::*;

    fn frame(peer: u128, channel: u64, kind: FrameKind, initiator: bool) -> RelayFrame {
        RelayFrame {
            kind,
            initiator,
            peer: DeviceId::from_uuid(Uuid::from_u128(peer)),
            channel: ChannelId::from_u64(channel),
            payload: Vec::new(),
        }
    }

    #[test]
    fn only_a_handshake_opens_a_channel() {
        let mut mux = Mux::default();
        assert!(matches!(
            mux.route(frame(1, 7, FrameKind::Final, true), true),
            Routed::Dropped
        ));
        assert!(matches!(
            mux.route(frame(1, 7, FrameKind::Handshake, false), true),
            Routed::Dropped
        ));
        let Routed::Incoming(first, mut rx) =
            mux.route(frame(1, 7, FrameKind::Handshake, true), true)
        else {
            panic!("expected a new channel");
        };
        assert_eq!(first.kind, FrameKind::Handshake);
        assert!(matches!(
            mux.route(frame(1, 7, FrameKind::Final, true), true),
            Routed::Delivered
        ));
        assert_eq!(rx.try_recv().unwrap().kind, FrameKind::Final);
    }

    #[test]
    fn each_direction_is_its_own_channel() {
        let mut mux = Mux::default();
        let peer = DeviceId::from_uuid(Uuid::from_u128(1));
        let mut ours = mux.open(peer, ChannelId::from_u64(7));
        let Routed::Incoming(_, mut theirs) =
            mux.route(frame(1, 7, FrameKind::Handshake, true), true)
        else {
            panic!("expected a new channel");
        };
        assert!(matches!(
            mux.route(frame(1, 7, FrameKind::Handshake, false), true),
            Routed::Delivered
        ));
        assert_eq!(ours.try_recv().unwrap().kind, FrameKind::Handshake);
        assert!(theirs.try_recv().is_err());
    }

    #[test]
    fn abort_and_closing_a_peer_drop_its_channels() {
        let mut mux = Mux::default();
        let Routed::Incoming(..) = mux.route(frame(1, 7, FrameKind::Handshake, true), true) else {
            panic!("expected a new channel");
        };
        assert!(matches!(
            mux.route(frame(1, 7, FrameKind::Abort, true), true),
            Routed::Dropped
        ));
        assert!(matches!(
            mux.route(frame(1, 7, FrameKind::Final, true), true),
            Routed::Dropped
        ));

        let _rx = mux.open(
            DeviceId::from_uuid(Uuid::from_u128(2)),
            ChannelId::from_u64(8),
        );
        mux.close_peer(DeviceId::from_uuid(Uuid::from_u128(2)));
        assert!(matches!(
            mux.route(frame(2, 8, FrameKind::Final, false), true),
            Routed::Dropped
        ));
    }

    #[test]
    fn closing_one_direction_leaves_the_other() {
        let mut mux = Mux::default();
        let peer = DeviceId::from_uuid(Uuid::from_u128(1));
        let _ours = mux.open(peer, ChannelId::from_u64(7));
        let Routed::Incoming(_, _theirs) = mux.route(frame(1, 8, FrameKind::Handshake, true), true)
        else {
            panic!("expected a new channel");
        };
        mux.close(Some(peer), false);
        assert!(matches!(
            mux.route(frame(1, 8, FrameKind::Final, true), true),
            Routed::Dropped
        ));
        assert!(matches!(
            mux.route(frame(1, 7, FrameKind::Final, false), true),
            Routed::Delivered
        ));
        mux.close(None, true);
        assert!(matches!(
            mux.route(frame(1, 7, FrameKind::Final, false), true),
            Routed::Dropped
        ));
    }

    #[test]
    fn incoming_channels_are_capped() {
        let mut mux = Mux::default();
        assert!(matches!(
            mux.route(frame(1, 0, FrameKind::Handshake, true), false),
            Routed::Refused
        ));
        let mut open = Vec::new();
        for channel in 0..INCOMING_PER_PEER as u64 {
            let Routed::Incoming(_, rx) =
                mux.route(frame(1, channel, FrameKind::Handshake, true), true)
            else {
                panic!("expected a new channel");
            };
            open.push(rx);
        }
        assert!(matches!(
            mux.route(frame(1, 99, FrameKind::Handshake, true), true),
            Routed::Refused
        ));
        // A closed channel makes room.
        open.pop();
        let Routed::Incoming(_, rx) = mux.route(frame(1, 99, FrameKind::Handshake, true), true)
        else {
            panic!("expected room for a new channel");
        };
        open.push(rx);

        for peer in 2..(INCOMING_TOTAL / INCOMING_PER_PEER) as u128 + 1 {
            for channel in 0..INCOMING_PER_PEER as u64 {
                if let Routed::Incoming(_, rx) =
                    mux.route(frame(peer, channel, FrameKind::Handshake, true), true)
                {
                    open.push(rx);
                }
            }
        }
        assert!(matches!(
            mux.route(frame(50, 0, FrameKind::Handshake, true), true),
            Routed::Refused
        ));
    }
}
