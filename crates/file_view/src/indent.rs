use gpui_base::input::TabSize;

const MAX_LINES: usize = 2_000;

// What Tab types: what the file does already, or what's usual for its language.
pub(crate) fn of(text: &str, language: &str) -> TabSize {
    let usual = usual(language);
    let (mut tabs, mut spaced) = (0, 0);
    // How often a line is this much deeper than the one before.
    let mut steps = [0_usize; 9];
    let mut before = 0;
    for line in text.lines().take(MAX_LINES) {
        let trimmed = line.trim_start_matches([' ', '\t']);
        // Those in comments (` * …`) are only a space in.
        if trimmed.is_empty() || trimmed.starts_with('*') {
            continue;
        }
        if line.starts_with('\t') {
            tabs += 1;
            continue;
        }
        let depth = line.len() - trimmed.len();
        spaced += usize::from(depth > 0);
        if let Some(step) = depth.checked_sub(before)
            && let Some(count) = steps.get_mut(step)
        {
            *count += 1;
        }
        before = depth;
    }
    let (step, count) = ([2, 4, 8, 3].map(|step| (step, steps[step])).into_iter())
        .rev()
        .max_by_key(|(_, count)| *count)
        .unwrap_or_default();
    if tabs > spaced {
        TabSize {
            tab_size: 4,
            hard_tabs: true,
        }
    } else if count > 0 {
        TabSize {
            tab_size: step,
            hard_tabs: false,
        }
    } else {
        usual
    }
}

fn usual(language: &str) -> TabSize {
    let (tab_size, hard_tabs) = match language.to_ascii_lowercase().as_str() {
        "go" | "makefile" | "mk" => (4, true),
        "rs" | "py" | "java" | "kt" | "cs" | "c" | "h" | "cpp" | "hpp" | "cc" | "swift" | "php"
        | "toml" | "ps1" | "sql" => (4, false),
        _ => (2, false),
    };
    TabSize {
        tab_size,
        hard_tabs,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indentation_is_the_files_own() {
        for (text, language, expected) in [
            ("", "rs", (4, false)),
            ("", "ts", (2, false)),
            ("", "Makefile", (4, true)),
            ("a\n\tb\n\t\tc\n", "ts", (4, true)),
            ("a {\n  b {\n    c\n  }\n}\n", "rs", (2, false)),
            ("a {\n    b {\n        c\n    }\n}\n", "ts", (4, false)),
            (
                "/**\n * a\n * b\n */\nfn a() {\n    b\n}\n",
                "ts",
                (4, false),
            ),
            ("a:\n   - b\n", "yml", (3, false)),
            ("a\nb\n", "py", (4, false)),
        ] {
            let got = of(text, language);
            assert_eq!((got.tab_size, got.hard_tabs), expected, "{text:?}");
        }
    }
}
