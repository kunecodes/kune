use crate::Error;

const SIMILAR: usize = 5;
#[cfg(any(windows, test))]
const LONGEST: usize = 40;

/// The name that's meant by what an agent calls an app, which is often only part of it.
pub(crate) fn find<'a>(wanted: &str, names: &[&'a str]) -> Result<&'a str, Error> {
    let same = |plain: fn(&str) -> String| {
        let wanted = plain(wanted);
        let found = names.iter().find(|name| plain(name) == wanted);
        found.filter(|_| !wanted.is_empty()).copied()
    };
    if let Some(name) = same(|name| name.trim().to_lowercase()).or_else(|| same(squeezed)) {
        return Ok(name);
    }

    let parts = words(wanted);
    let mut matching = some(names, |name| {
        let name = words(name);
        !parts.is_empty() && parts.iter().all(|part| name.contains(part))
    });
    if matching.len() > 1 {
        let start = parts.join(" ");
        let first = some(&matching, |name| words(name).join(" ").starts_with(&start));
        if first.len() == 1 {
            matching = first;
        }
    }
    if let [name] = matching[..] {
        return Ok(name);
    }
    if !matching.is_empty() {
        return Err(Error::SeveralApps {
            name: wanted.into(),
            found: listed(&matching),
        });
    }
    Err(match similar(wanted, names) {
        None => Error::NoApp(wanted.into()),
        Some(similar) => Error::SimilarApps {
            name: wanted.into(),
            similar,
        },
    })
}

/// A few of `names` that share a word with what's wanted, or part of one.
pub(crate) fn similar(wanted: &str, names: &[&str]) -> Option<String> {
    let parts = words(wanted);
    let similar = some(names, |name| {
        (words(name).iter()).any(|word| parts.iter().any(|part| alike(word, part)))
    });
    (!similar.is_empty()).then(|| listed(&similar))
}

/// Whether what a program says about itself is a name. Some only repeat their file's, or never
/// filled it in.
#[cfg(any(windows, test))]
pub(crate) fn is_name(text: &str) -> bool {
    let lower = text.to_lowercase();
    !text.trim().is_empty()
        && text.chars().count() <= LONGEST
        && !text.contains(char::is_control)
        && !lower.starts_with("todo")
        && ![".exe", ".dll"].iter().any(|end| lower.ends_with(end))
}

fn some<'a>(names: &[&'a str], fits: impl Fn(&str) -> bool) -> Vec<&'a str> {
    let mut some: Vec<&str> = Vec::new();
    for name in names {
        if fits(name) && !some.contains(name) {
            some.push(name);
        }
    }
    some
}

pub(crate) fn listed(names: &[&str]) -> String {
    let mut text = names[..names.len().min(SIMILAR)].join(", ");
    if names.len() > SIMILAR {
        text.push_str(" and others");
    }
    text
}

fn words(name: &str) -> Vec<String> {
    // Notepad++ isn't Notepad.
    name.to_lowercase()
        .split(|char: char| !char.is_alphanumeric() && !matches!(char, '+' | '#'))
        .filter(|word| !word.is_empty())
        .map(String::from)
        .collect()
}

fn squeezed(name: &str) -> String {
    words(name).concat()
}

fn alike(word: &str, part: &str) -> bool {
    let long = |text: &str| text.chars().count() >= 3;
    word == part || long(word) && part.contains(word) || long(part) && word.contains(part)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAMES: [&str; 11] = [
        "Google Chrome",
        "Visual Studio Code",
        "Visual Studio 2022",
        "Paint",
        "paint.net",
        "Notepad",
        "OBS Studio (64bit)",
        "Uninstall OBS",
        "Unity",
        "Unity",
        "Unity Hub",
    ];

    #[test]
    fn finds_an_app_by_part_of_its_name() {
        for (wanted, name) in [
            ("paint", "Paint"),
            (" Paint.NET ", "paint.net"),
            ("paintnet", "paint.net"),
            ("chrome", "Google Chrome"),
            ("code", "Visual Studio Code"),
            ("obs", "OBS Studio (64bit)"),
            ("unity", "Unity"),
            ("unityhub", "Unity Hub"),
        ] {
            assert_eq!(find(wanted, &NAMES).unwrap(), name, "{wanted}");
        }
    }

    #[test]
    fn tells_a_name_from_other_descriptions() {
        assert!(["Settings", "Visual Studio Code"].into_iter().all(is_name));
        let long = "Runs in the background and keeps everything else up to date";
        for text in [
            "",
            " ",
            "Notepad.exe",
            "TODO: <File description>",
            "a\nb",
            long,
        ] {
            assert!(!is_name(text), "{text}");
        }
    }

    #[test]
    fn says_what_else_there_is() {
        let told = |wanted| find(wanted, &NAMES).unwrap_err().to_string();
        assert!(told("visual studio").contains("Visual Studio Code, Visual Studio 2022"));
        assert!(told("vs code").contains("Visual Studio Code"));
        assert!(told("notepad++").contains("Notepad"));
        assert!(matches!(find("Figma", &NAMES), Err(Error::NoApp(_))));
        assert!(matches!(find("", &NAMES), Err(Error::NoApp(_))));
    }
}
