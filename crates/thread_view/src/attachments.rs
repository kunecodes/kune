use std::{collections::HashMap, io::Cursor, path::Path, sync::Arc};

use client::LinkedImage;
use gpui::{
    AnyElement, App, Context, ElementId, Image, ImageFormat, InteractiveElement, IntoElement,
    ObjectFit, ParentElement, Pixels, SharedString, StatefulInteractiveElement, Styled,
    StyledImage, div, img, prelude::FluentBuilder, px, white,
};
use markdown::ImageLink;
use protocol::{Attachment, AttachmentKind, HostPath, ItemId, MAX_ATTACHMENT};
use theme::ActiveTheme;
use ui::{Color, Icon, IconName, IconSize, Spinner, Text, TextSize, Tooltip, TooltipExt};

use crate::{ThreadView, tools::ShownImage};

pub(crate) const CHIP: Pixels = px(56.);
const THUMBNAIL: Pixels = px(96.);
// An image the agent shows: at most this tall, and never a sliver.
const SHOWN_HEIGHT: Pixels = px(360.);
const SHOWN_MIN: Pixels = px(24.);
const PILL: Pixels = px(30.);
const PILL_WIDTH: Pixels = px(200.);
const RADIUS: Pixels = px(10.);
// Of a picture inside a 1px border: `overflow_hidden` clips to a rectangle, so it rounds itself.
const PICTURE_RADIUS: Pixels = px(9.);
const GAP: Pixels = px(6.);

// An attachment in the composer: read, then uploaded to the host, before it can be sent.
#[derive(Clone)]
pub(crate) struct Pending {
    pub id: usize,
    pub name: SharedString,
    pub size: u64,
    pub preview: Option<Arc<Image>>,
    // Once read, to upload again if its draft moves to another host.
    pub bytes: Option<Arc<Vec<u8>>>,
    pub state: PendingState,
}

#[derive(Clone)]
pub(crate) enum PendingState {
    Uploading,
    Ready(Attachment),
    Failed(SharedString),
}

impl Pending {
    pub fn kind(&self) -> AttachmentKind {
        match &self.state {
            PendingState::Ready(attachment) => attachment.kind,
            _ if self.preview.is_some() => AttachmentKind::Image,
            _ => AttachmentKind::File,
        }
    }
}

// An image on the host.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub(crate) enum ImageRef {
    // In the attachments, where it never changes.
    Stored(HostPath),
    // A file a message's markdown links to. Loaded for each message: an agent may draw it again
    // for the next one.
    Linked(ItemId, SharedString),
}

pub(crate) enum Thumbnail {
    Loading,
    Ready(Arc<Image>),
    // With its own size in pixels, which only the file itself says.
    Linked(LinkedImage),
    Failed,
}

impl Thumbnail {
    pub fn image(&self) -> Option<&Arc<Image>> {
        match self {
            Thumbnail::Ready(image) => Some(image),
            Thumbnail::Linked(linked) => Some(&linked.image),
            Thumbnail::Loading | Thumbnail::Failed => None,
        }
    }
}

pub(crate) type Thumbnails = HashMap<ImageRef, Thumbnail>;

pub(crate) fn too_large(size: u64) -> bool {
    size > MAX_ATTACHMENT
}

pub(crate) fn too_large_error(name: &str) -> SharedString {
    format!(
        "{name} is over the {} MB limit",
        MAX_ATTACHMENT / (1024 * 1024)
    )
    .into()
}

// What a pasted image is sent as: models take PNG, JPEG, GIF and WebP, so anything else
// (Windows pastes screenshots as BMP) becomes a PNG.
pub(crate) fn pasted_image(image: &Image) -> (Vec<u8>, ImageFormat) {
    if matches!(
        image.format,
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif | ImageFormat::Webp
    ) {
        return (image.bytes.clone(), image.format);
    }
    let mut png = Vec::new();
    let converted = image::load_from_memory(&image.bytes)
        .and_then(|decoded| decoded.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png));
    match converted {
        Ok(()) => (png, ImageFormat::Png),
        Err(error) => {
            tracing::warn!(%error, "couldn't convert a pasted image to PNG");
            (image.bytes.clone(), image.format)
        }
    }
}

