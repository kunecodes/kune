use std::{
    ops::Range,
    time::{Duration, Instant},
};

use futures::StreamExt;
use gpui::{App, Context, Task, Window};
use settings::{FollowUp, Settings as _};
use ui::{TextInput, Toast, ToastKind};
use voice::{Heard, Listening, Model, Said, Voice, VoiceError};

use crate::{SetUpDictation, ThreadView, composer::MicMode};

const HOLD: Duration = Duration::from_millis(500);
// A click is over by then, so it doesn't start to fill.
const FILLS_AFTER: Duration = Duration::from_millis(150);
const RETRY: Duration = Duration::from_millis(100);

// What's said, on its way into the composer. Dropped, the microphone closes and what it hadn't
// written yet is gone.
pub(crate) struct Dictation {
    listening: Listening,
    // `None` in voice mode between two messages.
    place: Option<Place>,
    // Goes on until it's ended, and sends at each pause.
    voice: bool,
    // Enter was pressed in voice mode, so what's there goes even if nothing was said.
    entered: bool,
    // Sends what couldn't go at the pause.
    sending: Option<Task<()>>,
    // Stops the agent once it has started.
    stopping: Option<Task<()>>,
    // The microphone is off, and the last words are on their way.
    finishing: Option<Then>,
    silent: bool,
    fell_back: bool,
    _heard: Task<()>,
}

struct Place {
    // The selection at first, then what it wrote.
    range: Range<usize>,
    // What's there, and how long the text around it is. Once that's not so, the user changed it.
    written: String,
    around: usize,
    began: bool,
}

// The mic button, held down.
pub(crate) struct Hold {
    since: Instant,
    _task: Task<()>,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Then {
    Stay,
    Send,
}

impl Place {
    fn at_selection(input: &TextInput) -> Self {
        let range = input.selection();
        let written = input.value()[range.clone()].to_owned();
        Self {
            around: input.value().len() - written.len(),
            range,
            written,
            began: false,
        }
    }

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

    // Whether it also sends by itself.
    pub fn is_in_voice_mode(&self) -> bool {
        self.is_dictating() && self.dictation.as_ref().is_some_and(|d| d.voice)
    }

    // How far the hold that turns voice mode on is, from 0 to 1.
    pub(crate) fn held(&self) -> f32 {
        self.mic_hold.as_ref().map_or(0., |hold| {
            let filling = hold.since.elapsed().saturating_sub(FILLS_AFTER);
            (filling.as_secs_f32() / (HOLD - FILLS_AFTER).as_secs_f32()).min(1.)
        })
    }

    pub(crate) fn sends_when_heard(&self) -> bool {
        (self.dictation.as_ref()).is_some_and(|dictation| dictation.finishing == Some(Then::Send))
    }

    pub(crate) fn hears_nothing(&self) -> bool {
        self.dictation.as_ref().is_some_and(|d| d.silent)
    }

