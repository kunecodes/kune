use serde_json::{Value, json};

// The app-server doesn't run slash commands sent as text; these are Kune's own, each sent as
// what Codex's own UI does for it.
#[derive(Clone, PartialEq, Debug)]
pub(super) enum Command {
    // `thread/compact/start`, which takes no instructions: anything after it goes unsaid.
    Compact,
    // `review/start` with this target.
    Review(Value),
    // A turn with this prompt instead of the message's text.
    Init(String),
    // `thread/goal/set`. Empty, it asks what the goal is.
    Goal(String),
    // The words Claude Code takes for it, so they mean the same everywhere.
    ClearGoal,
}

const INIT_PROMPT: &str = "\
Create an AGENTS.md file in the root of this repository: a short guide for coding agents \
working in it. If AGENTS.md already exists, improve it instead, keeping what's still true.

Look at the project before writing: its layout, build files, scripts, tests, CI config, \
linters and recent git history. Keep it concise (roughly 200-400 words), specific to this \
project and actionable, with Markdown headings. Cover what applies:

- Project structure: where the source, tests and assets live.
- Build, test and run commands, each with what it does.
- Coding style: formatting, linting and naming conventions.
- Testing: the frameworks, how to run one test, naming conventions.
- Commits and pull requests: the conventions the git history shows.

Leave out generic advice and anything you can't confirm from the repository.";

// The message's text as Codex would get it, if it starts with one of the commands.
pub(super) fn parse(text: &str) -> Option<Command> {
    let text = text.trim_start();
    let rest = text.strip_prefix('/')?;
    let name = rest.split(char::is_whitespace).next()?;
    let args = rest[name.len()..].trim();
    Some(match name {
        "compact" => Command::Compact,
        "review" => Command::Review(match args {
            "" => json!({ "type": "uncommittedChanges" }),
            instructions => json!({ "type": "custom", "instructions": instructions }),
        }),
        "init" => Command::Init(match args {
            "" => INIT_PROMPT.to_owned(),
            extra => format!("{INIT_PROMPT}\n\nAlso: {extra}"),
        }),
        "goal" => match args.to_lowercase().as_str() {
            "clear" | "stop" | "off" | "reset" | "none" | "cancel" => Command::ClearGoal,
            _ => Command::Goal(args.to_owned()),
        },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_leading_command_is_parsed_with_its_arguments() {
        assert_eq!(parse("/compact"), Some(Command::Compact));
        assert_eq!(parse(" /compact keep the plan"), Some(Command::Compact));
        assert_eq!(
            parse("/review"),
            Some(Command::Review(json!({ "type": "uncommittedChanges" })))
        );
        assert_eq!(
            parse("/review  the auth code\n"),
            Some(Command::Review(
                json!({ "type": "custom", "instructions": "the auth code" })
            ))
        );
        assert_eq!(parse("/init"), Some(Command::Init(INIT_PROMPT.to_owned())));
        let Some(Command::Init(prompt)) = parse("/init mention the docs folder") else {
            panic!("not init");
        };
        assert!(prompt.ends_with("\n\nAlso: mention the docs folder"));
        let goal = |objective: &str| Some(Command::Goal(objective.into()));
        assert_eq!(parse("/goal The tests pass"), goal("The tests pass"));
        assert_eq!(parse("/goal"), goal(""));
        assert_eq!(parse("/goal Clear "), Some(Command::ClearGoal));
        assert_eq!(parse("/goal clear the cache"), goal("clear the cache"));
        for text in [
            "/compacting",
            "/goals",
            "/reviewer",
            "see /review",
            "/",
            "/code-review",
            "",
        ] {
            assert_eq!(parse(text), None, "{text:?}");
        }
    }
}
