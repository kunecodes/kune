# updater

Finds new versions of Kune, installs one when the user says so, and carries the handoff between the old process and the new one. It never updates by itself. The window's part (the animation, the button) is in [`app_shell`](app_shell.md), the process's in [`kune`](kune.md), the settings page in [`settings_ui`](settings_ui.md).

## Map

- `src/updater.rs`: `Updater`, a global entity (`init`, `Updater::global`): `check`, `update`, `cancel`, and what the UI reads: `available`, `job` (`Job`), `is_ahead`, `checked`, `check_error`. `UpdaterEvent`. `working`: the threads an update would stop.
- `src/release.rs`: GitHub's releases, `newest` (which one a channel gets), `build_channel` (which one a build came from), `Release::highlights`.
- `src/source.rs`: `Source`: the HTTP side, blocking. `REPO`, `PUBLIC_KEY`, `Progress`.
- `src/manifest.rs`: `Manifest::verify`, `target`.
- `src/install.rs`: `Installation` (what's on disk), `Staging`, `Swapped`.
- `src/handoff.rs`: `Successor` (the new process, seen from the old one), `Predecessor` (the other way), `Baton`, `Stand`.
- `scripts/release.ts`: makes a release's files.
- `.github/workflows/release.yml`: makes and publishes a release, with `ci.yml` for the tests.
- `scripts/installer.iss`: the Windows installer, for Inno Setup.
- `scripts/dmg.ts`: the macOS installer: `makeDmg`, `layout` (how Finder shows its window), `dsStore`.

## How it works

**A release** is a GitHub release tagged `v<version>` with, for each system, `kune-<version>-<os>-<arch>.tar.gz` (`kune.exe`, `Kune.app` or `kune` at its root), plus `update.json` and `update.json.sig`. The manifest names the version and each file's size and SHA-256, and is what's signed (ed25519), so a signed file can't pass for another version or system. A release without all of these isn't offered. One marked as a pre-release, or with a version like `0.5.0-preview.1`, is Preview's only.

**Checking.** A few seconds after start and every hour while `check_for_updates` is on, and on a press or a change of channel. `newest` takes the channel's highest version and `available` only one above the running version, so going back to Stable never downgrades (`is_ahead`).

**The channel** starts as the one the build came from: Preview for a version like `0.5.0-preview.1`, otherwise Stable. It's saved in `device.json` from then on, so someone on Preview stays there when they get a finished version, and installing a preview over a Stable copy doesn't switch it.

**Updating.** `update(When)` → `Installation::stage` makes an empty folder beside the app → a thread of its own runs `Source::download` and `Staging::unpack` → `downloaded` → `restart` at once, or `Job::Waiting` until `working` has been empty for `SETTLE`. `restart` swaps the app on disk (`Staging::swap`) and emits `UpdaterEvent::Restart`; `crates/kune/src/restart.rs` takes it from there. Any failure before that leaves everything as it was and emits `Failed`.

**The handoff** is JSON lines over a loopback socket whose port and token are on the new process's command line (`--updated-from`):

1. New → old: `Hello` with the token. Old → new: `Baton`.
2. New → old: `Ready`, once everything but the window is up.
3. Old → new: `Show` with a `Stand`, where the window is, once the mark stands still.
4. New → old: `Shown`. The old process quits, which closes the socket.

**The Windows installer**, `kune-<version>-windows-<arch>-setup.exe`, is only for the first install; the updater never uses it, so it isn't in the manifest. It puts `kune.exe` in `%LOCALAPPDATA%\Programs\Kune`, without administrator rights, because the updater has to write beside the app. It refuses to go back a version: an older Kune doesn't open a newer database. The uninstaller asks whether to delete `~/.kune` and the keychain's secrets too; a silent one keeps them. What it needs from the running app is in [`kune`](kune.md)'s `installed.rs`.

**The macOS installer**, `kune-<version>-macos-<arch>.dmg`, is a disk image with `Kune.app` and a link to `/Applications`. It's only for the first install too, and not in the manifest. `makeDmg` writes the `.DS_Store` with the window's size, color and icon places itself, since scripting Finder for it needs a screen and a permission.

## Making a release

1. Set the version in `crates/kune/Cargo.toml`, for Preview one like `0.5.0-preview.1`: a build can't see `--prerelease`, and would start on Stable.
2. Open a pull request from `dev` to `main` and merge it. `main` takes nothing else: a ruleset blocks direct pushes and asks for an approval, which admins can skip for their own. Only merge commits are allowed, as the draft's notes come from the commits' subjects. Merging runs `release.yml`, which tests, packs for Windows and Apple Silicon, and drafts the release.
3. Edit the draft's notes on GitHub: the app shows the first five list items (`Release::highlights`).
4. Approve the run. It signs the files, deploys the server and, once that's healthy, publishes the draft.

`plan` decides what a push ships: the app when its version has no `v<version>` tag yet, which a draft doesn't, and the server with it; otherwise only a [changed server](../server.md#deploying), without an approval. So a server fix goes out alone only while the version on `main` is a released one.

- To try the builds without releasing, run `release.yml` by hand on another branch: it only tests and packs.
- When something fails, re-run the failed jobs. If it needs a commit, merge that the same way and reject the old run: `sign` refuses one that `main` has moved past.
- The update key is a secret of the `release` environment, which only `main` can use and which waits for the approval. Never make it a repository secret: any workflow could read it then.
- `pack` uses no build cache, and actions are pinned to commits, since what they touch ends up on people's computers.

By hand: `bun scripts/release.ts pack` on each system, from the same commit (Windows needs `winget install JRSoftware.InnoSetup.7`), collect `dist/<version>/` on one machine, `bun scripts/release.ts sign` there, with the key in `~/.kune-release/update-key.pem` or `$KUNE_UPDATE_KEY`, and `gh release create v<version> dist/<version>/*`, with `--prerelease` for Preview.

The Windows files aren't signed, so SmartScreen can warn about them.

Signed ad hoc, each update also loses the permissions the user gave Kune in macOS, like those for [computer use](computer_use.md#on-a-mac). The settings show them as missing again.

**Signing for macOS.** `pack` signs ad hoc unless told otherwise, and macOS blocks a downloaded app signed that way until the user presses Open Anyway in System Settings › Privacy & Security. For one that just opens, on a Mac with a "Developer ID Application" certificate, which takes a paid Apple Developer account:

1. Once: `xcrun notarytool store-credentials kune`, with the Apple ID, team and an app-specific password.
2. `KUNE_CODESIGN_IDENTITY="Developer ID Application: …" KUNE_NOTARY_PROFILE=kune bun scripts/release.ts pack`. It signs with the hardened runtime and `scripts/entitlements.plist`, has Apple notarize the app, staples that to it, packs it into both the archive and the `.dmg`, then does the same with the `.dmg`.

## Changing things

- **The signing key**: `PUBLIC_KEY`. Installed copies only trust the key they were built with, so a new key needs a release signed with the old one that carries it. Losing the private key means nobody can update.
- **Trying updates out**: see [Tests](#tests).
- **The app's ID on Windows** (`codes.kune.Kune`): the installer's `AppId` and mutex, `installed.rs` and `app_identity.rs` have to match. Changing it makes installed copies a different app.
- **A keychain entry or a data folder**: the uninstaller deletes them by name, in `CurUninstallStepChanged`.
- **A field in the handoff**: add it to `Baton` or `Stand`. The two versions can be far apart, so never remove or rename one; both have defaults for what's missing. The same goes for the manifest, `--updated-from` and the archives' names: every installed version reads them.

## Gotchas

- `release.ts` links the C++ runtime into the Windows build (`crt-static`), because a clean Windows doesn't have it. `CARGO_ENCODED_RUSTFLAGS` overrides flags from cargo's config, so they have to be set there.
- `pack` refuses a build that names the home folder (`namesHome`). Prebuilt libraries made on GitHub's runners name `/Users/runner`, which is also its home there, so a new one can fail only in CI: add its folder to `PREBUILT`.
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

`cargo test -p updater`: picking releases, signatures, downloads against a small HTTP server, swapping files, and the handoff's messages. The restart itself has to be tried with two real builds, against [kunecodes/kune-updater-test](https://github.com/kunecodes/kune-updater-test):

1. Get a test key: `bun scripts/release.ts key ~/.kune-release/update-test-key.pem` prints its public half. Never sign a test with the real one.
2. In a separate clone, `pack` an older and a newer version, both with `KUNE_UPDATE_REPO=kunecodes/kune-updater-test` and `KUNE_UPDATE_PUBLIC_KEY=<public half>` set, since a build has them compiled in.
3. With the same `KUNE_UPDATE_PUBLIC_KEY`, `KUNE_UPDATE_KEY="$(cat ~/.kune-release/update-test-key.pem)" bun scripts/release.ts sign` for the newer one, and publish it there.
4. Start the older one with `KUNE_HOME` set to an empty folder, so your own threads aren't touched; on macOS `open -n --env KUNE_HOME=<folder> <path>/Kune.app`. The log in its `logs/` tells each step.

Also worth trying: a signed release whose executable exits at once (Kune has to come back in the old version; Preview's `0.2.0-preview.1` there does that), and one whose archive was changed after signing (it has to be refused, like `0.1.2`).
