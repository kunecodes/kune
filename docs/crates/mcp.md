# mcp

Kune's own MCP server for the agents the [host](host.md) runs: Streamable HTTP on the loopback, hand-rolled, so there's no extra process per session. It knows nothing of the host, which answers through `Backend` and decides about approvals and delegation depth.

## Map

Under `crates/mcp/src`:

- `lib.rs`: what the host implements and passes: the `Backend` trait, `Origin` (the thread and session a token speaks for), `NewThread`, `SecretAsk`, `ApprovalAsk`, `ShownImage`, `NAME`, `TOOL_TIMEOUT`.
- `server.rs`: `bind`, `Server::grant`, `Grant`, `Endpoint` (URL and token), `Listener::serve`, and `handle`, which checks each HTTP request.
- `jsonrpc.rs`: `handle` for `initialize`, `ping`, `tools/list` and `tools/call`; the `VERSIONS` it speaks; `INSTRUCTIONS`, what every agent is told about the tools.
- `tools.rs`: the `TOOLS` table, each tool's input schema, `call` (dispatch by name), `Args`, and one function per tool, but for those in `computer.rs`. `find_harness` and `find_effort` read what agents write loosely; `entry` is how `read_thread` shows an item, `clip` cuts it.
- `computer.rs`: the tools to use this device's apps: its own `TOOLS`, `call`, and `told`, how a `Report` reads. They answer text (and a picture) instead of JSON, which would make outlines longer.

Elsewhere: `McpBackend` in `crates/host/src/mcp_backend.rs`; the wording and cards in `crates/thread_view/src/tools.rs`.

## How it works

1. `Host::start` calls `bind`, so the port is known before anything is served, then spawns `Listener::serve` with its `McpBackend`.
2. Each session gets a token from `Server::grant`; dropping the `Grant` revokes it. `LaunchSpec::launch` passes its `Endpoint` to the harness. Claude Code reads it from an `--mcp-config` file and allows the tools with `--allowedTools`; Codex gets `mcp_servers.kune.*` config when its thread starts or resumes; Grok gets it in `mcpServers` of `session/new` and `session/resume`.
3. A call: `server::handle` refuses strangers and finds the token's `Origin`, `jsonrpc::handle` reads the message, `tools::call` runs the tool, which asks the `Backend`.

## Changing things

A new tool:

1. `tools.rs`: an entry in `TOOLS`, its schema, an arm in `call`, the function. The description is what makes agents use it well: say when to, and what to do next. `read_only` becomes MCP's `readOnlyHint`.
2. Needs the host: a `Backend` method, in `McpBackend` and in the `Fake` of `tests.rs`.
3. Needs the user's yes: `McpBackend::approve` with the tool's exact name. Full access skips it.
4. `INSTRUCTIONS` (`COMPUTER_INSTRUCTIONS` for those in `computer.rs`), if agents should think of it unprompted.
5. `kune_tool` in `thread_view`'s `tools.rs`, or it shows under its raw name.

A new field in an answer is free: agents read JSON. `render_html` never reaches the host: `thread_view` takes the page from the call's input ([`html_page`](html_page.md)), so its `title` and `html` can't be renamed either. `thread_view` also reads some answers (`show_image`, the thread tools), so check its `tools.rs` before renaming one.

## Gotchas

- `list_agents` and `start_thread` leave out the agents turned off in the settings (`Backend::harnesses_off`), the caller's own included. The threads such an agent has can still be read and messaged, so names come from the whole `HostState::harnesses`.
- The tools in `computer.rs` are listed and explained only while `Backend::uses_computer` says so. Agents list tools once, so the host restarts sessions when that changes. Claude Code defers MCP tools: it tells the agent only their names, and looking them up costs a step. `anthropic/alwaysLoad` in a tool's `_meta` has these loaded from the start.
- Answers about an app start with `App: <name>`, which `thread_view`'s `used_app` reads for the row. Its `use_steps` reads "Did 1 of 4".
- `read_thread` is also how an agent looks up what a [handoff](host.md#a-handoff) left out: `from` starts at an entry, `item` gives one whole. The host's `handoff::tell` writes these arguments out, so they change together. A single `item` still comes in `entries`, which `thread_view` reads.
- Requests with an `Origin` header or a foreign `Host` are refused: agents send neither, and it keeps browsers and DNS rebinding out.
- A failing tool answers an `isError` result whose message the agent reads, so say how to fix the call. `Args::required` and `Args::optional` do this.
- `TOOL_TIMEOUT` is so long because `wait_thread` with `until_done` waits out a whole turn. Both CLIs give up much sooner by default, so the host raises theirs to it.
- Without `until_done`, `wait_thread` is for agents with other work to do in between, so it answers soon either way.
- Codex may run a long call in a script that yields, so `wait_thread`'s description tells it to keep waiting. Don't drop that line.
- `request_secret` answers only a file path. That keeps the value out of the chat by default, but the agent can still read and print the file. The user may save it to the project from the card; the answer looks the same.
- `request_approval` is voluntary: nothing ties a yes to what the agent does next, so don't let the card promise that. Agents pass through the CLI's own permission prompts as well.
- `request_approval` refuses what's too long or has line breaks instead of cutting it (`one_line`): the user must see all they say yes to.
- `ShownImage::answer` is also the output the host gives generated images; the timeline finds the picture in it.
- `Endpoint` leaves the token out of its `Debug`.

## Tests

`cargo test -p mcp`: `src/tests.rs` makes real HTTP requests against a fake backend. Approvals, depth and the rest of the host's side are tested in `mcp_backend.rs`; `FakeSessions::call_tool` calls a tool as a fake agent.