// A preview for a file the user picked, if its name says it's an image models take.
pub(crate) fn preview(name: &str, bytes: &[u8]) -> Option<Arc<Image>> {
    let ext = Path::new(name).extension()?.to_str()?.to_ascii_lowercase();
    let format = match ext.as_str() {
        "png" => ImageFormat::Png,
        "jpg" | "jpeg" => ImageFormat::Jpeg,
        "gif" => ImageFormat::Gif,
        "webp" => ImageFormat::Webp,
        _ => return None,
    };
    Some(Arc::new(Image::from_bytes(format, bytes.to_vec())))
}

pub(crate) fn format_size(bytes: u64) -> String {
    const KB: f64 = 1024.;
    let bytes = bytes as f64;
    if bytes < KB {
        format!("{bytes} B")
    } else if bytes < KB * KB {
        format!("{:.0} KB", bytes / KB)
    } else {
        format!("{:.1} MB", bytes / KB / KB)
    }
}

// The composer's row of attachments, above the field.
pub(crate) fn composer_strip(pending: &[Pending], cx: &Context<ThreadView>) -> AnyElement {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(GAP)
        .children(pending.iter().map(|pending| composer_chip(pending, cx)))
        .into_any_element()
}

fn composer_chip(pending: &Pending, cx: &Context<ThreadView>) -> AnyElement {
    let id = pending.id;
    let group = SharedString::from(format!("composer-attachment-{id}"));
    let uploading = matches!(pending.state, PendingState::Uploading);
    let failed = match &pending.state {
        PendingState::Failed(error) => Some(error.clone()),
        _ => None,
    };
    let colors = &cx.theme().colors;
    let (hover, text) = (colors.hover, colors.text);
    let remove = |size: Pixels| {
        div()
            .id(ElementId::Name(format!("{group}-remove").into()))
            .flex_none()
            .size(size)
            .rounded(px(4.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.remove_attachment(id, cx)
            }))
            .with_tooltip(Tooltip::new("Remove"))
    };
    let body = match (&pending.preview, pending.kind()) {
        (Some(preview), AttachmentKind::Image) => {
            let tile = image_tile(ImageState::Ready(preview.clone()), CHIP, uploading, cx);
            let remove = remove(px(18.))
                .absolute()
                .top(px(4.))
                .right(px(4.))
                .rounded_full()
                .bg(colors.bg.opacity(0.75))
                .opacity(0.)
                .group_hover(group.clone(), |style| style.opacity(1.))
                .child(
                    Icon::new(IconName::WindowClose)
                        .icon_size(IconSize::XSmall)
                        .text_color(text),
                );
            div()
                .id(ElementId::Name(format!("{group}-view").into()))
                .relative()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| this.view_pending_image(id, cx)))
                .child(tile)
                .child(remove)
                .into_any_element()
        }
        _ => {
            let remove = remove(px(18.))
                .hover(move |style| style.bg(hover))
                .opacity(0.)
                .group_hover(group.clone(), |style| style.opacity(1.))
                .child(
                    Icon::new(IconName::WindowClose)
                        .icon_size(IconSize::XSmall)
                        .color(Color::Muted),
                );
            let file = File {
                name: pending.name.clone(),
                size: pending.size,
                failed: failed.is_some(),
                busy: uploading,
            };
            file_pill(file, Some(remove.into_any_element()), cx)
        }
    };
    div()
        .id(ElementId::Name(group.clone()))
        .group(group)
        .flex_none()
        .child(body)
        .when_some(failed, |this, error| this.with_tooltip(Tooltip::new(error)))
        .into_any_element()
}

