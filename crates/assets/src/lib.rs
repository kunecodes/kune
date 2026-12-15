use std::borrow::Cow;

use anyhow::Result;
use gpui::{App, AssetSource, SharedString};
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "../../assets"]
#[include = "icons/**/*"]
#[include = "fonts/*.ttf"]
pub struct Assets;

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
