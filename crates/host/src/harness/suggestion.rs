// A guess at the user's next message longer than this is the agent answering instead.
const MAX_CHARS: usize = 300;
// How Kune lists a message's attachments for the agent; a guess that copies it makes no sense.
const ATTACHMENTS: &str = "Attached files:";

// The guess as one line, unless there's nothing in it worth offering.
pub(super) fn clean(text: &str) -> Option<String> {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let unquoted = (text.strip_prefix('"')).and_then(|text| text.strip_suffix('"'));
    let text = match unquoted {
        Some(inner) if !inner.contains('"') => inner.trim().to_owned(),
        _ => text,
    };
    let offered = text.chars().any(char::is_alphanumeric)
        && text.chars().count() <= MAX_CHARS
        && !text.contains(ATTACHMENTS);
    offered.then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guesses_come_out_as_one_plain_line() {
        assert_eq!(clean("  Run the tests\n").unwrap(), "Run the tests");
        assert_eq!(clean("Fix it,\n\nthen push").unwrap(), "Fix it, then push");
        assert_eq!(clean("\"Run the tests\"").unwrap(), "Run the tests");
        let quotes = r#""a" or "b""#;
        assert_eq!(clean(quotes).unwrap(), quotes);
    }

    #[test]
    fn guesses_with_nothing_to_offer_are_dropped() {
        let long = "word ".repeat(100);
        for text in [
            "",
            " \n",
            "...",
            "\"\"",
            "See Attached files: - /a.png",
            &long,
        ] {
            assert_eq!(clean(text), None, "{text:?}");
        }
    }
}
