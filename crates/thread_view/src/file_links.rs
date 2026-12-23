use percent_encoding::percent_decode_str;

use crate::tools;

// A file in the thread's folder. `path` is relative to that, `line` counts from 1.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct FilePlace {
    pub path: String,
    pub line: Option<u32>,
}

impl FilePlace {
    // `path` as an agent gives it to a tool. `None` outside of `root`.
    pub fn of_path(path: &str, line: Option<u32>, root: &str) -> Option<Self> {
        let path = path.replace('\\', "/");
        let relative = match is_absolute(&path) {
            true => tools::under(&path, root)?,
            false => path,
        };
        let mut names: Vec<&str> = Vec::new();
        for name in relative.split('/') {
            match name {
                "" | "." => {}
                ".." => {
                    names.pop()?;
                }
                name => names.push(name),
            }
        }
        (!names.is_empty()).then(|| Self {
            path: names.join("/"),
            line,
        })
    }

    // As agents link to files: `src/a.rs`, `/repo/src/a.rs:42`, `file:///C:/repo/a.rs#L42`, and
    // `/C:/repo/a.rs:42`, which is Codex's.
    pub fn of_link(url: &str, root: &str) -> Option<Self> {
        let path = match url.strip_prefix("file://") {
            Some(path) => path.strip_prefix("localhost").unwrap_or(path),
            None if has_scheme(url) => return None,
            None => url,
        };
        let (path, fragment) = match path.split_once('#') {
            Some((path, fragment)) => (path, Some(fragment)),
            None => (path, None),
        };
        let path = percent_decode_str(path).decode_utf8().ok()?;
        let path = path
            .strip_prefix('/')
            .filter(|path| has_drive(path))
            .unwrap_or(&path);
        let (path, line) = split_line(path);
        if path.ends_with(['/', '\\']) {
            return None;
        }
        let line = line.or_else(|| leading_number(fragment?.strip_prefix('L')?));
        Self::of_path(path, line, root)
    }
}

fn leading_number(text: &str) -> Option<u32> {
    let end = text.find(|c: char| !c.is_ascii_digit());
    text[..end.unwrap_or(text.len())].parse().ok()
}

// `a.rs:42`, `a.rs:42:7` and `a.rs:42-50` are all at line 42.
fn split_line(path: &str) -> (&str, Option<u32>) {
    let from = path.rfind(['/', '\\']).map_or(0, |at| at + 1);
    let is_place = |rest: &str| {
        rest.starts_with(|c: char| c.is_ascii_digit())
            && (rest.chars()).all(|c| c.is_ascii_digit() || matches!(c, ':' | '-'))
    };
    match path[from..].split_once(':') {
        Some((name, rest)) if !name.is_empty() && is_place(rest) => {
            (&path[..from + name.len()], leading_number(rest))
        }
        _ => (path, None),
    }
}

fn has_drive(path: &str) -> bool {
    matches!(path.as_bytes(), [drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic())
}

fn is_absolute(path: &str) -> bool {
    path.starts_with('/') || has_drive(path)
}

// `https:` and the like, but not `C:/` nor `Makefile:12`.
fn has_scheme(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once(':') else {
        return false;
    };
    scheme.len() > 1
        && !scheme.contains(['/', '\\', '.', '#'])
        && !rest.starts_with(|c: char| c.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[track_caller]
    fn check(url: &str, root: &str, expected: Option<(&str, Option<u32>)>) {
        let expected = expected.map(|(path, line)| FilePlace {
            path: path.into(),
            line,
        });
        assert_eq!(FilePlace::of_link(url, root), expected, "{url}");
    }

    #[test]
    fn links_lead_to_files_in_the_folder() {
        for (url, path, line) in [
            ("src/a.rs", "src/a.rs", None),
            ("./src/../src/a.rs", "src/a.rs", None),
            ("src/a.rs:42", "src/a.rs", Some(42)),
            ("src/a.rs:42:7", "src/a.rs", Some(42)),
            ("src/a.rs:42-50", "src/a.rs", Some(42)),
            ("src/a.rs#L42", "src/a.rs", Some(42)),
            ("src/a.rs#L42-L50", "src/a.rs", Some(42)),
            ("Makefile:12", "Makefile", Some(12)),
            ("docs/a.md#usage", "docs/a.md", None),
            ("my%20file.md", "my file.md", None),
            ("/repo/src/a.rs:42", "src/a.rs", Some(42)),
            ("file:///repo/src/a.rs#L42", "src/a.rs", Some(42)),
            ("file://localhost/repo/a.rs", "a.rs", None),
        ] {
            check(url, "/repo", Some((path, line)));
        }
        for url in [
            r"C:\repo\src\a.rs:42",
            "c:/repo/src/a.rs:42",
            "/C:/repo/src/a.rs:42",
            "file:///C:/repo/src/a.rs:42",
            "file:///c%3A/repo/src/a.rs#L42",
        ] {
            check(url, r"C:\repo", Some(("src/a.rs", Some(42))));
        }
    }

    #[test]
    fn other_links_lead_nowhere() {
        for url in [
            "",
            "#usage",
            "https://kune.codes/a.rs",
            "mailto:a@b.c",
            "vscode://file/repo/a.rs",
            "../other/a.rs",
            "/repository/a.rs",
            "/etc/passwd",
            "/repo",
            "/repo/src/",
            "src/../../a.rs",
        ] {
            check(url, "/repo", None);
        }
    }
}
