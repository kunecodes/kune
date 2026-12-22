use std::ops::Range;

use protocol::HarnessId;
use ui::IconName;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SlashCommand {
    pub name: &'static str,
    pub description: &'static str,
    pub icon: IconName,
    // A new thread's title when its first message is just the command.
    pub title: &'static str,
    // Only in a thread that has something in it.
    pub needs_conversation: bool,
}

const COMPACT: SlashCommand = SlashCommand {
    name: "compact",
    description: "Summarize the conversation to free up context",
    icon: IconName::Layers,
    title: "Compact conversation",
    needs_conversation: true,
};

const GOAL: SlashCommand = SlashCommand {
    name: "goal",
    description: "Keep working until what you describe is true",
    icon: IconName::Target,
    title: "Goal",
    needs_conversation: false,
};

const CLAUDE_CODE: &[SlashCommand] = &[
    COMPACT,
    GOAL,
    SlashCommand {
        name: "init",
        description: "Write a CLAUDE.md guide for this project",
        icon: IconName::DocumentAdd,
        title: "Set up CLAUDE.md",
        needs_conversation: false,
    },
    SlashCommand {
        name: "code-review",
        description: "Review the current changes for bugs",
        icon: IconName::CodeScan,
        title: "Code review",
        needs_conversation: false,
    },
    SlashCommand {
        name: "simplify",
        description: "Clean up the changed code and apply the fixes",
        icon: IconName::MagicStick,
        title: "Simplify changes",
        needs_conversation: false,
    },
    SlashCommand {
        name: "security-review",
        description: "Check the branch's changes for security issues",
        icon: IconName::ShieldKeyhole,
        title: "Security review",
        needs_conversation: false,
    },
];

const CODEX: &[SlashCommand] = &[
    COMPACT,
    GOAL,
    SlashCommand {
        name: "init",
        description: "Write an AGENTS.md guide for this project",
        icon: IconName::DocumentAdd,
        title: "Set up AGENTS.md",
        needs_conversation: false,
    },
    SlashCommand {
        name: "review",
        description: "Review the current changes for bugs, or what you describe",
        icon: IconName::CodeScan,
        title: "Code review",
        needs_conversation: false,
    },
];

pub(crate) const SKILL_ICON: IconName = IconName::LightbulbBolt;

fn all(harness: &HarnessId) -> &'static [SlashCommand] {
    match harness {
        id if *id == HarnessId::CLAUDE_CODE => CLAUDE_CODE,
        id if *id == HarnessId::CODEX => CODEX,
        _ => &[],
    }
}

pub(crate) fn commands(harness: &HarnessId, conversation: bool) -> Vec<SlashCommand> {
    (all(harness).iter())
        .filter(|command| conversation || !command.needs_conversation)
        .copied()
        .collect()
}

// A message starting with a command's `/name` runs it, so it shows as the command's pill.
// Any harness's: the pill only needs its name and icon.
pub(crate) fn leading(text: &str) -> Option<(Range<usize>, SlashCommand)> {
    let name = text.strip_prefix('/')?.split(char::is_whitespace).next()?;
    let command = (CLAUDE_CODE.iter().chain(CODEX)).find(|command| command.name == name)?;
    Some((0..1 + name.len(), *command))
}

// The harness's own command a message starts with.
pub(crate) fn leading_for(harness: &HarnessId, text: &str) -> Option<(Range<usize>, SlashCommand)> {
    let name = text.strip_prefix('/')?.split(char::is_whitespace).next()?;
    let command = all(harness).iter().find(|command| command.name == name)?;
    Some((0..1 + name.len(), *command))
}

// A message that gives up the goal, in any of the words the harnesses take for it.
pub(crate) fn clears_goal(text: &str) -> bool {
    let word = (leading(text)).filter(|(_, command)| *command == GOAL);
    word.is_some_and(|(range, _)| {
        matches!(
            text[range.end..].trim().to_lowercase().as_str(),
            "clear" | "stop" | "off" | "reset" | "none" | "cancel"
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_is_offered_once_there_is_a_conversation_and_the_rest_always() {
        let names = |harness, conversation| -> Vec<_> {
            (commands(&harness, conversation).iter())
                .map(|command| command.name)
                .collect()
        };
        let reviews = ["code-review", "simplify", "security-review"];
        let claude = |conversation| names(HarnessId::CLAUDE_CODE, conversation);
        assert_eq!(
            claude(true),
            [&["compact", "goal", "init"][..], &reviews].concat()
        );
        assert_eq!(claude(false), [&["goal", "init"][..], &reviews].concat());
        assert_eq!(
            names(HarnessId::CODEX, true),
            ["compact", "goal", "init", "review"]
        );
        assert_eq!(names(HarnessId::CODEX, false), ["goal", "init", "review"]);
        assert!(names(HarnessId::RAW_PTY, true).is_empty());
    }

    #[test]
    fn a_leading_command_name_is_its_command() {
        let leading = |text| leading(text).map(|(range, command)| (range, command.name));
        assert_eq!(leading("/compact"), Some((0..8, "compact")));
        assert_eq!(leading("/compact keep the plan"), Some((0..8, "compact")));
        assert_eq!(leading("/init"), Some((0..5, "init")));
        assert_eq!(leading("/code-review 123"), Some((0..12, "code-review")));
        assert_eq!(leading("/compacting"), None);
        assert_eq!(leading("/usr/bin"), None);
        assert_eq!(leading("see /compact"), None);
        assert_eq!(leading("/review auth"), Some((0..7, "review")));
    }

    #[test]
    fn a_goal_is_cleared_by_a_word_of_its_own() {
        assert!(clears_goal("/goal clear"));
        assert!(clears_goal("/goal  Stop "));
        assert!(!clears_goal("/goal"));
        assert!(!clears_goal("/goal clear the build warnings"));
        assert!(!clears_goal("clear"));
        assert!(!clears_goal("/compact clear"));
    }

    #[test]
    fn a_harness_runs_only_its_own_commands() {
        let title = |harness, text| leading_for(&harness, text).map(|(_, command)| command.title);
        assert_eq!(
            title(HarnessId::CLAUDE_CODE, "/init"),
            Some("Set up CLAUDE.md")
        );
        assert_eq!(title(HarnessId::CODEX, "/init"), Some("Set up AGENTS.md"));
        assert_eq!(title(HarnessId::CODEX, "/code-review"), None);
        assert_eq!(title(HarnessId::CLAUDE_CODE, "/review"), None);
    }
}
