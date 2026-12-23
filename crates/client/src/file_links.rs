use percent_encoding::percent_decode_str;
use protocol::LineRange;

// A mentioned file's path and lines, from `file_mention` without its `@`.
pub fn split_mention(text: &str) -> (&str, Option<LineRange>) {
    let split = || {
        let (path, lines) = text.rsplit_once(':')?;
        let (start, end) = lines.split_once('-').unwrap_or((lines, lines));
        let number = |digits: &str| {
            let plain = digits.bytes().all(|b| b.is_ascii_digit());
            digits.parse().ok().filter(|_| plain)
        };
        let lines = LineRange {
            start: number(start)?,
            end: number(end)?,
        };
        (!path.is_empty()).then_some((path, Some(lines)))
    };
    split().unwrap_or((text, None))
}

// A file in a project's or worktree's folder, the `root` here. `path` is relative to that, `line` counts from 1.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct FilePlace {
    pub path: String,
    pub line: Option<u32>,
}

impl FilePlace {
    // `path` as an agent gives it to a tool. `None` outside of `root`.
    pub fn of_path(path: &str, line: Option<u32>, root: &str) -> Option<Self> {
        let path = path.replace('\\', "/");
        let relative = match is_absolute(&path) {
            true => under(&path, root)?,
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
        let (path, line) = split_link(url)?;
        Self::of_path(&path, line, root)
    }

    // As a file links to another, from the folder it's in. `document` is relative to `root`,
    // which `/docs/a.md` starts at, as on GitHub.
    pub fn of_document_link(url: &str, document: &str, root: &str) -> Option<Self> {
        let (path, line) = split_link(url)?;
        let path = path.replace('\\', "/");
        let path = match is_absolute(&path) {
            true => match under(&path, root) {
                Some(path) => path,
                None => path.strip_prefix('/')?.to_owned(),
            },
            false => match document.rsplit_once('/') {
                Some((folder, _)) => format!("{folder}/{path}"),
                None => path,
            },
        };
        Self::of_path(&path, line, root)
    }
}

// The path, as it's on disk, and the line.
fn split_link(url: &str) -> Option<(String, Option<u32>)> {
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
    (!path.is_empty()).then(|| (path.to_owned(), line))
}

// The rest of a path with `/` between names after `root`. `None` if it isn't in it.
pub fn under(path: &str, root: &str) -> Option<String> {
    let root = root.replace('\\', "/");
    let root = root.trim_end_matches('/');
    let start = path.get(..root.len())?;
    // Agents don't always write the drive as the project has it, nor the rest as it's on disk.
    let windows = root.as_bytes().get(1) == Some(&b':');
    let same = start == root || (windows && start.eq_ignore_ascii_case(root));
    let rest = path[root.len()..].strip_prefix('/')?;
    same.then(|| rest.to_owned())
}

// A path an agent may mean by inline code. That there's such a file isn't known yet.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct CodePath {
    pub path: String,
    pub line: Option<u32>,
    // It says where from, so a file elsewhere whose path ends the same isn't meant.
    pub exact: bool,
}

impl CodePath {
    pub fn of(code: &str, root: &str) -> Option<Self> {
        const NEVER: &[char] = &['*', '?', '<', '>', '|', '"', '`'];
        if code.len() > 500
            || code.contains(NEVER)
            || code.contains(|c: char| c.is_whitespace() || c.is_control())
            || code.contains("://")
        {
            return None;
        }
        let (path, fragment) = match code.split_once("#L") {
            Some((path, line)) => (path, Some(line)),
            None => (code, None),
        };
        let (path, line) = split_line(path);
        let line = line.or_else(|| leading_number(fragment?));
        // `std::fs`, `key:value`; and on Windows `a.rs:x` is a hidden part of `a.rs`.
        let rest = if has_drive(path) { &path[2..] } else { path };
        if rest.contains(':') || path.ends_with(['/', '\\']) {
            return None;
        }
        // Words, versions and commands (`build`, `1.0`) aren't files, even with one of that name
        // around. `Makefile` and `LICENSE` are.
        let is_file_name =
            path.contains(['.', '/', '\\']) || path.starts_with(|c: char| c.is_uppercase());
        if !is_file_name || !path.contains(char::is_alphabetic) {
            return None;
        }
        let exact = is_absolute(path) || path.starts_with('.') && path.contains(['/', '\\']);
        let FilePlace { path, line } = FilePlace::of_path(path, line, root)?;
        Some(Self { path, line, exact })
    }
}