// A sent message's attachments, above its bubble.
pub(crate) fn message_attachments(
    attachments: &[&Attachment],
    thumbnails: &Thumbnails,
    viewing: bool,
    cx: &Context<ThreadView>,
) -> AnyElement {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_end()
        .gap(GAP)
        .children(attachments.iter().map(|attachment| {
            let stored = ImageRef::Stored(attachment.path.clone());
            let thumbnail = thumbnails.get(&stored);
            let viewable = attachment.kind == AttachmentKind::Image
                && !matches!(thumbnail, Some(Thumbnail::Failed));
            let tile = match attachment.kind {
                AttachmentKind::Image => {
                    let state = match (thumbnail, thumbnail.and_then(Thumbnail::image)) {
                        (_, Some(image)) => ImageState::Ready(image.clone()),
                        (Some(Thumbnail::Failed), _) => ImageState::Failed,
                        _ => ImageState::Loading,
                    };
                    image_tile(state, THUMBNAIL, false, cx)
                }
                _ => {
                    let file = File {
                        name: attachment.name.clone().into(),
                        size: attachment.size,
                        failed: false,
                        busy: false,
                    };
                    file_pill(file, None, cx)
                }
            };
            div()
                .id(ElementId::Name(
                    format!("attachment-{}", attachment.path).into(),
                ))
                .flex_none()
                .child(tile)
                // GPUI keeps a tooltip up while the mouse is inside its element's bounds, even
                // under the viewer's backdrop.
                .when(!viewing, |this| {
                    this.with_tooltip(Tooltip::new(attachment.name.clone()))
                })
                .when(viewable, |this| {
                    this.cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| this.view(&stored, cx)))
                })
        }))
        .into_any_element()
}

// An image in an agent's message, once it's here. Its `number` in the message tells apart two of
// the same file.
pub(crate) fn linked_image(
    item: ItemId,
    number: usize,
    link: &ImageLink,
    thumbnails: &Thumbnails,
    viewing: bool,
    cx: &Context<ThreadView>,
) -> Option<AnyElement> {
    let image = ImageRef::Linked(item, link.url.clone());
    let Some(Thumbnail::Linked(linked)) = thumbnails.get(&image) else {
        return None;
    };
    let shown = ShownImage {
        image,
        name: link_name(link).to_string(),
        caption: None,
        width: linked.width as f32,
        height: linked.height as f32,
    };
    let id = format!("{item}-{number}");
    Some(shown_image(id, shown, thumbnails, viewing, cx))
}

pub(crate) fn link_name(link: &ImageLink) -> SharedString {
    if !link.alt.is_empty() {
        return link.alt.clone();
    }
    let file = link.url.rsplit(['/', '\\']).next().unwrap_or_default();
    file.to_owned().into()
}

// An image the agent showed (`show_image`) or generated, over its caption. Its size is known
// before it loads, so the timeline doesn't move once it has.
pub(crate) fn shown_image(
    id: impl std::fmt::Display,
    shown: ShownImage,
    thumbnails: &Thumbnails,
    viewing: bool,
    cx: &Context<ThreadView>,
) -> AnyElement {
    let colors = &cx.theme().colors;
    let ratio = shown.width / shown.height;
    let thumbnail = thumbnails.get(&shown.image);
    let failed = matches!(thumbnail, Some(Thumbnail::Failed));
    let broken = || {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(
                Icon::new(IconName::Image)
                    .icon_size(IconSize::Medium)
                    .color(Color::Muted),
            )
            .into_any_element()
    };
    let content = match thumbnail.and_then(Thumbnail::image) {
        Some(image) => Some(
            img(image.clone())
                .id(ElementId::Name(format!("shown-image-{id}-picture").into()))
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .rounded(PICTURE_RADIUS)
                .object_fit(ObjectFit::Contain)
                // An SVG is mostly drawn for a white page, and has no background of its own.
                .when(image.format() == ImageFormat::Svg, |this| this.bg(white()))
                .with_fallback(broken)
                .into_any_element(),
        ),
        None => failed.then(broken),
    };
    let selector = SharedString::from(format!("shown-image-{id}"));
    let image = shown.image;
    let tile = div()
        .id(ElementId::Name(selector.clone()))
        .debug_selector(move || selector.to_string())
        .relative()
        .w(px(shown.width).min(SHOWN_HEIGHT * ratio))
        .max_w_full()
        .min_w(SHOWN_MIN)
        .min_h(SHOWN_MIN)
        .aspect_ratio(ratio)
        .rounded(RADIUS)
        .overflow_hidden()
        .border_1()
        .border_color(colors.border)
        .bg(colors.raised)
        .children(content)
        .when(!viewing, |this| this.with_tooltip(Tooltip::new(shown.name)))
        .when(!failed, |this| {
            this.cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| this.view(&image, cx)))
        });
    div()
        .flex()
        .flex_col()
        .items_start()
        .gap(GAP)
        .py(px(4.))
        .child(tile)
        .children(shown.caption.map(|caption| {
            div()
                .max_w_full()
                .child(Text::new(caption).size(TextSize::Small).color(Color::Muted))
        }))
        .into_any_element()
}

