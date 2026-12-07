use std::time::Duration;

use serde_json::Value;

const TIMEOUT: Duration = Duration::from_secs(10);

// The version an npm dist-tag (`latest`, `stable`, …) points at; `None` when the registry can't be reached.
pub async fn npm_version(package: &str, tag: &str) -> Option<String> {
    let client = reqwest::Client::builder().timeout(TIMEOUT).build().ok()?;
    let body = client
        .get(format!("https://registry.npmjs.org/{package}/{tag}"))
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?
        .text()
        .await
        .ok()?;
    let manifest: Value = serde_json::from_str(&body).ok()?;
    manifest["version"].as_str().map(str::to_owned)
}

// Dotted numeric versions; a pre-release or build suffix is ignored.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    parts(candidate) > parts(current)
}

fn parts(version: &str) -> Vec<u64> {
    let mut parts: Vec<u64> = version
        .split(['-', '+'])
        .next()
        .unwrap_or_default()
        .split('.')
        .map(|part| part.parse().unwrap_or(0))
        .collect();
    while parts.last() == Some(&0) {
        parts.pop();
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::is_newer;

    #[test]
    fn versions_compare_by_number() {
        assert!(is_newer("2.1.10", "2.1.9"));
        assert!(is_newer("3.0.0", "2.99.99"));
        assert!(!is_newer("2.1.9", "2.1.10"));
        assert!(!is_newer("2.1.0", "2.1"));
        assert!(!is_newer("2.1.3-beta.1", "2.1.3"));
    }
}
