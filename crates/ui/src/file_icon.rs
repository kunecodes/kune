use gpui::{App, IntoElement, Pixels, RenderOnce, Styled, Window, img, px};
use theme::ActiveTheme;

/// The icon of a file, by its name, or of a folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq, IntoElement)]
pub struct FileIcon {
    icon: assets::FileIcon,
    size: Pixels,
}

impl FileIcon {
    pub fn new(name: &str) -> Self {
        Self {
            icon: assets::file_icon(name),
            size: px(16.),
        }
    }

    pub fn folder(open: bool) -> Self {
        Self {
            icon: assets::folder_icon(open),
            size: px(16.),
        }
    }

    pub fn icon_size(mut self, size: Pixels) -> Self {
        self.size = size;
        self
    }
}

impl RenderOnce for FileIcon {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let path = match cx.theme().is_light() {
            true => self.icon.light,
            false => self.icon.dark,
        };
        img(path).size(self.size).flex_none()
    }
}
