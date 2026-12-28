use std::{collections::HashSet, path::Path};

use protocol::{Skill, SkillScope};
use serde_json::Value;

use super::cli;
use crate::harness::HarnessError;

// As Grok finds them for the folder.
pub(super) async fn find(binary: &Path, root: &Path) -> Result<Vec<Skill>, HarnessError> {
    let answer = cli::read_from(cli::command_in(binary, root), &["inspect", "--json"]).await?;
    Ok(parse(&answer))
}

// The first of a name is the one Grok runs.
fn parse(answer: &Value) -> Vec<Skill> {
    let mut seen = HashSet::new();
    let mut skills: Vec<Skill> = (answer["skills"].as_array().into_iter().flatten())
        .filter(|skill| skill["userInvocable"] != false && skill["disabled"] != true)
        .filter_map(skill)
        .filter(|skill| seen.insert(skill.name.clone()))
        .collect();
    skills.sort_by(|a, b| a.name.cmp(&b.name));
    skills
}

fn skill(skill: &Value) -> Option<Skill> {
    let name = (skill["invocableAs"].as_str())
        .or_else(|| skill["name"].as_str())
        .filter(|name| !name.is_empty() && !name.contains(char::is_whitespace))?;
    // Sessions only know Grok's own by another prefix than `inspect` gives.
    let name = match name.strip_prefix("bundled:") {
        Some(name) => format!("builtin:{name}"),
        None => name.to_owned(),
    };
    let description = (skill["description"].as_str())
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned);
    let scope = match skill["source"]["type"].as_str() {
        Some("user") => SkillScope::User,
        Some("project") => SkillScope::Project,
        _ => SkillScope::Unknown,
    };
    Some(Skill {
        name,
        description,
        scope,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn lists_what_can_be_run_by_the_name_that_runs_it() {
        let skill = |name: &str, scope: &str, more: Value| {
            let mut skill = json!({
                "name": name,
                "description": format!("{name} ({scope})"),
                "source": { "type": scope },
                "userInvocable": true,
            });
            let fields = skill.as_object_mut().unwrap();
            fields.extend(more.as_object().unwrap().clone());
            skill
        };
        let answer = json!({ "skills": [
            skill("deploy", "project", json!({})),
            skill("compact", "project", json!({ "invocableAs": "local:compact" })),
            skill("deploy", "user", json!({})),
            skill("off", "user", json!({ "disabled": true })),
            skill("hidden", "user", json!({ "userInvocable": false })),
            skill("pdf", "user", json!({ "description": " " })),
            skill("imagine", "bundled", json!({ "invocableAs": "bundled:imagine" })),
        ]});
        let found = parse(&answer);
        let found: Vec<_> = (found.iter())
            .map(|s| (s.name.as_str(), s.description.as_deref(), s.scope))
            .collect();
        assert_eq!(
            found,
            [
                (
                    "builtin:imagine",
                    Some("imagine (bundled)"),
                    SkillScope::Unknown
                ),
                ("deploy", Some("deploy (project)"), SkillScope::Project),
                (
                    "local:compact",
                    Some("compact (project)"),
                    SkillScope::Project
                ),
                ("pdf", None, SkillScope::User),
            ]
        );
        assert!(parse(&json!({})).is_empty());
    }

    #[tokio::test]
    #[ignore = "runs this machine's grok"]
    async fn the_real_cli_lists_its_own() {
        let binary = which::which("grok").expect("grok on PATH");
        let root = tempfile::tempdir().unwrap();
        let skills = find(&binary, root.path()).await.unwrap();
        assert!(skills.iter().any(|skill| skill.name == "create-skill"));
    }
}
