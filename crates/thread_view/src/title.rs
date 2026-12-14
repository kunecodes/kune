const MAX_CHARS: usize = 60;
/// Cutting at a word boundary may give back at most this much of the limit.
const MIN_CHARS_AT_WORD: usize = 40;

pub(crate) fn title_from_message(message: &str) -> Option<String> {
    let line = message
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())?;
    if line.chars().count() <= MAX_CHARS {
        return Some(line.to_owned());
    }
    let cut: String = line.chars().take(MAX_CHARS).collect();
    let at_word = cut
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_whitespace())
        .map(|(ix, _)| &cut[..ix])
        .filter(|head| head.chars().count() >= MIN_CHARS_AT_WORD);
    let head = at_word.unwrap_or(&cut).trim_end();
    Some(format!("{head}…"))
}

// Enough of the message to tell what it's about, without paying for a pasted log.
const MAX_PROMPT_CHARS: usize = 4000;

pub(crate) fn title_prompt(message: &str) -> Option<String> {
    let message = message.trim();
    if message.is_empty() {
        return None;
    }
    let message: String = message.chars().take(MAX_PROMPT_CHARS).collect();
    Some(format!(
        "Write a title for a chat with a coding agent that starts with the message below. \
         Say what the user wants in 2 to 6 words, in sentence case, in the message's language, \
         with no quotes and no period at the end. Reply with the title only.\n\n\
         <message>\n{message}\n</message>"
    ))
}

// Models sometimes wrap the title in quotes or markdown, or label it, despite being asked not to.
pub(crate) fn clean_generated(text: &str) -> Option<String> {
    let strip = |line: &str| -> String {
        line.trim_start_matches('#')
            .trim_matches(|c: char| matches!(c, '"' | '\'' | '`' | '*' | '“' | '”'))
            .trim()
            .to_owned()
    };
    let line = strip(text.lines().map(str::trim).find(|line| !line.is_empty())?);
    let line = match line.strip_prefix("Title:").or(line.strip_prefix("title:")) {
        Some(rest) => strip(rest),
        None => line,
    };
    title_from_message(line.trim_end_matches('.').trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_titles_are_cleaned_up() {
        assert_eq!(
            clean_generated("\n\"Fix the flaky reconnect test.\"\n").as_deref(),
            Some("Fix the flaky reconnect test")
        );
        assert_eq!(
            clean_generated("**Title:** Add dark mode").as_deref(),
            Some("Add dark mode")
        );
        assert_eq!(clean_generated(" \"\" "), None);
        assert_eq!(clean_generated(""), None);
    }

    #[test]
    fn prompts_carry_the_message() {
        assert_eq!(title_prompt("  \n "), None);
        let prompt = title_prompt("Fix the build").unwrap();
        assert!(prompt.ends_with("<message>\nFix the build\n</message>"));
        let long = title_prompt(&"x".repeat(10_000)).unwrap();
        assert!(long.chars().count() < MAX_PROMPT_CHARS + 500);
    }

    #[test]
    fn short_messages_use_their_first_line() {
        assert_eq!(
            title_from_message("\n  Fix the build  \nIt fails on Windows").as_deref(),
            Some("Fix the build")
        );
        assert_eq!(title_from_message(" \n\t\n"), None);
    }

    #[test]
    fn long_lines_are_cut_at_a_word() {
        let message =
            "Refactor the reconnect logic so that pending requests are retried after a reconnect";
        let title = title_from_message(message).unwrap();
        assert_eq!(
            title,
            "Refactor the reconnect logic so that pending requests are…"
        );
        assert!(title.chars().count() <= MAX_CHARS + 1);
    }

    #[test]
    fn long_words_are_cut_anywhere() {
        let message = format!("see {}", "x".repeat(100));
        let title = title_from_message(&message).unwrap();
        assert_eq!(title.chars().count(), MAX_CHARS + 1);
        assert!(title.ends_with('…'));

        let wide = "é".repeat(70);
        assert_eq!(
            title_from_message(&wide).unwrap(),
            format!("{}…", "é".repeat(60))
        );
    }
}
