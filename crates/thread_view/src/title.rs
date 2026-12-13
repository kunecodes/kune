const MAX_CHARS: usize = 60;
/// Cutting at a word boundary may give back at most this much of the limit.
const MIN_CHARS_AT_WORD: usize = 40;

/// A thread title from its first message: the first non-blank line, cut to about 60
/// characters at a word boundary, with "…" when cut. `None` for a blank message.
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

#[cfg(test)]
mod tests {
    use super::*;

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
