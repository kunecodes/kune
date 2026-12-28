# Contributing

Small fixes are welcome as they are. For anything bigger, like a feature or a change to how something looks or works, [open an issue](https://github.com/kunecodes/kune/issues/new/choose) first and wait for a yes, so you don't build something that won't be merged.

Found a security problem? [Report it privately](https://github.com/kunecodes/kune/security/advisories/new).

## Pull requests

- Open them against `dev`, with one change in each.
- Say what you changed, why, and how you tried it. If it can be seen, add a screenshot or a recording.
- Using agents is fine, but read and test all of it yourself first. You should be able to explain every line.
- Some won't be merged even if they're well made, because they don't fit where Kune is going.

## Working on the code

The [README](README.md#build-it-yourself) says how to build and run Kune. [AGENTS.md](AGENTS.md) lists the crates, their docs and the code style, for people as much as for agents.

Run these before you open a pull request:

```sh
cargo fmt --all
cargo clippy --workspace --all-targets
cargo test --workspace
```

For changes in `server/`, run `bun run typecheck` and `bun run test` there. The tests need Postgres: see [docs/server.md](docs/server.md).
