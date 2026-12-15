use std::{
    fs,
    path::{Component, Path, PathBuf},
};

use protocol::{FolderListing, HostPath};

use crate::HostError;

const MAX_FOLDERS: usize = 5000;

pub(crate) fn list(path: Option<&str>) -> Result<FolderListing, HostError> {
    let path = match path.map(str::trim) {
        None | Some("") => home()?,
        Some(path) => resolve(path)?,
    };
    let entries = fs::read_dir(&path).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => {
            HostError::NotFound(format!("{} doesn't exist", path.display()))
        }
        std::io::ErrorKind::NotADirectory => {
            HostError::InvalidRequest(format!("{} is not a folder", path.display()))
        }
        _ => HostError::InvalidRequest(format!("couldn't open {}: {error}", path.display())),
    })?;
    let mut folders: Vec<String> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            // Follows symlinks, so a linked folder counts.
            let is_dir = fs::metadata(entry.path()).is_ok_and(|meta| meta.is_dir());
            (is_dir && !is_hidden(&name, &entry.path())).then_some(name)
        })
        .take(MAX_FOLDERS)
        .collect();
    folders.sort_by_key(|name| name.to_lowercase());
    Ok(FolderListing {
        parent: path.parent().map(HostPath::from),
        path: HostPath::from(path.as_path()),
        folders,
    })
}

fn home() -> Result<PathBuf, HostError> {
    std::env::home_dir()
        .filter(|home| home.is_absolute())
        .ok_or_else(|| HostError::NotFound("the host has no home folder".into()))
}

// `~` is the home folder; `..` is resolved without touching the disk, so the path shown is
// the one asked for (no `\\?\` prefix on Windows, symlinks kept).
fn resolve(path: &str) -> Result<PathBuf, HostError> {
    let path = match path.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
            home()?.join(rest.trim_start_matches(['/', '\\']))
        }
        _ => PathBuf::from(path),
    };
    if !path.is_absolute() {
        return Err(HostError::InvalidRequest(format!(
            "{} is not an absolute path",
            path.display()
        )));
    }
    let mut normal = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                normal.pop();
            }
            Component::CurDir => {}
            component => normal.push(component),
        }
    }
    Ok(normal)
}

fn is_hidden(name: &str, path: &Path) -> bool {
    if name.starts_with('.') {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
        const FILE_ATTRIBUTE_SYSTEM: u32 = 0x4;
        if let Ok(meta) = fs::symlink_metadata(path) {
            return meta.file_attributes() & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM) != 0;
        }
    }
    let _ = path;
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_visible_folders_sorted() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["beta", "Alpha", ".git", "gamma"] {
            fs::create_dir(dir.path().join(name)).unwrap();
        }
        fs::write(dir.path().join("file.txt"), "").unwrap();
        let listing = list(Some(dir.path().to_str().unwrap())).unwrap();
        assert_eq!(listing.folders, ["Alpha", "beta", "gamma"]);
        assert_eq!(listing.path, HostPath::from(dir.path()));
        assert_eq!(
            listing.parent,
            Some(HostPath::from(dir.path().parent().unwrap()))
        );
    }

    #[test]
    fn resolves_parent_components() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("a")).unwrap();
        let path = dir.path().join("a").join("..");
        let listing = list(Some(path.to_str().unwrap())).unwrap();
        assert_eq!(listing.path, HostPath::from(dir.path()));
        assert_eq!(listing.folders, ["a"]);
    }

    #[test]
    fn none_and_tilde_are_home() {
        let home = std::env::home_dir().unwrap();
        assert_eq!(list(None).unwrap().path, HostPath::from(home.as_path()));
        assert_eq!(resolve("~").unwrap(), home);
        assert_eq!(resolve("~/code").unwrap(), home.join("code"));
    }

    #[test]
    fn refuses_relative_and_missing_paths() {
        assert!(matches!(
            list(Some("code")),
            Err(HostError::InvalidRequest(_))
        ));
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing");
        assert!(matches!(
            list(Some(missing.to_str().unwrap())),
            Err(HostError::NotFound(_))
        ));
        let file = dir.path().join("file.txt");
        fs::write(&file, "").unwrap();
        assert!(list(Some(file.to_str().unwrap())).is_err());
    }
}
