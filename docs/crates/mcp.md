# mcp

Kune's own MCP server, for the agents the [host](host.md) runs: the tools they call to ask Kune things (and, later, to act through it). No GPUI. It knows nothing of the host either: the host hands it a `Backend` to ask, and gives each agent session a `Grant`.

Streamable HTTP on the loopback with a bearer token per session, the protocol hand-rolled (`initialize`, `ping`, `tools/list`, `tools/call`; no SDK), so there's no extra process per session and nothing to install.

## API

```rust
let (server, listener) = mcp::bind()?;
runtime.spawn(listener.serve(backend));
let grant = server.grant(Origin { thread_id, session_id });
let endpoint: &Endpoint = grant.endpoint(); // url + token, for the agent's MCP config
drop(grant); // revokes the token
```

- `bind() -> io::Result<(Server, Listener)>`: binds `127.0.0.1` on a free port. Nothing is served until `Listener::serve(backend)` runs (an async fn, until the runtime stops), so the port can be known before what serves it exists.
- `Server` (cheap to clone): `url()` (`http://127.0.0.1:<port>/mcp`), `grant(origin) -> Grant`: a new 32-byte random token (hex) that speaks for `origin`.
- `Grant`: `endpoint()`. Dropping it revokes the token; requests with it get `401` from then on.
- `Endpoint { url, token }`, `authorization()` (`Bearer <token>`). Its `Debug` leaves the token out.
- `Origin { thread_id, session_id }`: who a grant speaks for, the session an agent runs in.
- `trait Backend: Send + Sync + 'static`: what the tools ask of the host: `device() -> Device { id, name }` (the host's own), `state() -> McpFuture<Option<HostState>>` (`None` once it's stopping), `thread(thread_id) -> McpFuture<Option<ThreadState>>` (a thread's events as they stand, streaming text included; `None` for a thread the host doesn't have, or once it's stopping); for delegation, `start_thread(origin, NewThread) -> McpFuture<Result<Thread, String>>` (a new thread in the caller's project, its prompt sent), `send_message(origin, thread_id, text) -> McpFuture<Result<(), String>>`, and `settle(thread_id, timeout) -> McpFuture<()>` (resolves once the thread isn't `Running`, or after `timeout`). The host decides whether the user approves first and how deep delegation goes; its errors are messages for the agent.
- `NewThread { harness, model, title, prompt, worktree }`: `harness` one the host has, `model` one of its models (checked by the tool).
- `NAME` (`"kune"`): what the agents' MCP config calls the server, so its tools are `mcp__kune__<tool>`.
- `TOOL_TIMEOUT` (600 s): how long one of Kune's tools may take, the longest the host waits for the user to approve plus room to answer. The host raises Codex's tool timeout for the server to it (Codex gives up after 60 s by default).

## HTTP

One `POST /mcp` per JSON-RPC message, answered with one `application/json` reply (`202` with no body for a notification or a response). No event stream and no session IDs: `GET` (and anything else) is `405`, other paths `404`. Bodies over 1 MiB are `413`, unreadable JSON a JSON-RPC parse error.

- A request with an `Origin` header, or a `Host` other than `127.0.0.1:<port>` / `localhost:<port>`, is `403`: agents send neither, and that keeps web pages in a browser out, DNS rebinding included.
- `Authorization: Bearer <token>` must be a live grant's (compared in constant time), else `401`.
- Each HTTP request (method, path, status) and JSON-RPC method is logged at `debug`.

## Protocol

- `initialize`: the version asked for if it's one of `2025-11-25`, `2025-06-18`, `2025-03-26`, `2024-11-05`, else the newest; `capabilities.tools`, `serverInfo` (`kune`, "Kune", the crate version) and short `instructions`.
- `ping`, `tools/list`, `tools/call`. An unknown tool is `-32602`, an unknown method `-32601`. A tool that fails answers a result with `isError` and the message as text, which the agent reads.
- A tool's result is its JSON pretty-printed as text plus the same as `structuredContent`.

## Tools

A tool gets `tools/call`'s `arguments` as `Args`: absent or null is `{}`, anything but an object is an `isError` result before the tool runs. `args.required::<T>(name)` and `args.optional::<T>(name)` deserialize one with serde, a null value counting as absent; a missing one (`missing argument: <name>`) or one that doesn't fit (`invalid argument <name>: <serde's error>`) is an `Err(String)`, so `?` in the tool makes it an `isError` result the agent can correct.

The first three are read-only: agents see each other without acting on one another. The last three delegate: an agent hands work to another (a review, part of a task) and gets its answer back.

- `whoami` (no arguments): the agent's thread (`id`, `title`, `harness` by name, `model`: the thread's, else the harness's default), `sessionId`, `project` (`id`, `name`, `root`), `worktree` (`path`, `branch`) or null, `cwd` (the worktree, else the project's root), and `device` (`id`, `name`) hosting it. A thread no longer there, or a host stopping, is an error.
- `list_threads` (`all`: bool, default false): `threads`, the other threads in the agent's project (with `all`, on the whole host), archived ones and its own left out, most recently updated first. Each: `id`, `title`, `harness` by name, `model` (as `whoami`), `status` (`running`, `waiting` for the user's approval or answer, `idle`, `errored`), `worktree` (`path`, `branch`) or null, `updatedAt` (RFC 3339, UTC, to the second), and with `all` the `project`'s name. From `state()` alone.
- `read_thread` (`id` required, `limit` 1 to 200, default 30): `thread` (as a `list_threads` entry, without `updatedAt`, with `project`), `entries`: the last `limit` of the thread's items, oldest first, and `earlier`, how many come before them. An entry is `user` (`text`: texts on their own lines, file references as `@path`, skills as `[skill: name]`, images as `[image]`, attachments as `[attachment: name]`), `assistant` (`text`), `edit` (`file`: an `Edit` / `Write` tool call's `file_path` or `notebook_path`), `tool` (`kind`: `shell`, `read`, `search`, `fetch`, `task`, `question` or `other`; `name`, `title`: any other tool call), or `error` (`message`); with a `status` when it isn't `completed` (`in_progress`, `failed`, `interrupted`). Texts are cut to 4000 characters, ending with `…`. Reasoning and compactions are left out. An unknown thread, or a `limit` out of range, is an error. From `thread()`.
- `start_thread` (`harness` and `prompt` required; `model`, `title`, `worktree`): `harness` by ID or name (any case); an unknown one is an error listing the installed ones, one that isn't installed says so, a `model` the harness doesn't list is an error listing its models (unchecked for a harness that lists none), a blank prompt an error. Then `Backend::start_thread`. Answers `thread` (as a `list_threads` entry, without `updatedAt`) and `next`, telling the agent to `wait_thread`.
- `send_message` (`thread_id`, `text`, both required; a blank text is an error): `Backend::send_message`, then `thread` and `next` as above.
- `wait_thread` (`id` required, `timeout` in seconds, default 30, at most 50, 0 only looks): `settle`, then `thread` (with its `status`) and, by status: `running`: `next` ("Still working: call wait_thread again."); `waiting` (only when `timeout` ran out, since `settle` waits through approvals): `next` (it needs the user in Kune, who sees it on the caller's thread too; call again, no need to ask them); otherwise `answer`, the agent's last message since the user's last one (null without one), and `error`, the last error since then, if any; both cut like `read_thread`'s texts. The reply only comes at the end (no stream), so waits stay under the agents' own tool timeouts and longer ones are polls; a `timeout` over 50 is an error telling it to call again.

## How agents get it

See [host](host.md#mcp): the host binds at start, grants a token per session and revokes it when the session ends; Claude Code gets an `--mcp-config` file, Codex config overrides on `thread/start` / `thread/resume`.

## Tests

`cargo test -p mcp`: `whoami` over real HTTP against a fake backend (initialize, the `initialized` notification's `202`, the tool list, the call's result, unknown tools and methods, a dropped grant's `401`); `list_threads` (its own and archived threads left out, the order, status, worktree, time; `all` adding other projects' with their name); `read_thread` (each kind of entry, reasoning left out, a running tool's status, a long text cut, `limit` and `earlier`, a `limit` of 0, an unknown thread, a missing `id`); `start_thread` (by name, what reaches the backend, a model checked against the harness's, an unknown and an uninstalled harness, a blank prompt); `send_message` and `wait_thread` (the answer and error since the last user message, the default and a given timeout, a running thread's `next`, a timeout over 50, an unknown thread); `Args` (required, optional, null, missing, invalid) and non-object arguments as an `isError` result; no token, a wrong one, and a browser's `Origin` refused; the versions it speaks; the token kept out of `Debug`.

Checked by hand against the real CLIs (2026-12-18): `claude -p --model haiku --mcp-config <file> --allowedTools=mcp__kune` and `codex exec -m gpt-6-luna -c mcp_servers.kune.…` both called `whoami` and read its answer.

## Dependencies

[`protocol`](protocol.md), `hyper` (`server`, `http1`), `hyper-util` (`tokio`), `http-body-util`, `bytes`, `tokio` (`net`, `rt`, `time`), `serde`, `serde_json`, `getrandom`, `hex`, `jiff` (times as RFC 3339), `tracing`.