fn leading_number(text: &str) -> Option<u32> {
    let end = text.find(|c: char| !c.is_ascii_digit());
    text[..end.unwrap_or(text.len())].parse().ok()
}

// `a.rs:42`, `a.rs:42:7`, `a.rs:42-50` and `a.rs:42,50` are all at line 42.
fn split_line(path: &str) -> (&str, Option<u32>) {
    let from = path.rfind(['/', '\\']).map_or(0, |at| at + 1);
    let is_place = |rest: &str| {
        rest.starts_with(|c: char| c.is_ascii_digit())
            && (rest.chars()).all(|c| c.is_ascii_digit() || matches!(c, ':' | '-' | '–' | ','))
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
    fn a_files_links_start_at_its_folder() {
        for (url, path, line) in [
            ("b.md", "docs/crates/b.md", None),
            ("./b.md#usage", "docs/crates/b.md", None),
            ("../a%20b.md", "docs/a b.md", None),
            ("../../src/a.rs#L4", "src/a.rs", Some(4)),
            (r"..\a.md", "docs/a.md", None),
            ("/src/a.rs:4", "src/a.rs", Some(4)),
            ("/repo/src/a.rs", "src/a.rs", None),
            ("file:///repo/src/a.rs", "src/a.rs", None),
        ] {
            let place = FilePlace::of_document_link(url, "docs/crates/a.md", "/repo").unwrap();
            assert_eq!((place.path.as_str(), place.line), (path, line), "{url}");
        }
        for url in [
            "../../../a.md",
            "C:/a.md",
            "https://kune.codes",
            "../",
            "#usage",
        ] {
            let place = FilePlace::of_document_link(url, "docs/crates/a.md", "/repo");
            assert_eq!(place, None, "{url}");
        }
        let place = FilePlace::of_document_link("docs/a.md", "README.md", "/repo").unwrap();
        assert_eq!(place.path, "docs/a.md");
    }

    #[test]
    fn mentions_split_into_path_and_lines() {
        for lines in [None, Some((4, 4)), Some((40, 52))] {
            let lines = lines.map(|(start, end)| LineRange { start, end });
            for path in ["src/a file.rs", r"C:\code\a.rs", "/a/b"] {
                let text = protocol::file_mention(path, lines);
                assert_eq!(split_mention(&text[1..]), (path, lines));
            }
        }
        for text in ["a:b", "a.rs:", "a.rs:4-", "a.rs:+4", ":4", "C:/4"] {
            assert_eq!(split_mention(text), (text, None));
        }
    }

    #[test]
    fn code_can_name_a_file() {
        for (code, path, line, exact) in [
            ("src/a.rs", "src/a.rs", None, false),
            ("src/a.rs:42", "src/a.rs", Some(42), false),
            ("a.rs:42-50", "a.rs", Some(42), false),
            ("a.rs#L42-L50", "a.rs", Some(42), false),
            (r"src\a.rs", "src/a.rs", None, false),
            ("Makefile", "Makefile", None, false),
            (".gitignore", ".gitignore", None, false),
            (
                "app/[id]/(shop)/page.tsx",
                "app/[id]/(shop)/page.tsx",
                None,
                false,
            ),
            ("c#/a.cs", "c#/a.cs", None, false),
            ("./a.rs", "a.rs", None, true),
            (".github/a.yml", ".github/a.yml", None, true),
            ("/repo/src/a.rs:7", "src/a.rs", Some(7), true),
        ] {
            let expected = CodePath {
                path: path.into(),
                line,
                exact,
            };
            assert_eq!(CodePath::of(code, "/repo"), Some(expected), "{code}");
        }
        let windows = CodePath::of(r"C:\repo\src\a.rs:7", r"C:\repo").unwrap();
        assert_eq!((windows.path.as_str(), windows.line), ("src/a.rs", Some(7)));
        assert!(windows.exact);
    }

    #[test]
    fn other_code_never_does() {
        for code in [
            "",
            "build",
            "dev",
            "1.0.3",
            "42",
            "...",
            "/",
            "src/",
            "std::fs",
            "a.rs:main",
            "key:value",
            "src/*.rs",
            "cargo test",
            "Vec<String>",
            "https://kune.codes/a.rs",
            "../a.rs",
            "/etc/hosts",
            "a.rs\nb.rs",
        ] {
            assert_eq!(CodePath::of(code, "/repo"), None, "{code}");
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
