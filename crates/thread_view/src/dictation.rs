use std::ops::Range;

use futures::StreamExt;
use gpui::{App, Context, Task, Window};
use ui::{TextInput, Toast, ToastKind};
use voice::{Heard, Listening, Model, Voice};

use crate::{SetUpDictation, ThreadView, composer::MicMode};

// What's said, on its way into the composer. Dropped, the microphone closes and what it hadn't
// written yet is gone.
pub(crate) struct Dictation {
    listening: Listening,
    // Where it goes: the selection at first, then what it wrote.
    range: Range<usize>,
    // What's there, and how long the text around it is. Once that's not so, the user changed it.
    written: String,
    around: usize,
    began: bool,
    // The microphone is off, and the last words are on their way.
    finishing: Option<Then>,
    silent: bool,
    fell_back: bool,
    _heard: Task<()>,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Then {
    Stay,
    Send,
}

impl Dictation {
    fn is_intact(&self, input: &TextInput) -> bool {
        let text = input.value();
        text.get(self.range.clone()) == Some(self.written.as_str())
            && text.len() - self.written.len() == self.around
    }
}

impl ThreadView {
    // Whether the microphone is on.
    pub fn is_dictating(&self) -> bool {
        (self.dictation.as_ref()).is_some_and(|dictation| dictation.finishing.is_none())
    }

    pub(crate) fn sends_when_heard(&self) -> bool {
        (self.dictation.as_ref()).is_some_and(|dictation| dictation.finishing == Some(Then::Send))
    }

    pub(crate) fn hears_nothing(&self) -> bool {
        self.dictation.as_ref().is_some_and(|d| d.silent)
    }

    // `None` without anything to dictate with.
    pub(crate) fn mic_mode(&self, cx: &App) -> Option<MicMode> {
        let model = Voice::try_global(cx)?.read(cx).model();
        Some(match (&self.dictation, model) {
            (Some(dictation), _) => match dictation.finishing {
                None => MicMode::On {
                    levels: dictation.listening.levels().clone(),
                },
                Some(Then::Stay) => MicMode::Finishing,
                Some(Then::Send) => MicMode::Idle,
            },
            (None, Model::Ready) => MicMode::Idle,
            (None, Model::Downloading { received }) => {
                MicMode::Downloading((received * 100 / voice::SIZE) as u32)
            }
            (None, Model::Missing | Model::Removing) => MicMode::Missing,
        })
    }

    // Listens from the press on; a click on it while it's on is over with the release.
    pub(crate) fn press_mic(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Or the view takes the focus from the composer.
        window.prevent_default();
        self.focus_composer(window, cx);
        self.mic_was_on = self.dictation.is_some();
        if !self.mic_was_on {
            self.dictate(window, cx);
        }
    }

    pub(crate) fn click_mic(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ready = Voice::try_global(cx).is_some_and(|v| v.read(cx).model() == Model::Ready);
        if self.dictation.is_some() {
            if self.mic_was_on {
                self.finish_dictating(Then::Stay, cx);
            }
        } else if !ready {
            window.dispatch_action(Box::new(SetUpDictation), cx);
        }
    }

    fn dictate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let listening =
            Voice::try_global(cx).and_then(|voice| voice.update(cx, |voice, cx| voice.listen(cx)));
        let Some((listening, mut heard)) = listening else {
            return;
        };
        let input = self.composer.read(cx);
        let range = input.selection();
        let written = input.value()[range.clone()].to_owned();
        self.dictation = Some(Dictation {
            listening,
            around: input.value().len() - written.len(),
            range,
            written,
            began: false,
            finishing: None,
            silent: false,
            fell_back: false,
            _heard: cx.spawn_in(window, async move |this, cx| {
                while let Some(heard) = heard.next().await {
                    let told = this.update_in(cx, |this, window, cx| this.hear(heard, window, cx));
                    if told.is_err() {
                        return;
                    }
                }
            }),
        });
        cx.notify();
    }

    fn hear(&mut self, heard: Heard, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dictation) = &mut self.dictation else {
            return;
        };
        match heard {
            Heard::Text(text) => self.write_heard(&text, window, cx),
            Heard::Done(text) => {
                self.write_heard(&text, window, cx);
                let Some(dictation) = self.dictation.take() else {
                    return;
                };
                if !dictation.fell_back
                    && let Some(voice) = Voice::try_global(cx)
                {
                    voice.update(cx, |voice, _| voice.chosen_is_back());
                }
                if dictation.finishing == Some(Then::Send) {
                    self.send(cx);
                }
            }
            Heard::Silent(silent) => dictation.silent = silent,
            Heard::Fallback { chosen, used } => {
                dictation.fell_back = true;
                let tell = Voice::try_global(cx)
                    .is_some_and(|voice| voice.update(cx, |voice, cx| voice.tell_fallback(cx)));
                if tell {
                    Toast::new(ToastKind::Info, format!("{chosen} isn't connected"))
                        .description(format!("Using {used} until it's back"))
                        .show(cx);
                }
            }
            Heard::Failed(error) => {
                self.dictation = None;
                Toast::new(ToastKind::Error, "Couldn't dictate")
                    .description(error.to_string())
                    .show(cx);
            }
        }
        cx.notify();
    }

    fn write_heard(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dictation) = &mut self.dictation else {
            return;
        };
        let input = self.composer.read(cx);
        if !dictation.is_intact(input) {
            self.dictation = None;
            return;
        }
        if text.is_empty() {
            return;
        }
        let before = &input.value()[..dictation.range.start];
        let after = &input.value()[dictation.range.end..];
        let mut text = text.to_owned();
        if !before.is_empty() && !before.ends_with(char::is_whitespace) {
            text.insert(0, ' ');
        }
        if after.starts_with(char::is_alphanumeric) {
            text.push(' ');
        }
        if dictation.began && text == dictation.written {
            return;
        }
        let range = dictation.range.clone();
        dictation.range = (self.composer).update(cx, |input, cx| {
            input.revise(range, &text, dictation.began, window, cx)
        });
        dictation.written = text;
        dictation.began = true;
    }

    // Turns the microphone off; the last words still come.
    pub(crate) fn finish_dictating(&mut self, then: Then, cx: &mut Context<Self>) {
        let Some(dictation) = &mut self.dictation else {
            return;
        };
        if dictation.finishing.is_none() {
            dictation.listening.finish();
        }
        if dictation.finishing != Some(Then::Send) {
            dictation.finishing = Some(then);
        }
        dictation.silent = false;
        cx.notify();
    }

    // The user took over.
    pub(crate) fn drop_changed_dictation(&mut self, cx: &App) {
        let input = self.composer.read(cx);
        self.dictation.take_if(|d| !d.is_intact(input));
    }
}
