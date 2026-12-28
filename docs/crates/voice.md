# voice

The microphone and speech to text, for the device whose window it is. Nothing said leaves it, and hosts only ever get the text as an ordinary message, so it works with every agent and with remote hosts. The composer's side is [`thread_view`](thread_view.md#dictating)'s, the settings page [`settings_ui`](settings_ui.md)'s.

## Map

- `src/voice.rs`: `Voice`, a global entity (`init`, `Voice::global`): `model` (`Model`), `download`, `cancel_download`, `remove`, `error`; `find_microphones`, `microphones`; `listen`, which gives a `Listening` and a stream of `Heard`. `Fake` and `init_fake` stand in for the microphone and the model in other crates' tests (feature `test-support`).
- `src/model.rs`: which models (`LIVE`, `CORRECTING`, their files and `SIZE`), and `Store`: are they installed, the download, the removal. Blocking.
- `src/microphone.rs`: `Microphones::find`; `open`, a microphone on a thread of its own; `Levels`, how loud it was lately, for the bars in the composer.
- `src/permission.rs`: `permission`, whether the system lets Kune use the microphone; only macOS says.
- `src/corrector.rs`: `Corrector`, the model that hears a whole sentence at once.
- `src/recognizer.rs`: the thread with the models. `run` takes `Job`s, a `Session` is one time listening.
- `src/pauses.rs`: `Pauses`, where one message ends and the next begins; `said`, what a message comes to (`Said`): one to send, "stop", or only an "um".
- `src/lib.rs`: `Heard`, `Said`, `VoiceError`; `PERMISSION_SETTINGS`, the page in the system's settings that allows it.

## How it works

**The models** both run on the CPU with `sherpa-onnx`. NVIDIA's Nemotron Speech Streaming 0.6B, English only, writes along. Moondream's Parakeet Ultra 0.6B hears a whole sentence, then corrects it: a third fewer wrong words with an accent, for a twentieth of the time it took to say. To the user they're one model. They come from Hugging Face at pinned commits, only when asked to in the settings. Each file is written as `.part` and gets its name once its size and SHA-256 are right, so `is_installed` only looks at sizes. A failed download goes on where it ended (`Range`); a cancelled one is deleted.

**Listening.** `Voice::listen` starts a session on the recognizer's thread and opens the microphone, both at once: loading the model takes seconds, and what's heard meanwhile waits in the queue. The microphone sends `Job::Audio` as it comes; every 160 ms the model has a step's worth, and the text goes out as `Heard::Text` if it changed. It's always the whole text, and later ones can change earlier words.

**Correcting** happens at each pause (`Session::correct`), on the same thread, so what's said meanwhile waits in the queue. In voice mode the message is corrected before `Heard::Said`. While dictating, everything since `settled` is corrected again each time: by itself, half a sentence would get a full stop at a pause to think. After `SETTLED_AFTER` it's final, so that doesn't take longer and longer. A lone "stop" isn't corrected, which would only slow it down. Without the corrector, what was written along stays.

`Listening::finish` closes the microphone, lets the last words out and ends with `Heard::Done`. Dropping it closes the microphone without. The models are unloaded after `UNLOAD_AFTER` without use.

**Pauses.** After `Listening::split`, which can come at any time, each pause gives a `Heard::Said`, and the text starts from nothing with a new stream. `Listening::cut` is a pause made by hand. A pause is time without a new word, counted in audio, so a slow computer doesn't shorten it. It's shortest after a lone "stop", and put off a little if it's loud again already. Between two sentences the models get nothing until it's louder than the room (`Pauses::pass`), then also the half second before that: voice mode can be on for an hour, and the model keeps up to four cores busy about half the time while it works.

**The microphone** is `DeviceSettings::microphone`, or the system's. If the chosen one isn't there, or is unplugged while listening, it's the system's (`Heard::Fallback`); the next session tries the chosen one again. `Heard::Silent` says when nothing at all comes in, as from a muted headset.

Opening it is what makes macOS ask for permission. Until there's an answer it gives silence, so `open` looks for one every `ANSWERED_EVERY`, then opens the microphone again, or fails with `VoiceError::Denied`.

## Changing things

- **Another model:** `LIVE` or `CORRECTING`; a new `folder`, or the old files pass for it. `load` in `recognizer.rs` or `corrector.rs` if it's another kind. Try it with fast and short speech, a lone "stop" too, and compare how long it works to how long you talk: over about 70% it falls behind on slower computers.
- **Another language** needs another live model, chosen in the settings. The correcting one knows 25, and picks by itself.

## Gotchas

- `LEAD` and `TAIL` are silence put around what's said. Without them the model misses a lone first word, and cuts the last one's end.
- The model rarely ends a sentence with a full stop until more is said, so `AFTER_WORDS` is the pause that usually counts. Shorter cuts people off while they think.
- Parakeet Ultra can't be told that it's hearing English. `is_latin` throws away what it writes in another alphabet.
- cpal puts each thread it's used on in COM's single-threaded mode, for good. Never use it on the background executor: that's Windows' own pool, and Windows opens the default audio devices on it too, which then fails with "Cannot change thread mode after it is set". `start` opens the default microphone by its ID for the same reason, in case something else does that.
- cpal's streams can't change threads on every system, so the one that opens a microphone keeps it.
- `tokens.txt` is handed over as bytes. By path, the library opens it in Windows' own encoding, which fails for a user name like Jörg.
- `sherpa-onnx-sys` downloads its prebuilt libraries when it's first built; `SHERPA_ONNX_LIB_DIR` points it to a copy. They use the static C runtime, as release builds do. Debug builds don't, so linking one warns with `LNK4098`; it works, and `crates/kune/build.rs` hides it for the app.
- macOS asks for the microphone with the text in `scripts/bundle.ts` (`NSMicrophoneUsageDescription`), and refuses it to an app without one: no question, only silence, and the status stays "not determined". Signed with the hardened runtime, it needs `scripts/entitlements.plist` too.
- It goes by the app it holds responsible, which for `bun scripts/dev.ts` is the one the terminal is in. In the terminal of an installed Kune from before that text (0.1.0-preview.1), the dev build hears nothing and nobody is asked. Run it from another terminal, like Ghostty, or update that Kune. To see what macOS decided: `log show --last 5m --predicate 'process == "tccd" AND eventMessage CONTAINS "Microphone"'`.
- Never call `AVCaptureDevice.requestAccess`: in that same case macOS ends the program.

## Tests

`cargo test -p voice`: the download against a local server, the levels, the names, the pauses and what counts as "stop". Nothing covers the real model or a real microphone: try those in the app.
