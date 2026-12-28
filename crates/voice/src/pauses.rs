use std::collections::VecDeque;

use crate::{Said, recognizer::RATE};

// In seconds without a new word, which shows a moment after it's said.
const AFTER_SENTENCE: f32 = 0.8;
// The usual one: the model rarely writes the last full stop before more is said.
const AFTER_WORDS: f32 = 1.2;
const AFTER_STOP: f32 = 0.45;
// Talking again already, though no word of it shows yet.
const RESUMED: f32 = 0.3;
const WAIT_FOR_RESUMED: f32 = 0.7;
// A noise without any words in it.
const NO_WORDS: f32 = 1.5;
// What the model still gets of the time before it was loud: words start quietly.
pub(crate) const KEEP: f32 = 0.5;
// How much louder than the room talking is. Too low only costs work, too high loses words.
const LOUDER: f32 = 3.;
const FLOOR: std::ops::Range<f32> = 0.0004..0.004;
const FLOOR_DOUBLES_IN: f32 = 3.;

// Finds where one message ends and the next begins, and keeps the model from working while it's
// quiet between them.
pub(crate) struct Pauses {
    // Whether the model gets what comes in.
    open: bool,
    recent: VecDeque<f32>,
    // How loud the room is by itself.
    floor: f32,
    // Seconds since it was loud, and since the text changed.
    quiet: f32,
    still: f32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Pause {
    Message,
    // Nothing was said.
    Noise,
}

impl Pauses {
    pub fn new() -> Self {
        Self {
            open: true,
            recent: VecDeque::new(),
            floor: FLOOR.start,
            quiet: 0.,
            still: 0.,
        }
    }

    // What of it is for the model.
    pub fn pass(&mut self, samples: Vec<f32>, text: &str) -> Vec<f32> {
        if samples.is_empty() {
            return samples;
        }
        let seconds = samples.len() as f32 / RATE as f32;
        let power = samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32;
        let level = power.sqrt();
        if text.is_empty() {
            let risen = self.floor * 2f32.powf(seconds / FLOOR_DOUBLES_IN);
            self.floor = level.min(risen).clamp(FLOOR.start, FLOOR.end);
        }
        self.quiet = match level > self.floor * LOUDER {
            true => 0.,
            false => self.quiet + seconds,
        };
        self.still += seconds;
        self.recent.extend(&samples);
        let over = (self.recent.len()).saturating_sub((KEEP * RATE as f32) as usize);
        self.recent.drain(..over);
        if self.open {
            return samples;
        }
        match self.quiet == 0. {
            true => self.reopen(),
            false => Vec::new(),
        }
    }

    // Whether nothing of what's said next has been heard yet.
    pub fn is_quiet(&self) -> bool {
        self.quiet >= KEEP
    }

    pub fn text_changed(&mut self) {
        self.still = 0.;
    }

    pub fn reached(&self, text: &str) -> Option<Pause> {
        if !self.open {
            return None;
        }
        if text.is_empty() {
            return (self.still >= NO_WORDS && self.quiet >= KEEP).then_some(Pause::Noise);
        }
        let after = match said(text) {
            Said::Stop => AFTER_STOP,
            _ if text.ends_with(['.', '?', '!']) => AFTER_SENTENCE,
            _ => AFTER_WORDS,
        };
        let resumed = self.quiet < RESUMED && self.still < after + WAIT_FOR_RESUMED;
        (self.still >= after && !resumed).then_some(Pause::Message)
    }

    // Starts over. What the model gets first, if it's been loud again already.
    pub fn restart(&mut self) -> Vec<f32> {
        self.open = false;
        match self.is_quiet() {
            true => Vec::new(),
            false => self.reopen(),
        }
    }

