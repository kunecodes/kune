use std::{collections::HashMap, io::Cursor, path::Path, sync::Arc};

use client::LinkedImage;
use gpui::{
    AnyElement, App, Context, Div, ElementId, Image, ImageFormat, InteractiveElement, IntoElement,
    ObjectFit, ParentElement, Pixels, SharedString, StatefulInteractiveElement, Styled,
    StyledImage, div, img, prelude::FluentBuilder, px, white,
};
use html_page::{PICTURE_WIDTH, Page, PagePicture};
use markdown::ImageLink;
use protocol::{Attachment, AttachmentKind, HostPath, Item, ItemId, MAX_ATTACHMENT};
use theme::ActiveTheme;
use ui::{
    Button, ButtonSize, ButtonVariant, Color, FileIcon, Icon, IconName, IconSize, Spinner, Text,
    TextSize, Tooltip, TooltipExt, keep_press,
};

use crate::{
    ThreadView, ThreadViewEvent,
    tools::{ShownImage, shown_page},
};

const CHIP: Pixels = px(30.);
const CHIP_NAME: Pixels = px(180.);
const TILE: Pixels = px(56.);
// Three rows of chips and half of a fourth, which says there's more to scroll to.
const STRIP_MAX: Pixels = px(123.);
// An image the agent shows: at most this tall, and never a sliver.
const SHOWN_HEIGHT: Pixels = px(360.);
const SHOWN_MIN: Pixels = px(24.);
const RADIUS: Pixels = px(12.);
const GAP: Pixels = px(6.);
const PAGE_GAP: Pixels = px(12.);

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

// The picture of a file the user picked, if it's one models take, by its name.
pub(crate) fn preview(name: &str, bytes: &[u8]) -> Option<Arc<Image>> {
    let ext = Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase);
    let format = match ext.as_deref() {
        Some("png") => ImageFormat::Png,
        Some("jpg" | "jpeg") => ImageFormat::Jpeg,
        Some("gif") => ImageFormat::Gif,
        Some("webp") => ImageFormat::Webp,
        _ => return None,
    };
    Some(Arc::new(Image::from_bytes(format, bytes.to_vec())))
}

// The composer's attachments, above the field.
pub(crate) fn composer_strip(pending: &[Pending], cx: &Context<ThreadView>) -> AnyElement {
    div()
        .id("composer-attachments")
        .max_h(STRIP_MAX)
        .overflow_y_scroll()
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(GAP)
                .children(pending.iter().map(|pending| composer_card(pending, cx))),
        )
        .into_any_element()
}

fn composer_card(pending: &Pending, cx: &Context<ThreadView>) -> AnyElement {
    let id = pending.id;
    let group = SharedString::from(format!("composer-attachment-{id}"));
    let failed = match &pending.state {
        PendingState::Failed(error) => Some(error.clone()),
        _ => None,
    };
    let colors = &cx.theme().colors;
    let picture = (pending.preview.as_ref())
        .filter(|_| failed.is_none() && pending.kind() == AttachmentKind::Image);
    let state = match &pending.state {
        PendingState::Uploading => ChipState::Busy,
        PendingState::Ready(_) => ChipState::Ready,
        PendingState::Failed(_) => ChipState::Failed,
    };
    let viewable = picture.is_some();
    let remove = div()
        .id(ElementId::Name(format!("{group}-remove").into()))
        .flex_none()
        .size(px(18.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .opacity(0.6)
        .hover(|style| style.opacity(1.))
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            this.remove_attachment(id, cx)
        }))
        .with_tooltip(Tooltip::new("Remove"))
        .child(
            Icon::new(IconName::WindowClose)
                .icon_size(IconSize::XSmall)
                .text_color(colors.text),
        );
    let told = match &pending.state {
        PendingState::Failed(_) if too_large(pending.size) => Some("Too large"),
        PendingState::Failed(_) => Some("Failed"),
        _ => None,
    };
    file_chip(&pending.name, picture, state, cx)
        .id(ElementId::Name(group))
        .pr(px(5.))
        .children(told.map(|told| div().flex_none().text_color(colors.danger).child(told)))
        .child(remove)
        .when(viewable, |this| {
            this.cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| this.view_pending_image(id, cx)))
        })
        .with_tooltip(Tooltip::new(failed.unwrap_or_else(|| {
            format!("{}, {}", pending.name, format_size(pending.size)).into()
        })))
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
        .items_end()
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
                    image_tile(state, cx)
                }
                _ => file_chip(&attachment.name, None, ChipState::Ready, cx).into_any_element(),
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
                    let size = format_size(attachment.size);
                    this.with_tooltip(Tooltip::new(format!("{}, {size}", attachment.name)))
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
                .rounded(RADIUS)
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
            div().max_w_full().child(
                Text::new(caption)
                    .size(TextSize::Medium)
                    .color(Color::Muted),
            )
        }))
        .into_any_element()
}

