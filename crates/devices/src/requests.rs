use std::time::{Duration, Instant};

use protocol::relay::{DirectoryDevice, PairingCode};
use tokio::sync::oneshot;

// How long after a request left the screen another one could still be taken for it.
const MISTAKABLE: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct RequestId(u64);

pub struct IncomingRequest<'a> {
    pub id: RequestId,
    pub device: &'a DirectoryDevice,
    // `None` until it's opened; only then can it be approved.
    pub code: Option<PairingCode>,
}

// Devices waiting for the user, oldest first. A hacked relay picks when a request comes and
// goes, so it could swap one the user checked for its own just before they approve. A
// request that follows another is closed until the user opens it.
#[derive(Default)]
pub(crate) struct Requests {
    list: Vec<Request>,
    next: u64,
    last_left: Option<Instant>,
}

// A `PairingRequest` waits in its own task, so it's dropped (and leaves this list) when the
// device stops waiting.
struct Request {
    id: RequestId,
    device: DirectoryDevice,
    code: PairingCode,
    opened: bool,
    answer: oneshot::Sender<bool>,
}

impl Requests {
    pub fn iter(&self) -> impl Iterator<Item = IncomingRequest<'_>> {
        self.list.iter().map(|request| IncomingRequest {
            id: request.id,
            device: &request.device,
            code: request.opened.then_some(request.code),
        })
    }

    // One request per device: a newer one replaces it, and the older expires.
    pub fn add(
        &mut self,
        device: DirectoryDevice,
        code: PairingCode,
        now: Instant,
    ) -> (RequestId, oneshot::Receiver<bool>) {
        let opened = self.list.is_empty()
            && (self.last_left).is_none_or(|left| now.duration_since(left) >= MISTAKABLE);
        self.next += 1;
        let id = RequestId(self.next);
        let (answer, answered) = oneshot::channel();
        self.list.retain(|request| request.device.id != device.id);
        self.list.push(Request {
            id,
            device,
            code,
            opened,
            answer,
        });
        (id, answered)
    }

    pub fn open(&mut self, id: RequestId) {
        if let Some(request) = self.list.iter_mut().find(|request| request.id == id) {
            request.opened = true;
        }
    }

    pub fn answer(&mut self, id: RequestId, approve: bool, now: Instant) {
        let answered = |request: &Request| request.id == id && (request.opened || !approve);
        if let Some(index) = self.list.iter().position(answered) {
            let _ = self.list.remove(index).answer.send(approve);
            self.last_left = Some(now);
        }
    }

    pub fn remove(&mut self, id: RequestId, now: Instant) {
        if let Some(index) = self.list.iter().position(|request| request.id == id) {
            self.list.remove(index);
            self.last_left = Some(now);
        }
    }

    pub fn clear(&mut self, now: Instant) {
        if !self.list.is_empty() {
            self.list.clear();
            self.last_left = Some(now);
        }
    }
}

#[cfg(test)]
mod tests {
    use protocol::{DeviceId, PublicKey, Timestamp, relay::PairingNonce};
    use uuid::Uuid;

    use super::*;

    fn device(n: u8) -> DirectoryDevice {
        DirectoryDevice {
            id: DeviceId::from_uuid(Uuid::from_u128(n.into())),
            name: "Laptop".into(),
            platform: "macos".into(),
            version: "0.1.0".into(),
            public_key: PublicKey::from_bytes([n; 32]),
            created_at: Timestamp(1),
            last_seen_at: Timestamp(1),
            accepts_remote: false,
            online: true,
        }
    }

    fn code(n: u8) -> PairingCode {
        let nonce = PairingNonce::from_bytes([n; 32]);
        PairingCode::new(&[], &nonce, &nonce)
    }

    fn codes(requests: &Requests) -> Vec<Option<PairingCode>> {
        requests.iter().map(|request| request.code).collect()
    }

    #[test]
    fn a_replacement_must_be_opened_before_its_approved() {
        let now = Instant::now();
        let mut requests = Requests::default();
        let (first, mut first_answer) = requests.add(device(1), code(1), now);
        assert_eq!(codes(&requests), [Some(code(1))]);

        let (second, mut second_answer) = requests.add(device(1), code(2), now);
        assert_eq!(codes(&requests), [None]);
        // A click meant for the first, and one on the second before it's opened.
        requests.answer(first, true, now);
        requests.answer(second, true, now);
        assert_eq!(
            first_answer.try_recv(),
            Err(oneshot::error::TryRecvError::Closed)
        );
        assert_eq!(
            second_answer.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        );

        requests.open(second);
        assert_eq!(codes(&requests), [Some(code(2))]);
        requests.answer(second, true, now);
        assert_eq!(second_answer.try_recv(), Ok(true));
        assert_eq!(requests.iter().count(), 0);
    }

    #[test]
    fn a_closed_request_can_be_denied() {
        let now = Instant::now();
        let mut requests = Requests::default();
        let _first = requests.add(device(1), code(1), now);
        let (second, mut answer) = requests.add(device(1), code(2), now);
        requests.answer(second, false, now);
        assert_eq!(answer.try_recv(), Ok(false));
    }

    #[test]
    fn a_request_that_takes_anothers_place_starts_closed() {
        let now = Instant::now();
        let mut requests = Requests::default();
        let (first, _first) = requests.add(device(1), code(1), now);
        let (queued, _queued) = requests.add(device(2), code(2), now);
        assert_eq!(codes(&requests), [Some(code(1)), None]);
        requests.remove(first, now);
        assert_eq!(codes(&requests), [None]);
        requests.remove(queued, now);

        let (soon, _soon) = requests.add(device(3), code(3), now + MISTAKABLE / 2);
        assert_eq!(codes(&requests), [None]);
        requests.remove(soon, now);
        let _later = requests.add(device(3), code(4), now + MISTAKABLE);
        assert_eq!(codes(&requests), [Some(code(4))]);
    }
}
