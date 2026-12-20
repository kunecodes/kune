# mcp

Kune's own MCP server for the agents the [host](host.md) runs: Streamable HTTP on the loopback, hand-rolled, so there's no extra process per session. It knows nothing of the host, which answers through `Backend` and decides about approvals and delegation depth.

- Each session gets a token (`Server::grant`); dropping the `Grant` revokes it.
- Requests with an `Origin` header or a foreign `Host` are refused: agents send neither, and it keeps browsers and DNS rebinding out.
- A failing tool answers an `isError` result whose message the agent reads, so say how to fix the call. `args.required` / `args.optional` do this.
- Tools are `mcp__kune__<tool>`. Give a new one its wording in `thread_view`'s `tools::kune_tool`.
- `TOOL_TIMEOUT` is 24 h because `wait_thread` with `until_done` waits out a whole turn; both CLIs give up after 60 s by default, so the host raises theirs.
- Codex may run a long call in a script that yields, so `wait_thread`'s description tells it to keep waiting. Don't drop that line.
- `request_secret` answers only a file path. That keeps the value out of the chat by default, but the agent can still read and print the file.
