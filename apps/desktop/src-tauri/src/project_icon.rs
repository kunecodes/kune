use std::{
    fs,
    path::{Path, PathBuf},
};

use base64::{Engine, engine::general_purpose::STANDARD};

const MAX_BYTES: u64 = 512 * 1024;

const DIRS: &[&str] = &["", "public", "static", "assets", "app", "src/app", "src/assets", ".github"];

// Earlier names win, so vector formats beat raster ones.
const NAMES: &[&str] = &[
    "favicon.svg",
    "icon.svg",
    "logo.svg",
    "favicon.png",
    "icon.png",
    "logo.png",
    "apple-touch-icon.png",
    "favicon.ico",
];

const APP_ICONS: &[&str] = &["src-tauri/icons/icon.svg", "src-tauri/icons/icon.png", "build/icon.png"];

const WORKSPACE_DIRS: &[&str] = &["apps", "packages"];

/// Finds a project's icon and returns it as a data URL.
pub fn find(root: &Path) -> Option<String> {
    let path = find_in(root).or_else(|| workspaces(root).find_map(|dir| find_in(&dir)))?;
    data_url(&path)
}

fn find_in(root: &Path) -> Option<PathBuf> {
    DIRS.iter()
        .flat_map(|dir| NAMES.iter().map(move |name| root.join(dir).join(name)))
        .chain(APP_ICONS.iter().map(|path| root.join(path)))
        .find(|path| fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.len() <= MAX_BYTES))
}

fn workspaces(root: &Path) -> impl Iterator<Item = PathBuf> {
    WORKSPACE_DIRS.iter().flat_map(move |dir| {
        let mut children: Vec<PathBuf> = fs::read_dir(root.join(dir))
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect();
        children.sort();
        children
    })
}

fn data_url(path: &Path) -> Option<String> {
    let mime = match path.extension()?.to_str()? {
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        _ => return None,
    };
    let bytes = fs::read(path).ok()?;
    Some(format!("data:{mime};base64,{}", STANDARD.encode(bytes)))
}
