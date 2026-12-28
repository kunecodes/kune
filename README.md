# Kune

All your coding agents, together.

Kune is a native desktop app that runs Claude Code and Codex side by side, on the plans you already have. It's free and open source, for Windows and macOS.

- **Threads:** run several agents at once, queue or steer messages, and switch models mid-thread.
- **Review:** see diffs, commits, files and a terminal beside the chat.
- **Worktrees:** give a thread its own Git worktree.
- **Computer use (beta):** agents use your apps with a cursor of their own.
- **Your computers:** pair them and see all their threads in one sidebar, encrypted end to end.
- **Limits:** see how much of each plan you've used and when it resets.

You don't need an account, except to connect your computers.

## Install

Download the installer from [kune.codes](https://kune.codes) or [GitHub releases](https://github.com/kunecodes/kune/releases). You also need [Claude Code](https://claude.com/claude-code) or [Codex](https://github.com/openai/codex).

- **Windows:** 10 or newer, 64-bit. SmartScreen can warn about the installer, because it isn't signed yet: press More info, then Run anyway.
- **macOS:** Apple silicon. macOS blocks the app the first time, because Apple hasn't notarized it: press Open Anyway in System Settings › Privacy & Security.

Kune is in preview, so expect rough edges. [Report a problem or share an idea](https://github.com/kunecodes/kune/issues/new/choose)

## Build it yourself

With [Rust](https://rustup.rs) and [Bun](https://bun.sh) installed:

```sh
bun scripts/dev.ts
```

It builds and starts Kune, and does so again when the code changes. [docs/architecture.md](docs/architecture.md) explains how the code fits together, and [docs/server.md](docs/server.md) covers the server.

---

[kune.codes](https://kune.codes) · [@kunecodes](https://x.com/kunecodes) · [Privacy](https://kune.codes/privacy/) · [MIT license](LICENSE)
