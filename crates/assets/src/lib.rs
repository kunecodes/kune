mod symbols;

use std::borrow::Cow;

use anyhow::Result;
use gpui::{App, AssetSource, SharedString};
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "../../assets"]
#[include = "icons/**/*"]
#[include = "file-icons/*"]
#[include = "fonts/*.ttf"]
#[include = "sounds/*.wav"]
pub struct Assets;

pub fn file_icon(name: &str, directory: bool) -> &'static str {
    let name = name.to_ascii_lowercase();
    if directory {
        return symbols::folder(&name);
    }
    if name == "agents.md" {
        return "file-icons/agents.svg";
    }
    symbols::filename(&name)
        .or_else(|| {
            name.match_indices('.')
                .find_map(|(i, _)| symbols::extension(&name[i + 1..]))
        })
        .unwrap_or("file-icons/document.svg")
}

impl Assets {
    pub fn load_fonts(&self, cx: &App) -> Result<()> {
        let fonts = Self::iter()
            .filter(|path| path.starts_with("fonts/"))
            .filter_map(|path| Self::get(&path).map(|file| file.data))
            .collect();
        cx.text_system().add_fonts(fonts)
    }
}

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        // The only two fonts GPUI loads for text in SVGs, besides the system's: Zed's own.
        let path = match path {
            "fonts/ibm-plex-sans/IBMPlexSans-Regular.ttf" => "fonts/Geist-Regular.ttf",
            "fonts/lilex/Lilex-Regular.ttf" => "fonts/Geist-SemiBold.ttf",
            path => path,
        };
        Ok(Self::get(path).map(|file| file.data))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(Self::iter()
            .filter(|file| file.starts_with(path))
            .map(SharedString::from)
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_are_embedded() {
        assert!(Assets.load("icons/window-close.svg").unwrap().is_some());
    }

    #[test]
    fn file_icons() {
        for (name, dir, expected) in [
            ("main.RS", false, "rust"),
            ("app.tsx", false, "react-ts"),
            ("app.test.ts", false, "ts-test"),
            ("package.json", false, "node"),
            ("AGENTS.md", false, "agents"),
            ("agents.md", false, "agents"),
            ("my.agents.md", false, "markdown"),
            ("agents.md", true, "folder"),
            ("unknown", false, "document"),
            ("unknown", true, "folder"),
        ] {
            let path = file_icon(name, dir);
            assert_eq!(path, format!("file-icons/{expected}.svg"));
            assert!(Assets.load(path).unwrap().is_some());
        }
    }

    #[test]
    fn fonts_are_embedded() {
        assert!(Assets.load("fonts/Geist-Regular.ttf").unwrap().is_some());
        assert!(
            Assets
                .load("fonts/GeistMono-Regular.ttf")
                .unwrap()
                .is_some()
        );
    }
}
