use std::borrow::Cow;

use anyhow::Result;
use gpui::{App, AssetSource, SharedString};
use rust_embed::RustEmbed;

macro_rules! icon {
    ($name:literal) => {
        FileIcon {
            dark: concat!("file-icons/dark/", $name, ".svg"),
            light: concat!("file-icons/light/", $name, ".svg"),
        }
    };
}

mod file_icons;

#[derive(RustEmbed)]
#[folder = "../../assets"]
#[include = "icons/**/*"]
#[include = "file-icons/**/*"]
#[include = "fonts/*.ttf"]
#[include = "sounds/*.wav"]
pub struct Assets;

/// Paths of an icon for dark and light themes. Draw it with `ui::FileIcon`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileIcon {
    pub dark: &'static str,
    pub light: &'static str,
}

pub fn folder_icon(open: bool) -> FileIcon {
    match open {
        true => icon!("folder-open-duo"),
        false => icon!("folder-duo"),
    }
}

pub fn file_icon(name: &str) -> FileIcon {
    let name = name.to_ascii_lowercase();
    file_icons::filename(&name)
        .or_else(|| {
            name.match_indices('.')
                .find_map(|(i, _)| file_icons::extension(&name[i + 1..]))
        })
        .unwrap_or(icon!("default"))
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
        for (name, expected) in [
            ("main.RS", "lang-rust"),
            ("app.tsx", "react"),
            ("app.test.ts", "lang-typescript-test-duo"),
            ("package.json", "npm"),
            ("AGENTS.md", "agents"),
            ("my.agents.md", "lang-markdown"),
            ("Cargo.toml", "gear"),
            (".env.local", "gear"),
            ("Cargo.lock", "lock"),
            ("bun.lock", "bun-duo"),
            ("LICENSE", "license"),
            ("Main.java", "code-block-duo"),
            ("unknown", "default"),
        ] {
            let icon = file_icon(name);
            assert_eq!(icon.dark, format!("file-icons/dark/{expected}.svg"));
            assert_eq!(icon.light, format!("file-icons/light/{expected}.svg"));
        }
    }

    #[test]
    fn file_icons_are_embedded() {
        let used = include_str!("file_icons.rs").split("icon!(\"").skip(1);
        let used = used.map(|rest| rest.split('"').next().unwrap());
        for name in used.chain(["default", "folder-duo", "folder-open-duo"]) {
            for mode in ["dark", "light"] {
                let path = format!("file-icons/{mode}/{name}.svg");
                assert!(Assets.load(&path).unwrap().is_some(), "{path}");
            }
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
