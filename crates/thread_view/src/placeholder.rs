// What a message sent now would be, which the composer's placeholder goes by.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Moment {
    New,
    Reply,
    Stopped,
    Queue,
    Steer,
    Interrupt,
}

impl Moment {
    // Kept short: one that doesn't fit beside the controls puts the composer on two rows. The
    // first takes the place of a tip that doesn't apply, so it can't be one.
    fn lines(self) -> &'static [&'static str] {
        match self {
            Self::New => &[
                "What are we building?",
                "What needs fixing?",
                "Ask anything, @ for files",
                "What's next?",
                "Describe a task or ask a question",
                "Ask anything, / for commands",
                "What should we work on?",
                "Start with an idea or a bug",
                "Ask anything, $ for skills",
            ],
            Self::Reply => &[
                "Ask for a follow-up",
                "What's next?",
                "Follow up, @ for files",
                "Anything to change?",
                "What should it do next?",
                "Follow up, / for commands",
                "Anything else?",
                "Ask a question or for a change",
                "Follow up, $ for skills",
            ],
            Self::Stopped => &["What should it do instead?"],
            Self::Queue => &["Queue a follow-up"],
            Self::Steer => &["Steer the agent"],
            Self::Interrupt => &["Stop it and send something else"],
        }
    }

    // `opens` is whether typing a sigil would bring up its menu.
    pub fn line(self, pick: usize, opens: impl FnOnce(char) -> bool) -> &'static str {
        let lines = self.lines();
        let line = lines[pick % lines.len()];
        match sigil(line) {
            Some(sigil) if !opens(sigil) => lines[0],
            _ => line,
        }
    }
}

pub(crate) const LISTENING: &str = "Listening";
pub(crate) const KEEP_HOLDING: &str = "Keep holding for voice";
pub(crate) const NO_SOUND: &str = "No sound from the microphone";

fn sigil(line: &str) -> Option<char> {
    line.chars().find(|c| matches!(c, '@' | '/' | '$'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tips_show_only_where_they_work() {
        for moment in [Moment::New, Moment::Reply] {
            let shown = |opens: bool| {
                (0..moment.lines().len())
                    .filter_map(|pick| sigil(moment.line(pick, |_| opens)))
                    .collect::<Vec<_>>()
            };
            assert_eq!(shown(true), ['@', '/', '$']);
            assert!(shown(false).is_empty());
        }
    }
}
