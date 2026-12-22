use std::{
    fs,
    path::{Path, PathBuf},
};

use base64::prelude::{BASE64_STANDARD, Engine as _};
use protocol::ProjectIcon;

use crate::HostError;

const MAX_BYTES: u64 = 512 * 1024;

// Most likely to hold the project's own icon first.
const DIRS: &[&str] = &[
    "",
    "public",
    "static",
    "app",
    "src/app",
    "assets",
    "assets/logo",
    "assets/images",
    "assets/img",
    "images",
    "img",
    "src",
    "src/assets",
    "resources",
    "build",
    "src-tauri/icons",
    ".github",
    "docs",
    "docs/public",
    "docs/assets",
    "web/public",
    "website/static",
    "frontend/public",
    "client/public",
    "app/assets/images",
];

const MONOREPO_DIRS: &[&str] = &["apps", "packages"];
const MONOREPO_SUBDIRS: &[&str] = &["public", "static", "app", "src/app", "assets"];
const MAX_PACKAGES: usize = 32;

const NAMES: &[&str] = &[
    "favicon",
    "icon",
    "app-icon",
    "logo",
    "logomark",
    "apple-touch-icon",
];
const EXTENSIONS: &[(&str, &str)] = &[
    ("svg", "image/svg+xml"),
    ("png", "image/png"),
    ("ico", "image/x-icon"),
    ("webp", "image/webp"),
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
];

// One a client chose. It scales it down before sending.
pub(crate) fn check(icon: &ProjectIcon) -> Result<(), HostError> {
    let refused = |why: &str| Err(HostError::InvalidRequest(why.into()));
    if icon.media_type != "image/png" {
        return refused("a project's icon has to be a PNG");
    }
    if icon.data.len() as u64 > MAX_BYTES.div_ceil(3) * 4 {
        return refused("the icon is too big");
    }
    match BASE64_STANDARD.decode(&icon.data) {
        Ok(bytes) if bytes.starts_with(b"\x89PNG\r\n\x1a\n") => Ok(()),
        _ => refused("the icon is broken"),
    }
}

/// The best-looking icon file under `root`, by name, then format, then folder. Blocking.
pub(crate) fn find(root: &Path) -> Option<ProjectIcon> {
    let mut best: Option<(Rank, PathBuf, &'static str)> = None;
    for (dir_rank, dir) in dirs(root).into_iter().enumerate() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some((name_rank, ext_rank, media_type)) = name.to_str().and_then(rank_name) else {
                continue;
            };
            let rank = (name_rank, ext_rank, dir_rank);
            if best.as_ref().is_some_and(|(best, ..)| *best <= rank) {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_file() && meta.len() > 0 && meta.len() <= MAX_BYTES {
                best = Some((rank, entry.path(), media_type));
            }
        }
    }
    let (_, path, media_type) = best?;
    match fs::read(&path) {
        Ok(bytes) => Some(ProjectIcon {
            media_type: media_type.to_owned(),
            data: BASE64_STANDARD.encode(bytes),
        }),
        Err(error) => {
            tracing::debug!(path = %path.display(), %error, "couldn't read the project icon");
            None
        }
    }
}

// (name, extension, folder); lower is better.
type Rank = ((usize, bool), usize, usize);

fn dirs(root: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = DIRS.iter().map(|dir| root.join(dir)).collect();
    for group in MONOREPO_DIRS {
        let Ok(entries) = fs::read_dir(root.join(group)) else {
            continue;
        };
        let mut packages: Vec<PathBuf> = entries
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|t| t.is_dir()))
            .map(|entry| entry.path())
            .collect();
        packages.sort();
        for package in packages.into_iter().take(MAX_PACKAGES) {
            dirs.extend(MONOREPO_SUBDIRS.iter().map(|sub| package.join(sub)));
        }
    }
    dirs
}

// `logo.svg` beats `logo-dark.svg` and `favicon-32x32.png`, which beat nothing.
fn rank_name(file_name: &str) -> Option<((usize, bool), usize, &'static str)> {
    let lower = file_name.to_ascii_lowercase();
    let (stem, ext) = lower.rsplit_once('.')?;
    let (ext_rank, media_type) = EXTENSIONS
        .iter()
        .position(|(e, _)| *e == ext)
        .map(|ix| (ix, EXTENSIONS[ix].1))?;
    NAMES.iter().enumerate().find_map(|(ix, name)| {
        let rest = stem.strip_prefix(name)?;
        let variant = match rest.chars().next() {
            None => false,
            Some('-' | '_' | '.' | '@') => true,
            Some(_) => return None,
        };
        Some(((ix, variant), ext_rank, media_type))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, path: &str, bytes: &[u8]) {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    fn found(root: &Path) -> Option<(String, Vec<u8>)> {
        find(root).map(|icon| (icon.media_type, BASE64_STANDARD.decode(icon.data).unwrap()))
    }

    #[test]
    fn names() {
        assert_eq!(
            rank_name("favicon.svg"),
            Some(((0, false), 0, "image/svg+xml"))
        );
        assert_eq!(rank_name("Logo.PNG"), Some(((3, false), 1, "image/png")));
        assert_eq!(
            rank_name("favicon-32x32.png"),
            Some(((0, true), 1, "image/png"))
        );
        assert_eq!(rank_name("logo.dev.svg").map(|r| r.0), Some((3, true)));
        assert_eq!(rank_name("icons.svg"), None);
        assert_eq!(rank_name("logo.txt"), None);
        assert_eq!(rank_name("logo"), None);
    }

    #[test]
    fn nothing_found() {
        let root = tempfile::tempdir().unwrap();
        write(root.path(), "README.md", b"# hi");
        write(root.path(), "assets/icons/home.svg", b"<svg/>");
        assert_eq!(found(root.path()), None);
    }

    #[test]
    fn prefers_name_then_format_then_folder() {
        let root = tempfile::tempdir().unwrap();
        write(root.path(), "logo.svg", b"logo");
        write(root.path(), "assets/logo/logo.dev.svg", b"dev");
        assert_eq!(found(root.path()).unwrap().1, b"logo");

        write(root.path(), "public/favicon.ico", b"ico");
        assert_eq!(
            found(root.path()),
            Some(("image/x-icon".into(), b"ico".to_vec()))
        );

        write(root.path(), "docs/public/favicon.svg", b"svg");
        assert_eq!(found(root.path()).unwrap().1, b"svg");

        write(root.path(), "static/favicon.svg", b"static");
        assert_eq!(found(root.path()).unwrap().1, b"static");
    }

    #[test]
    fn monorepo_packages() {
        let root = tempfile::tempdir().unwrap();
        write(root.path(), "apps/web/public/favicon.png", b"web");
        assert_eq!(found(root.path()).unwrap().1, b"web");
    }

    #[test]
    fn skips_empty_and_huge_files() {
        let root = tempfile::tempdir().unwrap();
        write(root.path(), "favicon.svg", b"");
        write(root.path(), "icon.png", &vec![0; MAX_BYTES as usize + 1]);
        write(root.path(), "logo.png", b"logo");
        assert_eq!(found(root.path()).unwrap().1, b"logo");
    }
}
