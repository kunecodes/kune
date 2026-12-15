# local_link

Protocol messages between two processes on this device, over a local socket (`interprocess`: a Unix domain socket, or a named pipe on Windows). The host serves it while it runs as [`kune-host`](kune_host.md) (`Host::listen_locally`, see [host](host.md#api)); the app's `client::LocalTransport` connects to it ([client](client.md#localtransport)). No GPUI; async code runs on tokio.

## API

- `socket_name(path) -> io::Result<Name>`: the socket at `path`. On Windows, where pipe names are machine-wide and can't contain `\`, the name is `kune:` plus the path with `/`s, so users and dev / release builds stay apart.
- `listen(path) -> io::Result<Listener>`: needs a tokio runtime. Replaces a stale socket file, so call it only while holding whatever lock makes this the one listener (the host's database lock).
- `accept(&listener)`, `connect(path)`: one `Stream` each.
- `spawn_pump(stream, outgoing, incoming, until)`: a task on the current runtime moving messages between the stream and a pair of `mpsc` channels until either side closes or `until` finishes. Out and in are any serde types (`HostMessage` / `ClientMessage`, or the other way round).
- `connect_channels::<Out, In>(path) -> io::Result<(Sender<Out>, Receiver<In>)>`: `connect`, then a pump with channels of 256, running until either side closes.

## Framing

Each message is a big-endian `u32` length, then the `protocol` codec's JSON (`encode` / `decode`, at most `MAX_FRAME`). A frame over the limit or one that won't decode closes the connection; a message that won't encode is dropped with a warning.

## Windows pipes

- A pipe dropped with unflushed writes goes to `interprocess`'s linger pool, which waits for the peer to read them, and the peer never sees it close. `AsyncWrite::flush` doesn't flush a local socket, so the pump flushes the pipe itself whenever its outgoing queue drains, and marks it flushed as it closes (dropping what the peer hasn't read).
- A pipe dropped together with its tokio runtime stays open, since its cancelled read never completes. Whoever owns the runtime should end the pumps first; that's what `until` is for (the host closes its local connections before its runtime stops).

## Tests

- messages crossing both ways, and dropping one side's sender closing the other side's receiver
- connecting with nothing listening failing

Integration with the host and client is tested there ([host](host.md#tests), [client](client.md#tests)).

## Dependencies

- `interprocess` (`tokio`), [`protocol`](protocol.md), `serde`, `tokio` (`sync`, `io-util`, `rt`, `macros`), `tracing`
- Dev: `tempfile`, `tokio` (`rt-multi-thread`)
