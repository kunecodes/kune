use std::{io, path::Path, sync::Arc};

use interprocess::local_socket::{ListenerOptions, Name, tokio::prelude::*};
use serde::{Serialize, de::DeserializeOwned};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::mpsc,
};

pub use interprocess::local_socket::tokio::{Listener, Stream};

const CHANNEL_CAPACITY: usize = 256;

pub fn socket_name(path: &Path) -> io::Result<Name<'static>> {
    #[cfg(windows)]
    {
        use interprocess::local_socket::GenericNamespaced;
        // Pipe names are machine-wide and can't contain `\`, so derive one from the path to
        // keep users and dev/release builds apart.
        let path = path.to_string_lossy().replace('\\', "/");
        format!("kune:{path}").to_ns_name::<GenericNamespaced>()
    }
    #[cfg(not(windows))]
    {
        use interprocess::local_socket::GenericFilePath;
        path.to_path_buf().to_fs_name::<GenericFilePath>()
    }
}

// Needs a tokio runtime. Replaces a stale socket file, so call it only while holding whatever
// lock makes this the one listener.
pub fn listen(path: &Path) -> io::Result<Listener> {
    ListenerOptions::new()
        .name(socket_name(path)?)
        .try_overwrite(true)
        .create_tokio()
}

pub async fn accept(listener: &Listener) -> io::Result<Stream> {
    listener.accept().await
}

pub async fn connect(path: &Path) -> io::Result<Stream> {
    Stream::connect(socket_name(path)?).await
}

// Ends when either side closes, or when `until` finishes.
pub fn spawn_pump<Out, In>(
    stream: Stream,
    outgoing: mpsc::Receiver<Out>,
    incoming: mpsc::Sender<In>,
    until: impl Future<Output = ()> + Send + 'static,
) where
    Out: Serialize + Send + 'static,
    In: DeserializeOwned + Send + 'static,
{
    let stream = Arc::new(stream);
    tokio::spawn(async move {
        let _close = Close(&stream);
        tokio::select! {
            _ = write_loop(&stream, outgoing) => {}
            _ = read_loop(&stream, incoming) => {}
            _ = until => {}
        }
    });
}

pub async fn connect_channels<Out, In>(
    path: &Path,
) -> io::Result<(mpsc::Sender<Out>, mpsc::Receiver<In>)>
where
    Out: Serialize + Send + 'static,
    In: DeserializeOwned + Send + 'static,
{
    let stream = connect(path).await?;
    let (out_tx, out_rx) = mpsc::channel(CHANNEL_CAPACITY);
    let (in_tx, in_rx) = mpsc::channel(CHANNEL_CAPACITY);
    spawn_pump(stream, out_rx, in_tx, std::future::pending());
    Ok((out_tx, in_rx))
}

async fn write_loop<Out: Serialize>(stream: &Stream, mut outgoing: mpsc::Receiver<Out>) {
    let mut send = stream;
    while let Some(message) = outgoing.recv().await {
        let mut next = Some(message);
        while let Some(message) = next {
            if let Some(frame) = frame(&message)
                && send.write_all(&frame).await.is_err()
            {
                return;
            }
            next = outgoing.try_recv().ok();
        }
        if flush(stream).await.is_err() {
            return;
        }
    }
}

// A Windows pipe dropped with unflushed writes is handed to a pool that waits for the peer to
// read them, and the peer never sees it close. `AsyncWrite::flush` doesn't flush a local
// socket, so flush the pipe itself once the queue drains, and on close drop what's unread.
async fn flush(stream: &Stream) -> io::Result<()> {
    #[cfg(windows)]
    {
        let Stream::NamedPipe(pipe) = stream;
        pipe.inner().flush().await
    }
    #[cfg(not(windows))]
    {
        let _ = stream;
        Ok(())
    }
}

struct Close<'a>(&'a Stream);

impl Drop for Close<'_> {
    fn drop(&mut self) {
        #[cfg(windows)]
        {
            let Stream::NamedPipe(pipe) = self.0;
            pipe.inner().assume_flushed();
        }
    }
}

fn frame<Out: Serialize>(message: &Out) -> Option<Vec<u8>> {
    match protocol::encode(message) {
        Ok(bytes) => {
            let mut frame = (bytes.len() as u32).to_be_bytes().to_vec();
            frame.extend(bytes);
            Some(frame)
        }
        Err(error) => {
            tracing::warn!(%error, "dropped a message that wouldn't encode");
            None
        }
    }
}

async fn read_loop<In: DeserializeOwned>(stream: &Stream, incoming: mpsc::Sender<In>) {
    let mut recv = stream;
    let mut buf = Vec::new();
    loop {
        let mut len = [0; 4];
        if recv.read_exact(&mut len).await.is_err() {
            return;
        }
        let len = u32::from_be_bytes(len) as usize;
        if len > protocol::MAX_FRAME {
            tracing::warn!(len, "closing a local connection over the frame limit");
            return;
        }
        buf.resize(len, 0);
        if recv.read_exact(&mut buf).await.is_err() {
            return;
        }
        match protocol::decode(&buf) {
            Ok(message) => {
                if incoming.send(message).await.is_err() {
                    return;
                }
            }
            Err(error) => {
                tracing::warn!(%error, "closing a local connection that sent garbage");
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use protocol::{ClientMessage, HostMessage};

    use super::*;

    #[tokio::test(flavor = "multi_thread")]
    async fn messages_cross_both_ways_and_closing_ends_the_other_side() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.sock");
        let listener = listen(&path).unwrap();
        let (to_host, mut from_client) = mpsc::channel(8);
        let (to_client, from_host) = mpsc::channel(8);
        let server = tokio::spawn(async move {
            let stream = accept(&listener).await.unwrap();
            spawn_pump::<HostMessage, ClientMessage>(
                stream,
                from_host,
                to_host,
                std::future::pending(),
            );
        });
        let (tx, mut rx) = connect_channels::<ClientMessage, HostMessage>(&path)
            .await
            .unwrap();
        server.await.unwrap();

        tx.send(ClientMessage::Ping).await.unwrap();
        assert!(matches!(
            from_client.recv().await,
            Some(ClientMessage::Ping)
        ));
        to_client.send(HostMessage::Pong).await.unwrap();
        assert!(matches!(rx.recv().await, Some(HostMessage::Pong)));

        drop(to_client);
        assert!(rx.recv().await.is_none());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn connecting_without_a_listener_fails() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nobody.sock");
        assert!(
            connect_channels::<ClientMessage, HostMessage>(&path)
                .await
                .is_err()
        );
    }
}