    fn reopen(&mut self) -> Vec<f32> {
        self.open = true;
        self.still = 0.;
        self.recent.iter().copied().collect()
    }
}

pub(crate) fn said(text: &str) -> Said {
    const AROUND_STOP: [&str; 14] = [
        "no", "nope", "wait", "okay", "ok", "hey", "please", "just", "now", "it", "that", "this",
        "oh", "agent",
    ];
    const SOUNDS: [&str; 12] = [
        "um", "umm", "uh", "uhh", "uhm", "hm", "hmm", "mm", "mmm", "er", "ah", "oh",
    ];
    let words: Vec<String> = (text.split(|c: char| !c.is_alphanumeric() && c != '\''))
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect();
    let is = |word: &String, list: &[&str]| list.contains(&word.as_str());
    if words.iter().all(|word| is(word, &SOUNDS)) {
        return Said::Nothing;
    }
    let stops = words.iter().any(|word| word == "stop")
        && (words.iter()).all(|word| word == "stop" || is(word, &AROUND_STOP));
    match stops {
        true => Said::Stop,
        false => Said::Message(text.to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEP: usize = RATE as usize / 100;

    fn hear(pauses: &mut Pauses, seconds: f32, level: f32, text: &str) -> Option<Pause> {
        for _ in 0..(seconds * 100.).round() as usize {
            pauses.pass(vec![level; STEP], text);
            if let Some(pause) = pauses.reached(text) {
                return Some(pause);
            }
        }
        None
    }

    #[test]
    fn a_finished_sentence_ends_sooner_and_stop_soonest() {
        for (text, before, after) in [
            ("Stop.", 0.4, 0.1),
            ("Fix the test.", 0.75, 0.1),
            ("Fix the", 1.1, 0.2),
        ] {
            let mut pauses = Pauses::new();
            assert_eq!(hear(&mut pauses, 1., 0.1, ""), None);
            pauses.text_changed();
            assert_eq!(hear(&mut pauses, before, 0., text), None);
            assert_eq!(hear(&mut pauses, after, 0., text), Some(Pause::Message));
        }
    }

    #[test]
    fn talking_on_puts_the_end_off_but_not_forever() {
        let mut pauses = Pauses::new();
        assert_eq!(hear(&mut pauses, 0.6, 0., "Fix it."), None);
        assert_eq!(hear(&mut pauses, 0.8, 0.1, "Fix it."), None);
        assert_eq!(hear(&mut pauses, 0.2, 0.1, "Fix it."), Some(Pause::Message));
    }

    #[test]
    fn the_model_gets_nothing_until_its_loud_and_then_what_came_before() {
        let mut pauses = Pauses::new();
        assert_eq!(hear(&mut pauses, 2., 0.0005, ""), Some(Pause::Noise));
        assert!(pauses.restart().is_empty());
        for _ in 0..200 {
            assert!(pauses.pass(vec![0.0005; STEP], "").is_empty());
        }
        let first = pauses.pass(vec![0.02; STEP], "");
        assert_eq!(first.len(), RATE as usize / 2);
        assert_eq!(pauses.pass(vec![0.02; STEP], "").len(), STEP);
    }

    #[test]
    fn a_steady_noise_becomes_the_room() {
        let mut pauses = Pauses::new();
        assert_eq!(hear(&mut pauses, 15., 0.01, ""), Some(Pause::Noise));
        assert!(pauses.restart().is_empty());
        assert!(!pauses.pass(vec![0.05; STEP], "").is_empty());
    }

    #[test]
    fn only_stop_by_itself_stops() {
        for text in [
            "Stop.",
            "stop",
            "No, stop!",
            "Okay, stop that.",
            "Stop. Stop!",
        ] {
            assert_eq!(said(text), Said::Stop, "{text}");
        }
        for text in ["Stop using tabs.", "Don't stop.", "Okay.", "No.", "Wait."] {
            assert_eq!(said(text), Said::Message(text.into()), "{text}");
        }
        for text in ["", "Um.", "Uh, hmm"] {
            assert_eq!(said(text), Said::Nothing, "{text}");
        }
    }
}
