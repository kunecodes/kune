const FUZZY_MIN: usize = 3;

// Text to search, and what a match in it costs on top: less telling text costs more.
pub(crate) struct Field<'a> {
    pub text: &'a str,
    pub cost: u32,
    // Also matches with letters left out. Long prose would match nearly anything.
    pub fuzzy: bool,
}

// How well the fields match, lower being better. Every word of the query has to be somewhere.
// `query` is lowercase.
pub(crate) fn score(query: &str, fields: &[Field]) -> Option<u32> {
    let texts: Vec<String> = fields.iter().map(|f| f.text.to_lowercase()).collect();
    query.split_whitespace().try_fold(0, |total, word| {
        let best = (fields.iter().zip(&texts))
            .filter_map(|(field, text)| Some(field.cost + word_score(word, text, field.fuzzy)?))
            .min()?;
        Some(total + best)
    })
}

fn word_score(word: &str, text: &str, fuzzy: bool) -> Option<u32> {
    if text.starts_with(word) {
        return Some(0);
    }
    if text
        .match_indices(word)
        .any(|(ix, _)| starts_word(text, ix))
    {
        return Some(1);
    }
    if text.contains(word) {
        return Some(3);
    }
    if !fuzzy {
        return None;
    }
    let initials: String = (text.split(|c: char| !c.is_alphanumeric()))
        .filter_map(|word| word.chars().next())
        .collect();
    let letters = word.chars().count();
    if letters > 1 && initials.contains(word) {
        return Some(4);
    }
    (letters >= FUZZY_MIN && has_letters(word, text)).then_some(8)
}

fn starts_word(text: &str, ix: usize) -> bool {
    (text[..ix].chars().next_back()).is_none_or(|before| !before.is_alphanumeric())
}

// The word's letters in order inside one word of the text, from its first: "setngs" in
// "settings".
fn has_letters(word: &str, text: &str) -> bool {
    text.split(|c: char| !c.is_alphanumeric()).any(|text| {
        let mut letters = text.chars();
        text.chars().next() == word.chars().next()
            && word.chars().all(|c| letters.any(|letter| letter == c))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn title(query: &str, text: &str) -> Option<u32> {
        let field = Field {
            text,
            cost: 0,
            fuzzy: true,
        };
        score(query, &[field])
    }

    #[test]
    fn closer_matches_score_better() {
        let ranked = [
            "Tab bar",
            "Close tab",
            "Stable",
            "Try a button",
            "Turn a blob",
        ];
        let scores: Vec<_> = ranked.iter().map(|text| title("tab", text)).collect();
        assert_eq!(scores, [Some(0), Some(1), Some(3), Some(4), Some(4)]);
        assert_eq!(title("tab", "Thumbtack trabant"), Some(8));
    }

    #[test]
    fn forgives_missing_letters_and_takes_initials() {
        assert!(title("setngs", "Settings").is_some());
        assert!(title("nt", "New thread").is_some());
        assert!(title("tab close", "Close tab").is_some());
        assert_eq!(title("close window", "Close tab"), None);
        // Letters spread over several words are chance.
        assert_eq!(title("cost", "Close other tabs"), None);
    }

    #[test]
    fn prose_matches_only_as_written() {
        let prose = |query| {
            let field = Field {
                text: "Shows or hides the sidebar",
                cost: 4,
                fuzzy: false,
            };
            score(query, &[field])
        };
        assert_eq!(prose("hides"), Some(5));
        assert_eq!(prose("sdbar"), None);
    }
}
