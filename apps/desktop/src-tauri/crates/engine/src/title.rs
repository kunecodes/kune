const TITLE_MAX: usize = 60;

// The prompt's first non-empty line, whitespace collapsed, cut to `TITLE_MAX` chars.
pub fn title_from(prompt: &str) -> String {
    let line = prompt
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("New thread");
    let title = line.split_whitespace().collect::<Vec<_>>().join(" ");
    if title.chars().count() <= TITLE_MAX {
        return title;
    }
    let cut: String = title.chars().take(TITLE_MAX - 1).collect();
    format!("{}…", cut.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_come_from_the_first_line() {
        assert_eq!(
            title_from("\n  fix   the login bug \nmore details"),
            "fix the login bug"
        );
        assert_eq!(title_from("  \n "), "New thread");

        let long = title_from(&"wörd ".repeat(30));
        assert_eq!(long.chars().count(), TITLE_MAX);
        assert!(long.ends_with("wörd…"));
    }
}
