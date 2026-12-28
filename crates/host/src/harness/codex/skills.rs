use std::collections::HashSet;

use protocol::{Skill, SkillScope};
use serde_json::Value;

// A `skills/list` reply for one folder: its enabled skills by name. Plugin skills are named
// `plugin:skill`, which is how `$` invokes them.
pub(super) fn parse(result: &Value) -> Vec<Skill> {
    let entries = result["data"].as_array().into_iter().flatten();
    let listed = entries.flat_map(|entry| {
        if let Some(errors) = entry["errors"].as_array().filter(|e| !e.is_empty()) {
            tracing::debug!(?errors, "codex couldn't read some skills");
        }
        entry["skills"].as_array().into_iter().flatten()
    });
    let mut seen = HashSet::new();
    let mut skills: Vec<Skill> = listed
        .filter(|skill| skill["enabled"].as_bool() != Some(false))
        .filter_map(skill)
        .filter(|skill| seen.insert(skill.name.clone()))
        .collect();
    skills.sort_by(|a, b| a.name.cmp(&b.name));
    skills
}

fn skill(skill: &Value) -> Option<Skill> {
    let name = (skill["name"].as_str())
        .map(str::trim)
        .filter(|name| !name.is_empty() && !name.contains(char::is_whitespace))?;
    let text = |value: &Value| {
        (value.as_str())
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    let description = text(&skill["interface"]["shortDescription"])
        .or_else(|| text(&skill["shortDescription"]))
        .or_else(|| text(&skill["description"]));
    // Codex's own (`system`) and an admin's have no scope of Kune's.
    let scope = match skill["scope"].as_str() {
        Some("user") => SkillScope::User,
        Some("repo") => SkillScope::Project,
        _ => SkillScope::Unknown,
    };
    Some(Skill {
        name: name.to_owned(),
        description,
        scope,
    })
}
