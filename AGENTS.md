# AGENTS.md

This file provides guidance to coding agents when working with code in this repository.

## Project

Kune ("together" in Esperanto) is a desktop app for running multiple coding agents (Claude Code, Codex and others) side by side in one place. Tagline: "All your coding agents, together."

- Website: https://kune.codes
- Remote: `origin` → https://github.com/kunecodes/kune.git
- Default branch: `main`
- Stack: Rust + GPUI

## Code style

- Don't write comments by default. Add one only when the code can't explain itself: a constraint, a quirk of an external API, or an invariant. Keep it to 1–4 lines.

## Git

- Commit messages follow Conventional Commits (`feat:`, `chore:`, `fix:`, …) with short subjects. Keep messages brief: a short subject line, body only when truly needed.
- Never add a `Co-Authored-By` trailer (or any other attribution footer) to commit messages.
- Never commit unless the user explicitly asks for it.