// Pages the agent made (`render_html`) one after another. A click opens one beside the chat.
pub(crate) fn page_cards(items: &[Item], cx: &Context<ThreadView>) -> AnyElement {
    div()
        .py(px(4.))
        .flex()
        .flex_wrap()
        .gap(PAGE_GAP)
        .children((items.iter()).filter_map(|item| Some(page_card(item.id, shown_page(item)?, cx))))
        .into_any_element()
}

fn page_card(id: ItemId, page: Page, cx: &Context<ThreadView>) -> AnyElement {
    let colors = &cx.theme().colors;
    let group = SharedString::from(format!("shown-page-{id}"));
    let open = html_page::is_open(&page.key, cx);
    let lit = colors.muted.opacity(0.6);
    let in_browser = html_page::EMBEDS.then(|| {
        let page = page.clone();
        let button = Button::new(ElementId::Name(format!("page-browser-{id}").into()))
            .icon(IconName::OpenNewTab)
            .variant(ButtonVariant::Ghost)
            .size(ButtonSize::XSmall)
            .with_tooltip(Tooltip::new("Open in browser"))
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                html_page::open_in_browser(&page, cx);
            });
        div()
            .absolute()
            .top(px(6.))
            .right(px(6.))
            .rounded(px(6.))
            .bg(colors.bg.opacity(0.85))
            .opacity(0.)
            .group_hover(group.clone(), |style| style.opacity(1.))
            .child(keep_press(button))
    });
    let title = div()
        .h(px(28.))
        .w(PICTURE_WIDTH)
        .px(px(2.))
        .flex()
        .items_center()
        .gap(GAP)
        .child(
            div().min_w_0().child(
                Text::new(page.title.clone())
                    .size(TextSize::Small)
                    .truncate(true),
            ),
        )
        .when(open, |this| {
            this.child(
                div()
                    .flex_none()
                    .child(Text::new("Open").size(TextSize::Small).color(Color::Faint)),
            )
        });
    // Over the picture, which would cover a border of its own.
    let frame = div()
        .absolute()
        .inset_0()
        .rounded(RADIUS)
        .border_1()
        .border_color(if open { lit } else { colors.border })
        .group_hover(group.clone(), move |style| style.border_color(lit));
    keep_press(div().id(ElementId::Name(group.clone())))
        .debug_selector({
            let id = group.clone();
            move || id.to_string()
        })
        .group(group)
        .relative()
        .flex_none()
        .flex()
        .flex_col()
        .cursor_pointer()
        .child(
            div()
                .relative()
                .child(PagePicture::new(page.clone(), RADIUS))
                .child(frame),
        )
        .child(title)
        .children(in_browser)
        .on_click(cx.listener(move |_, _, _, cx| match html_page::EMBEDS {
            true => cx.emit(ThreadViewEvent::OpenPage(page.clone())),
            false => html_page::open_in_browser(&page, cx),
        }))
        .into_any_element()
}

enum ImageState {
    Loading,
    Ready(Arc<Image>),
    Failed,
}

fn image_tile(state: ImageState, cx: &App) -> AnyElement {
    let tile = div()
        .relative()
        .size(TILE)
        .rounded(px(10.))
        .bg(cx.theme().colors.raised)
        .flex()
        .items_center()
        .justify_center();
    match state {
        ImageState::Ready(image) => tile.child(
            img(image)
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .rounded(px(10.))
                .object_fit(ObjectFit::Cover),
        ),
        ImageState::Loading => tile,
        ImageState::Failed => tile.child(
            Icon::new(IconName::Image)
                .icon_size(IconSize::Medium)
                .color(Color::Muted),
        ),
    }
    .into_any_element()
}

#[derive(Clone, Copy, PartialEq)]
enum ChipState {
    Ready,
    Busy,
    Failed,
}

fn file_chip(name: &str, picture: Option<&Arc<Image>>, state: ChipState, cx: &App) -> Div {
    let colors = &cx.theme().colors;
    let failed = state == ChipState::Failed;
    let mark = match (state, picture) {
        (ChipState::Busy, _) => Spinner::new().size(IconSize::Small).into_any_element(),
        (ChipState::Failed, _) => Icon::new(IconName::DangerCircle)
            .icon_size(IconSize::Small)
            .color(Color::Danger)
            .into_any_element(),
        (_, Some(image)) => img(image.clone())
            .size(CHIP)
            .rounded_l(px(8.))
            .object_fit(ObjectFit::Cover)
            .into_any_element(),
        (_, None) => FileIcon::new(name).icon_size(px(14.)).into_any_element(),
    };
    let edge = match picture.is_some() && state == ChipState::Ready {
        true => px(0.),
        false => px(8.),
    };
    div()
        .flex_none()
        .h(CHIP)
        .max_w_full()
        .pl(edge)
        .pr(px(10.))
        .flex()
        .items_center()
        .gap(px(7.))
        .rounded(px(8.))
        .bg(match failed {
            true => colors.danger.opacity(0.1),
            false => colors.raised,
        })
        .text_size(TextSize::Small.px())
        .child(div().flex_none().child(mark))
        .child(
            div()
                .min_w_0()
                .max_w(CHIP_NAME)
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis_middle()
                .text_color(colors.text)
                .child(SharedString::from(name.to_owned())),
        )
}
