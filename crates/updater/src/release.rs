use std::collections::HashMap;

use semver::Version;
use serde::Deserialize;
use settings::UpdateChannel;

use crate::manifest::{MANIFEST, SIGNATURE};

#[derive(Debug, Deserialize)]
pub(crate) struct GithubRelease {
    tag_name: String,
    html_url: String,
    body: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GithubAsset>,
}

#[derive(Debug, Deserialize)]
struct GithubAsset {
    name: String,
    browser_download_url: String,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Release {
    pub version: Version,
    // Markdown.
    pub notes: String,
    // On GitHub.
    pub page: String,
    // Download URLs by file name.
    pub(crate) files: HashMap<String, String>,
}

const HIGHLIGHTS: usize = 5;

impl Release {
    // The notes' first list items, as plain text.
    pub fn highlights(&self) -> Vec<String> {
        (self.notes.lines())
            .filter_map(|line| {
                let line = line.trim();
                line.strip_prefix("- ").or(line.strip_prefix("* "))
            })
            .map(|line| line.replace(['*', '`'], ""))
            .take(HIGHLIGHTS)
            .collect()
    }
}

// Where a build of this version came from.
pub fn build_channel(version: &str) -> UpdateChannel {
    match Version::parse(version) {
        Ok(version) if !version.pre.is_empty() => UpdateChannel::Preview,
        _ => UpdateChannel::Stable,
    }
}

// The channel's newest version, whether or not it's newer than this one. Releases without an
// update for this system don't count.
pub(crate) fn newest(
    releases: Vec<GithubRelease>,
    channel: UpdateChannel,
    target: &str,
) -> Option<Release> {
    (releases.into_iter())
        .filter(|release| !release.draft)
        .filter_map(|release| {
            let tag = release.tag_name.strip_prefix('v');
            let version = Version::parse(tag.unwrap_or(&release.tag_name)).ok()?;
            let preview = release.prerelease || !version.pre.is_empty();
            if preview && channel == UpdateChannel::Stable {
                return None;
            }
            let files: HashMap<_, _> = (release.assets.into_iter())
                .map(|asset| (asset.name, asset.browser_download_url))
                .collect();
            let signed = files.contains_key(MANIFEST) && files.contains_key(SIGNATURE);
            if !signed || !files.keys().any(|name| name.contains(target)) {
                return None;
            }
            Some(Release {
                version,
                notes: release.body.unwrap_or_default(),
                page: release.html_url,
                files,
            })
        })
        .max_by(|a, b| a.version.cmp(&b.version))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str, prerelease: bool, files: &[&str]) -> GithubRelease {
        GithubRelease {
            tag_name: tag.into(),
            html_url: String::new(),
            body: None,
            draft: false,
            prerelease,
            assets: (files.iter())
                .map(|name| GithubAsset {
                    name: (*name).into(),
                    browser_download_url: format!("https://example.com/{name}"),
                })
                .collect(),
        }
    }

    const FILES: &[&str] = &[MANIFEST, SIGNATURE, "kune-windows-x86_64.tar.gz"];

    fn found(releases: Vec<GithubRelease>, channel: UpdateChannel) -> Option<String> {
        newest(releases, channel, "windows-x86_64").map(|release| release.version.to_string())
    }

    #[test]
    fn stable_skips_previews_and_preview_takes_whatever_is_newest() {
        let releases = || {
            vec![
                release("v0.4.9", false, FILES),
                release("v0.5.0-preview.2", true, FILES),
                release("v0.4.10", false, FILES),
                release("0.5.0-preview.10", false, FILES),
                release("nightly", false, FILES),
            ]
        };
        assert_eq!(found(releases(), UpdateChannel::Stable).unwrap(), "0.4.10");
        assert_eq!(
            found(releases(), UpdateChannel::Preview).unwrap(),
            "0.5.0-preview.10"
        );
        let mut caught_up = releases();
        caught_up.push(release("v0.5.0", false, FILES));
        assert_eq!(found(caught_up, UpdateChannel::Preview).unwrap(), "0.5.0");
    }

    #[test]
    fn preview_versions_come_from_preview() {
        assert_eq!(build_channel("0.5.0-preview.1"), UpdateChannel::Preview);
        assert_eq!(build_channel("0.5.0"), UpdateChannel::Stable);
    }

    #[test]
    fn releases_that_cant_be_installed_here_dont_count() {
        let mut draft = release("v0.9.0", false, FILES);
        draft.draft = true;
        let releases = vec![
            draft,
            release("v0.8.0", false, &["kune-windows-x86_64.tar.gz"]),
            release(
                "v0.7.0",
                false,
                &[MANIFEST, SIGNATURE, "kune-linux-x86_64.tar.gz"],
            ),
        ];
        assert_eq!(found(releases, UpdateChannel::Preview), None);
    }
}
