# updater

Finds new versions of Kune, installs one when the user says so, and carries the handoff between the old process and the new one. It never updates by itself. The window's part (the animation, the button) is in [`app_shell`](app_shell.md), the process's in [`kune`](kune.md), the settings page in [`settings_ui`](settings_ui.md).

## Map

- `src/updater.rs`: `Updater`, a global entity (`init`, `Updater::global`): `check`, `update`, `cancel`, and what the UI reads: `available`, `job` (`Job`), `is_ahead`, `checked`, `check_error`. `UpdaterEvent`. `working`: the threads an update would stop.
- `src/release.rs`: GitHub's releases, `newest` (which one a channel gets), `Release::highlights`.
- `src/source.rs`: `Source`: the HTTP side, blocking. `REPO`, `PUBLIC_KEY`, `Progress`.
- `src/manifest.rs`: `Manifest::verify`, `target`.
- `src/install.rs`: `Installation` (what's on disk), `Staging`, `Swapped`.
- `src/handoff.rs`: `Successor` (the new process, seen from the old one), `Predecessor` (the other way), `Baton`, `Stand`.
- `scripts/release.ts`: makes a release's files.
- `scripts/installer.iss`: the Windows installer, for Inno Setup.

## How it works

**A release** is a GitHub release tagged `v<version>` with, for each system, `kune-<version>-<os>-<arch>.tar.gz` (`kune.exe`, `Kune.app` or `kune` at its root), plus `update.json` and `update.json.sig`. The manifest names the version and each file's size and SHA-256, and is what's signed (ed25519), so a signed file can't pass for another version or system. A release without all of these isn't offered. One marked as a pre-release, or with a version like `0.5.0-preview.1`, is Preview's only.

**Checking.** A few seconds after start and every hour while `check_for_updates` is on, and on a press or a change of channel. `newest` takes the channel's highest version and `available` only one above the running version, so going back to Stable never downgrades (`is_ahead`).

**Updating.** `update(When)` → `Installation::stage` makes an empty folder beside the app → a thread of its own runs `Source::download` and `Staging::unpack` → `downloaded` → `restart` at once, or `Job::Waiting` until `working` has been empty for `SETTLE`. `restart` swaps the app on disk (`Staging::swap`) and emits `UpdaterEvent::Restart`; `crates/kune/src/restart.rs` takes it from there. Any failure before that leaves everything as it was and emits `Failed`.

**The handoff** is JSON lines over a loopback socket whose port and token are on the new process's command line (`--updated-from`):

1. New → old: `Hello` with the token. Old → new: `Baton`.
2. New → old: `Ready`, once everything but the window is up.
3. Old → new: `Show` with a `Stand`, where the window is, once the mark stands still.
4. New → old: `Shown`. The old process quits, which closes the socket.

**The Windows installer**, `kune-<version>-windows-<arch>-setup.exe`, is only for the first install; the updater never uses it, so it isn't in the manifest. It puts `kune.exe` in `%LOCALAPPDATA%\Programs\Kune`, without administrator rights, because the updater has to write beside the app. It refuses to go back a version: an older Kune doesn't open a newer database. The uninstaller asks whether to delete `~/.kune` and the keychain's secrets too; a silent one keeps them. What it needs from the running app is in [`kune`](kune.md)'s `installed.rs`.

## Making a release

1. Set the version in `crates/kune/Cargo.toml`.
2. On each system, from the same commit: `bun scripts/release.ts pack`. Windows needs Inno Setup 7 for it: `winget install JRSoftware.InnoSetup.7`. Collect the files in `dist/<version>/` on one machine.
3. There, once: `bun scripts/release.ts sign`, with the key in `~/.kune-release/update-key.pem` or `$KUNE_UPDATE_KEY`.
4. Publish the folder's files as `v<version>`, with `--prerelease` for Preview: `gh release create v<version> dist/<version>/*`.

A macOS app for other people also needs `KUNE_CODESIGN_IDENTITY` and notarizing. The Windows files aren't signed, so SmartScreen can warn about them.

**Still to make: the macOS installer.** A `.dmg` with `Kune.app` and a link to `/Applications`, made in `pack` after the `codesign` step and named `kune-<version>-macos-<arch>.dmg`. Dragging the app out of it also avoids `Translocated`. With a Developer ID, notarize and staple the app before packing it into both the archive and the `.dmg`, then the `.dmg` itself.

## Changing things

- **The signing key**: `PUBLIC_KEY`. Installed copies only trust the key they were built with, so a new key needs a release signed with the old one that carries it. Losing the private key means nobody can update.
- **Trying updates out**: build with `KUNE_UPDATE_REPO` and `KUNE_UPDATE_PUBLIC_KEY` set to a test repository and a key from `bun scripts/release.ts key <file>`.
- **The app's ID on Windows** (`codes.kune.Kune`): the installer's `AppId` and mutex, `installed.rs` and `app_identity.rs` have to match. Changing it makes installed copies a different app.
- **A keychain entry or a data folder**: the uninstaller deletes them by name, in `CurUninstallStepChanged`.
- **A field in the handoff**: add it to `Baton` or `Stand`. The two versions can be far apart, so never remove or rename one; both have defaults for what's missing. The same goes for the manifest, `--updated-from` and the archives' names: every installed version reads them.

## Gotchas

- `release.ts` links the C++ runtime into the Windows build (`crt-static`), because a clean Windows doesn't have it. `CARGO_ENCODED_RUSTFLAGS` overrides flags from cargo's config, so they have to be set there.
- Inno turns on Windows' RedirectionGuard for Setup, and with `PrivilegesRequired=lowest` the Kune it starts inherits it, as does everything Kune starts, a version it updates to included. It blocks junctions made without administrator rights, so Codex (its `bin` is one) wasn't found until Kune was opened again from the Start menu. Hence `RedirectionGuard=no`.
- Debug builds don't check or update (`UpdateError::Unsupported`).
- The staging folder (`.kune-update`) is beside the app because putting a version in place has to be a rename, and to find out before downloading that Kune can't write there. Windows can rename a running executable but not delete it, so the new version deletes the old one (`clean_up`).
- `Staging` deletes its folder when dropped, `Swapped` doesn't: the running version is in it.
- `Successor::start` clears the new process's signal mask: it runs on a background thread, where macOS blocks signals, and Kune and all its agents would inherit that and ignore SIGTERM.
- `Protocol` versions of the old and new process never meet: the handoff doesn't use `protocol`.
- GitHub answers 404 for a private repository, so nothing can be found until it's public.
- It also caches the list of releases for a minute, so a release published just now may not be found yet.
- macOS runs a freshly downloaded app from a read-only copy until it's moved (`Translocated`). AppImages aren't supported.

## Tests

`cargo test -p updater`: picking releases, signatures, downloads against a small HTTP server, swapping files, and the handoff's messages. The restart itself has to be tried with two real builds.
