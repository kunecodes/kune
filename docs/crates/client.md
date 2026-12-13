# client

The one layer between the GPUI views and the host. It does the handshake, sends requests and matches up their replies, and keeps the host and thread states current with `protocol`'s reducer, exposing them as GPUI entities that notify on change. Views never touch channels, the host or processes.

It depends on `protocol` and GPUI, not on `host`: a remote client won't embed a host, so the glue between the two lives in the `kune` binary. It's GPUI-only on purpose; a web or mobile client would be written in another language anyway.

`tokio` is only used for its `sync` channels, which don't need a tokio runtime, so everything runs on GPUI's executor.

## Modules

| Module | Contents |
| --- | --- |
| `transport` | The client's end of a connection |
| `client` | The handshake and request/reply matching |
| `host_store` | The host state as a GPUI entity |
| `thread_store` | A thread's state as a GPUI entity |
| `error` | `TransportError` |

## Transport

- `Connection { tx: mpsc::Sender<ClientMessage>, rx: mpsc::Receiver<HostMessage> }`: the same shape as `host::Connection`, so the in-process transport (in the `kune` binary, which is the only crate that knows both) just moves the fields across.
- `Transport: 'static` with `connect(&self) -> BoxFuture<'static, Result<Connection, TransportError>>`. Transports that need framing, encoding or Noise encryption (a local socket, WebSocket, the relay) do it all inside `connect` and hand back the same pair of channels, so nothing past the transport changes.
- `TransportError::Io` for when the host can't be reached.