enum ImageState {
    Loading,
    Ready(Arc<Image>),
    Failed,
}

fn image_tile(state: ImageState, size: Pixels, busy: bool, cx: &App) -> AnyElement {
    let colors = &cx.theme().colors;
    let tile = div()
        .relative()
        .size(size)
        .rounded(RADIUS)
        .overflow_hidden()
        .border_1()
        .border_color(colors.border)
        .bg(colors.raised)
        .flex()
        .items_center()
        .justify_center();
    let tile = match state {
        ImageState::Ready(image) => tile.child(
            img(image)
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .rounded(PICTURE_RADIUS)
                .object_fit(ObjectFit::Cover),
        ),
        ImageState::Loading => tile,
        ImageState::Failed => tile.child(
            Icon::new(IconName::Image)
                .icon_size(IconSize::Medium)
                .color(Color::Muted),
        ),
    };
    tile.when(busy, |this| {
        this.child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .bg(colors.bg.opacity(0.5))
                .flex()
                .items_center()
                .justify_center()
                .child(Spinner::new().size(IconSize::Small)),
        )
    })
    .into_any_element()
}

struct File {
    name: SharedString,
    size: u64,
    failed: bool,
    busy: bool,
}

// One line: icon, name, size, and the remove button in the composer.
fn file_pill(file: File, remove: Option<AnyElement>, cx: &App) -> AnyElement {
    let colors = &cx.theme().colors;
    let icon = match file.busy {
        true => Spinner::new()
            .size(IconSize::XSmall)
            .color(Color::Muted)
            .into_any_element(),
        false => Icon::new(IconName::File)
            .icon_size(IconSize::Small)
            .color(if file.failed {
                Color::Danger
            } else {
                Color::Muted
            })
            .into_any_element(),
    };
    let detail = match file.failed {
        true => Text::new("Failed").color(Color::Danger),
        false => Text::new(format_size(file.size)).color(Color::Muted),
    };
    div()
        .h(PILL)
        .max_w(PILL_WIDTH)
        .flex()
        .items_center()
        .gap(px(6.))
        .pl(px(8.))
        .pr(if remove.is_some() { px(5.) } else { px(10.) })
        .rounded(px(8.))
        .border_1()
        .border_color(if file.failed {
            colors.danger.opacity(0.5)
        } else {
            colors.border
        })
        .bg(colors.raised)
        .child(icon)
        .child(
            div()
                .min_w_0()
                .child(Text::new(file.name).size(TextSize::Small).truncate(true)),
        )
        .child(div().flex_none().child(detail.size(TextSize::XSmall)))
        .children(remove)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_short() {
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(2048), "2 KB");
        assert_eq!(format_size(3 * 1024 * 1024 / 2), "1.5 MB");
    }

    #[test]
    fn pasted_bitmaps_become_pngs() {
        let mut bmp = Vec::new();
        image::RgbaImage::new(2, 2)
            .write_to(&mut Cursor::new(&mut bmp), image::ImageFormat::Bmp)
            .unwrap();
        let (bytes, format) = pasted_image(&Image::from_bytes(ImageFormat::Bmp, bmp));
        assert_eq!(format, ImageFormat::Png);
        assert!(bytes.starts_with(b"\x89PNG"));
    }

    #[test]
    fn only_image_names_get_a_preview() {
        assert!(preview("a.PNG", b"x").is_some());
        assert!(preview("a.bmp", b"x").is_none());
        assert!(preview("a", b"x").is_none());
    }
}
