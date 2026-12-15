use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};

use protocol::{Skill, SkillScope};

// What Claude Code offers as `/name`: skills (`skills/<name>/SKILL.md`) and the older custom
// commands (`commands/<name>.md`), the user's (in its config folder) before the project's
// (`.claude` in the root), as Claude Code itself picks when two share a name.
pub(super) fn find(config_dir: Option<&Path>, root: &Path) -> Vec<Skill> {
    let project = root.join(".claude");
    let places = [
        (config_dir, SkillScope::User),
        (Some(project.as_path()), SkillScope::Project),
    ];
    let mut seen = HashSet::new();
    let mut skills = Vec::new();
    for (dir, scope) in places {
        let Some(dir) = dir else { continue };
        let found = skill_files(&dir.join("skills"))
            .chain(command_files(&dir.join("commands")))
            .filter_map(|(name, path)| read(name, &path, scope));
        for skill in found {
            if seen.insert(skill.name.clone()) {
                skills.push(skill);
            }
        }
    }
    skills.sort_by(|a, b| a.name.cmp(&b.name));
    skills
}

fn entries(dir: &Path) -> impl Iterator<Item = PathBuf> + use<> {
    let mut paths: Vec<PathBuf> = (fs::read_dir(dir).into_iter().flatten().flatten())
        .map(|entry| entry.path())
        .collect();
    paths.sort();
    paths.into_iter()
}

fn skill_files(dir: &Path) -> impl Iterator<Item = (String, PathBuf)> + use<> {
    entries(dir).filter_map(|path| {
        let file = path.join("SKILL.md");
        let name = path.file_name()?.to_str()?.to_owned();
        file.is_file().then_some((name, file))
    })
}

fn command_files(dir: &Path) -> impl Iterator<Item = (String, PathBuf)> + use<> {
    entries(dir).filter_map(|path| {
        if !path.is_file() || path.extension()? != "md" {
            return None;
        }
        Some((path.file_stem()?.to_str()?.to_owned(), path))
    })
}

fn read(name: String, path: &Path, scope: SkillScope) -> Option<Skill> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) => {
            tracing::debug!(path = %path.display(), %error, "couldn't read a skill");
            return None;
        }
    };
    let (fields, body) = frontmatter(&text);
    let field = |key: &str| {
        (fields.iter())
            .find(|(k, _)| k == key)
            .map(|(_, value)| value.as_str())
            .filter(|value| !value.is_empty())
    };
    if field("user-invocable") == Some("false") {
        return None;
    }
    let name = field("name")
        .filter(|name| valid(name))
        .map_or(name, str::to_owned);
    if !valid(&name) {
        return None;
    }
    let description = field("description").map(str::to_owned).or_else(|| {
        (body.lines().map(str::trim))
            .find(|line| !line.is_empty() && !line.starts_with('#'))
            .map(str::to_owned)
    });
    Some(Skill {
        name,
        description,
        scope,
    })
}

fn valid(name: &str) -> bool {
    !name.is_empty() && !name.contains(|c: char| c.is_whitespace() || c == '/' || c == '\\')
}

// Enough YAML for these files: `key: value` lines, quoted or not, and block scalars (`>`,
// `|`) whose indented lines are joined with spaces.
fn frontmatter(text: &str) -> (Vec<(String, String)>, &str) {
    let text = text.trim_start_matches('\u{feff}');
    let mut lines = text.split_inclusive('\n');
    if lines.next().map(str::trim_end) != Some("---") {
        return (Vec::new(), text);
    }
    let mut fields: Vec<(String, String)> = Vec::new();
    let mut block = false;
    let mut offset = text.find('\n').map_or(text.len(), |i| i + 1);
    for line in lines {
        offset += line.len();
        let line = line.trim_end();
        if line == "---" {
            return (fields, &text[offset..]);
        }
        let indented = line.starts_with([' ', '\t']);
        if indented && block {
            if let Some((_, value)) = fields.last_mut() {
                if !value.is_empty() {
                    value.push(' ');
                }
                value.push_str(line.trim());
            }
            continue;
        }
        block = false;
        if indented {
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        block = matches!(value, "" | ">" | "|" | ">-" | "|-" | ">+" | "|+");
        let value = if block { "" } else { unquote(value) };
        fields.push((key.trim().to_owned(), value.to_owned()));
    }
    (Vec::new(), text)
}

fn unquote(value: &str) -> &str {
    for quote in ['"', '\''] {
        if let Some(inner) = (value.strip_prefix(quote)).and_then(|v| v.strip_suffix(quote)) {
            return inner;
        }
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn summary(skills: &[Skill]) -> Vec<(&str, Option<&str>, SkillScope)> {
        (skills.iter())
            .map(|s| (s.name.as_str(), s.description.as_deref(), s.scope))
            .collect()
    }

    #[test]
    fn finds_the_users_and_the_projects_skills_and_commands() {
        let config = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let user = config.path();
        let project = root.path().join(".claude");
        write(
            &user.join("skills/pdf/SKILL.md"),
            "---\nname: pdf\ndescription: \"Work with PDFs\"\n---\n# PDF\n",
        );
        write(
            &user.join("skills/hidden/SKILL.md"),
            "---\nuser-invocable: false\n---\n",
        );
        write(&user.join("skills/empty/README.md"), "no skill file");
        write(
            &project.join("skills/deploy/SKILL.md"),
            "---\ndescription: >\n  Ships the app\n  to production\n---\n",
        );
        write(
            &project.join("skills/pdf/SKILL.md"),
            "---\ndescription: The project's own\n---\n",
        );
        write(
            &project.join("commands/fix-issue.md"),
            "# Fix\n\nFix the issue in $ARGUMENTS\n",
        );
        write(&project.join("commands/notes.txt"), "not a command");
        let skills = find(Some(user), root.path());
        assert_eq!(
            summary(&skills),
            [
                (
                    "deploy",
                    Some("Ships the app to production"),
                    SkillScope::Project
                ),
                (
                    "fix-issue",
                    Some("Fix the issue in $ARGUMENTS"),
                    SkillScope::Project
                ),
                ("pdf", Some("Work with PDFs"), SkillScope::User),
            ]
        );
    }

    #[test]
    fn no_folders_no_skills() {
        let root = tempfile::tempdir().unwrap();
        assert!(find(None, root.path()).is_empty());
    }

    #[test]
    fn reads_frontmatter_fields_and_the_body_after_it() {
        let (fields, body) =
            frontmatter("---\r\nname: 'review'\r\ndescription: |\r\n  a\r\n  b\r\n---\r\nBody\r\n");
        assert_eq!(
            fields,
            [
                ("name".to_owned(), "review".to_owned()),
                ("description".to_owned(), "a b".to_owned())
            ]
        );
        assert_eq!(body, "Body\r\n");
        let (fields, body) = frontmatter("no frontmatter");
        assert!(fields.is_empty());
        assert_eq!(body, "no frontmatter");
    }
}
