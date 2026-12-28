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
