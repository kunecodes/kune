use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use futures::{FutureExt, future::BoxFuture};
use protocol::{
    DeviceId, ProtocolVersion, Timestamp,
    relay::{DenyReason, DirectoryDevice, PairingCode},
};
use tokio::sync::{mpsc, oneshot};

use crate::{
    Connection,
    trust::{Trust, TrustedController},
};

const APPROVAL_TIMEOUT: Duration = Duration::from_secs(120);
const DECLINED_BLOCK: Duration = Duration::from_secs(5 * 60);
// Every attempt gives someone in the middle one guess at the code the controller shows, and
// a hacked relay can make up devices, so the cap is for all of them together.
const PAIRING_ATTEMPTS: usize = 5;
const PAIRING_WINDOW: Duration = Duration::from_secs(5 * 60);

// A device asking to control this one, once its handshake is done and its key matches the
// account's directory.
#[derive(Clone, Debug)]
pub struct Peer {
    pub device: DirectoryDevice,
    // When the account last revoked this exact key, if it has.
    pub revoked_at: Option<Timestamp>,
    pub app_version: String,
    pub protocol: ProtocolVersion,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Admission {
    Admitted,
    PairingRequired,
    Denied(DenyReason),
}

// Decides who may control this device, and connects them to its host.
pub trait Gatekeeper: Send + Sync + 'static {
    fn open(&self, peer: &Peer) -> BoxFuture<'static, Admission>;
    // After `PairingRequired`, when the peer asks to pair and before it can learn the code.
    fn start_pairing(&self, peer: &Peer) -> Result<(), DenyReason>;
    // `code` is what both screens show: `Ok` once the user approved.
    fn pair(&self, peer: &Peer, code: PairingCode) -> BoxFuture<'static, Result<(), DenyReason>>;
    fn connect(&self, peer: &Peer) -> Connection;
}

// A device waiting for the user to approve it. Dropping it without an answer lets it expire.
pub struct PairingRequest {
    pub device: DirectoryDevice,
    pub code: PairingCode,
    reply: oneshot::Sender<bool>,
}

impl PairingRequest {
    pub fn approve(self) {
        let _ = self.reply.send(true);
    }

    pub fn deny(self) {
        let _ = self.reply.send(false);
    }

    // Resolves once the device stopped waiting: it timed out or went away.
    pub async fn expired(&mut self) {
        self.reply.closed().await
    }
}

// The gatekeeper backed by `Trust`: incoming connections must be on, and the device paired
// with the key it holds, after any revocation of that key. Anyone else is asked to pair,
// which the user approves through `PairingRequest`s.
pub struct TrustGate {
    trust: Arc<Trust>,
    requests: mpsc::UnboundedSender<PairingRequest>,
    connect: Box<dyn Fn(&Peer) -> Connection + Send + Sync>,
    declined: Arc<Mutex<HashMap<DeviceId, Instant>>>,
    attempts: Mutex<VecDeque<Instant>>,
    approval_timeout: Duration,
}

impl TrustGate {
    pub fn new(
        trust: Arc<Trust>,
        connect: impl Fn(&Peer) -> Connection + Send + Sync + 'static,
    ) -> (Self, mpsc::UnboundedReceiver<PairingRequest>) {
        let (requests, rx) = mpsc::unbounded_channel();
        let gate = Self {
            trust,
            requests,
            connect: Box::new(connect),
            declined: Arc::default(),
            attempts: Mutex::default(),
            approval_timeout: APPROVAL_TIMEOUT,
        };
        (gate, rx)
    }

    pub fn with_approval_timeout(mut self, timeout: Duration) -> Self {
        self.approval_timeout = timeout;
        self
    }

    fn declined_recently(&self, device: DeviceId) -> bool {
        let mut declined = self.declined.lock().unwrap_or_else(|e| e.into_inner());
        declined.retain(|_, at| at.elapsed() < DECLINED_BLOCK);
        declined.contains_key(&device)
    }
}

impl Gatekeeper for TrustGate {
    fn open(&self, peer: &Peer) -> BoxFuture<'static, Admission> {
        let state = self.trust.state();
        let device = &peer.device;
        let admission = if !state.accept_incoming {
            Admission::Denied(DenyReason::IncomingDisabled)
        } else if let Some(controller) = state.controller(device.id, device.public_key) {
            // The account revoked this key since it was approved: removed and signed in
            // again. It has to pair again.
            if peer
                .revoked_at
                .is_some_and(|at| at >= controller.approved_at)
            {
                if let Err(error) = self.trust.revoke(device.id) {
                    tracing::error!(%error, "couldn't drop a revoked controller's trust");
                }
                Admission::PairingRequired
            } else {
                if let Err(error) = self.trust.connected(device.id) {
                    tracing::warn!(%error, "couldn't note when a controller connected");
                }
                Admission::Admitted
            }
        } else if self.declined_recently(device.id) {
            Admission::Denied(DenyReason::RateLimited)
        } else {
            Admission::PairingRequired
        };
        async move { admission }.boxed()
    }

    fn start_pairing(&self, _peer: &Peer) -> Result<(), DenyReason> {
        let mut attempts = self.attempts.lock().unwrap_or_else(|e| e.into_inner());
        attempts.retain(|at| at.elapsed() < PAIRING_WINDOW);
        if attempts.len() >= PAIRING_ATTEMPTS {
            return Err(DenyReason::RateLimited);
        }
        attempts.push_back(Instant::now());
        Ok(())
    }

    fn pair(&self, peer: &Peer, code: PairingCode) -> BoxFuture<'static, Result<(), DenyReason>> {
        let (reply, answer) = oneshot::channel();
        let request = PairingRequest {
            device: peer.device.clone(),
            code,
            reply,
        };
        if self.requests.send(request).is_err() {
            return async { Err(DenyReason::IncomingDisabled) }.boxed();
        }
        let trust = self.trust.clone();
        let declined = self.declined.clone();
        let timeout = self.approval_timeout;
        let peer = peer.clone();
        async move {
            match tokio::time::timeout(timeout, answer).await {
                Ok(Ok(true)) => {
                    // After any revocation of this key, even with this clock behind the server's.
                    let now = Timestamp::now();
                    let approved_at = peer
                        .revoked_at
                        .map_or(now, |at| now.max(Timestamp(at.0 + 1)));
                    let controller = TrustedController {
                        device_id: peer.device.id,
                        public_key: peer.device.public_key,
                        name: peer.device.name,
                        platform: peer.device.platform,
                        approved_at,
                        last_connected_at: Some(now),
                    };
                    trust.trust(controller).map_err(|error| {
                        tracing::error!(%error, "couldn't save an approved controller");
                        DenyReason::Unknown
                    })
                }
                Ok(Ok(false)) => {
                    declined
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(peer.device.id, Instant::now());
                    Err(DenyReason::Declined)
                }
                Ok(Err(_)) | Err(_) => Err(DenyReason::Expired),
            }
        }
        .boxed()
    }

    fn connect(&self, peer: &Peer) -> Connection {
        (self.connect)(peer)
    }
}