    // `None` without anything to dictate with, or if the user doesn't want the button.
    pub(crate) fn mic_mode(&self, cx: &App) -> Option<MicMode> {
        if !cx.device_settings().dictation {
            return None;
        }
        let model = Voice::try_global(cx)?.read(cx).model();
        Some(match (&self.dictation, model) {
            (Some(dictation), _) => match dictation.finishing {
                None => MicMode::On {
                    levels: dictation.listening.levels().clone(),
                    voice: dictation.voice,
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
        if !self.is_dictating() || self.is_in_voice_mode() {
            return;
        }
        self.mic_hold = Some(Hold {
            since: Instant::now(),
            _task: cx.spawn(async move |this, cx| {
                cx.background_executor().timer(HOLD).await;
                this.update(cx, |this, cx| this.start_voice_mode(cx)).ok();
            }),
        });
        cx.notify();
    }

    pub(crate) fn release_mic(&mut self, cx: &mut Context<Self>) {
        if self.mic_hold.take().is_some() {
            cx.notify();
        }
    }

    fn start_voice_mode(&mut self, cx: &mut Context<Self>) {
        self.mic_hold = None;
        if self.is_dictating()
            && let Some(dictation) = &mut self.dictation
        {
            dictation.voice = true;
            dictation.listening.split();
            // The release ends the hold, not the voice mode.
            self.mic_was_on = false;
        }
        cx.notify();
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
        self.dictation = Some(Dictation {
            listening,
            place: Some(Place::at_selection(self.composer.read(cx))),
            voice: false,
            entered: false,
            sending: None,
            stopping: None,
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
            Heard::Said(said) => self.take_said(said, window, cx),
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
                    self.send_as(FollowUp::Interrupt, cx);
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
                let toast =
                    Toast::new(ToastKind::Error, "Couldn't dictate").description(error.to_string());
                match voice::PERMISSION_SETTINGS {
                    Some(settings) if error == VoiceError::Denied => toast
                        .action("Open System Settings", |_, cx| cx.open_url(settings))
                        .persistent(),
                    _ => toast,
                }
                .show(cx);
            }
        }
        cx.notify();
    }

    fn write_heard(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dictation) = &mut self.dictation else {
            return;
        };
        if text.is_empty() {
            return;
        }
        let input = self.composer.read(cx);
        let place = (dictation.place).get_or_insert_with(|| Place::at_selection(input));
        if !place.is_intact(input) {
            self.dictation = None;
            return;
        }
        let before = &input.value()[..place.range.start];
        let after = &input.value()[place.range.end..];
        let mut text = text.to_owned();
        if !before.is_empty() && !before.ends_with(char::is_whitespace) {
            text.insert(0, ' ');
        }
        if after.starts_with(char::is_alphanumeric) {
            text.push(' ');
        }
        if place.began && text == place.written {
            return;
        }
        let (range, began) = (place.range.clone(), place.began);
        let range = (self.composer).update(cx, |input, cx| {
            input.revise(range, &text, began, window, cx)
        });
        if let Some(place) = (self.dictation.as_mut()).and_then(|d| d.place.as_mut()) {
            place.range = range;
            place.written = text;
            place.began = true;
        }
    }

    // A pause in voice mode.
    fn take_said(&mut self, said: Said, window: &mut Window, cx: &mut Context<Self>) {
        if let Said::Message(text) = &said {
            self.write_heard(text, window, cx);
        }
        let Some(dictation) = &mut self.dictation else {
            return;
        };
        let entered = std::mem::take(&mut dictation.entered);
        let place = dictation.place.take();
        if !matches!(said, Said::Message(_))
            && let Some(place) = place.filter(|place| place.began)
        {
            (self.composer).update(cx, |input, cx| {
                input.revise(place.range, "", true, window, cx)
            });
        }
        match said {
            Said::Message(_) => self.send_said(cx),
            Said::Nothing if entered => self.send_said(cx),
            Said::Nothing => {}
            Said::Stop => self.stop_when_said(cx),
        }
    }

    // Stops a running turn. While something else is on its way it stays in the composer until it
    // can go, with what's said meanwhile.
    fn send_said(&mut self, cx: &mut Context<Self>) {
        let sending = self.until_done(cx, |this, cx| {
            let talking = this.dictation.as_ref().is_some_and(|d| d.place.is_some());
            if !talking && this.can_send(cx) && this.can_interrupt(cx) {
                this.send_as(FollowUp::Interrupt, cx);
            }
            !this.has_draft(cx)
        });
        if let Some(dictation) = &mut self.dictation {
            dictation.sending = sending;
        }
    }

    // What the agent hasn't read yet mustn't start it again.
    fn stop_when_said(&mut self, cx: &mut Context<Self>) {
        let stopping = self.until_done(cx, |this, cx| {
            if this.turn_running(cx) {
                this.withdraw_unread(cx);
                this.interrupt_turn(false, cx);
                return true;
            }
            !this.on_its_way() && !this.agent_working(cx)
        });
        if let Some(dictation) = &mut self.dictation {
            dictation.sending = None;
            dictation.stopping = stopping;
        }
    }

    // Tries now, and then until `done` says it is or the task is dropped.
    fn until_done(
        &mut self,
        cx: &mut Context<Self>,
        mut done: impl FnMut(&mut Self, &mut Context<Self>) -> bool + 'static,
    ) -> Option<Task<()>> {
        if done(self, cx) {
            return None;
        }
        Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(RETRY).await;
                if this.update(cx, &mut done).unwrap_or(true) {
                    return;
                }
            }
        }))
    }

    // Enter: sends what's said so far. Voice mode goes on, dictating ends.
    pub(crate) fn send_dictated(&mut self, cx: &mut Context<Self>) {
        match &mut self.dictation {
            Some(dictation) if dictation.voice && dictation.finishing.is_none() => {
                dictation.entered = true;
                dictation.listening.cut();
            }
            _ => self.finish_dictating(Then::Send, cx),
        }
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
        dictation.sending = None;
        self.mic_hold = None;
        cx.notify();
    }

    // The user took over.
    pub(crate) fn drop_changed_dictation(&mut self, cx: &App) {
        let input = self.composer.read(cx);
        (self.dictation).take_if(|d| {
            d.place
                .as_ref()
                .is_some_and(|place| !place.is_intact(input))
        });
    }
}
