//! The per-subscription tasks: each sends its stream's catch-up, then live events, until the
//! client goes away or the stream ends.

use protocol::{HostMessage, Seq, ThreadId};
use tokio::sync::broadcast::error::RecvError;

use super::{Closed, Outbox};
use crate::{
    host::HostSender,
    subscription::{CatchUp, Subscription, ThreadUpdate},
};

/// A subscriber that falls behind the broadcast gets a fresh snapshot.
pub(super) async fn host(
    host: HostSender,
    outbox: Outbox,
    mut since: Option<Seq>,
) -> Result<(), Closed> {
    while let Some(Subscription { catch_up, mut live }) = host.subscribe_host(since).await {
        match catch_up {
            CatchUp::Snapshot(state) => outbox.send(HostMessage::HostSnapshot { state }).await?,
            CatchUp::Replay(events) => {
                for (seq, event) in events {
                    outbox.send(HostMessage::HostEvent { seq, event }).await?;
                }
            }
        }
        loop {
            match live.recv().await {
                Ok((seq, event)) => outbox.send(HostMessage::HostEvent { seq, event }).await?,
                Err(RecvError::Lagged(missed)) => {
                    tracing::warn!(missed, "client fell behind on host events");
                    since = None;
                    break;
                }
                Err(RecvError::Closed) => return Ok(()),
            }
        }
    }
    Ok(())
}

/// Like `host`, for one thread's events and deltas. If the thread's actor stops (it went idle,
/// or the host replaced it), resubscribes from the last event sent, which starts a new actor;
/// this ends once the thread is gone.
pub(super) async fn thread(
    host: HostSender,
    outbox: Outbox,
    thread_id: ThreadId,
    mut since: Option<Seq>,
) -> Result<(), Closed> {
    let thread_event = |seq, event| HostMessage::ThreadEvent {
        thread_id,
        seq,
        event,
    };
    while let Some(Subscription { catch_up, mut live }) =
        host.subscribe_thread(thread_id, since).await
    {
        match catch_up {
            CatchUp::Snapshot(state) => {
                since = Some(state.seq);
                outbox
                    .send(HostMessage::ThreadSnapshot { thread_id, state })
                    .await?;
            }
            CatchUp::Replay(events) => {
                for (seq, event) in events {
                    since = Some(seq);
                    outbox.send(thread_event(seq, event)).await?;
                }
            }
        }
        loop {
            match live.recv().await {
                Ok(ThreadUpdate::Event { seq, event }) => {
                    since = Some(seq);
                    outbox.send(thread_event(seq, event)).await?;
                }
                Ok(ThreadUpdate::Delta(delta)) => {
                    outbox
                        .send(HostMessage::ThreadDelta { thread_id, delta })
                        .await?;
                }
                Err(RecvError::Lagged(missed)) => {
                    tracing::warn!(?thread_id, missed, "client fell behind on thread updates");
                    since = None;
                    break;
                }
                Err(RecvError::Closed) => break,
            }
        }
    }
    Ok(())
}
