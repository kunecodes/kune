use std::sync::Arc;

use gpui::{
    AnyElement, App, Hsla, Image, IntoElement, ParentElement, Pixels, RenderOnce, SharedString,
    Styled, StyledImage, Window, div, img, px,
};
use theme::ActiveTheme;

#[derive(IntoElement)]
pub struct Avatar {
    name: SharedString,
    image: Option<Arc<Image>>,
    size: Pixels,
}

impl Avatar {
    pub fn new(name: impl Into<SharedString>) -> Self {
        Self {
            name: name.into(),
            image: None,
            size: px(20.),
        }
    }

    pub fn image(mut self, image: Option<Arc<Image>>) -> Self {
        self.image = image;
        self
    }

    pub fn size(mut self, size: Pixels) -> Self {
        self.size = size;
        self
    }
}

impl RenderOnce for Avatar {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = &cx.theme().colors;
        let (bg, fg, size) = (colors.raised, colors.text, self.size);
        let initial: SharedString = self
            .name
            .chars()
            .find(|c| c.is_alphanumeric())
            .map(|c| c.to_uppercase().collect::<String>())
            .unwrap_or_default()
            .into();
        div()
            .flex_none()
            .size(size)
            .child(match self.image {
                Some(image) => img(image)
                    .size(size)
                    .rounded_full()
                    .with_fallback(move || letter(initial.clone(), size, bg, fg))
                    .into_any_element(),
                None => letter(initial, size, bg, fg),
            })
    }
}

fn letter(initial: SharedString, size: Pixels, bg: Hsla, fg: Hsla) -> AnyElement {
    div()
        .size_full()
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(bg)
        .text_color(fg)
        .text_size(size * 0.45)
        .child(initial)
        .into_any_element()
}
