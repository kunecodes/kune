use std::{collections::HashMap, io::Cursor, path::Path, sync::Arc};

use client::LinkedImage;
use gpui::{
    AnyElement, App, Context, Div, ElementId, Image, ImageFormat, InteractiveElement, IntoElement,
    ObjectFit, ParentElement, Pixels, SharedString, StatefulInteractiveElement, Styled,
    StyledImage, div, img, linear_color_stop, linear_gradient, prelude::FluentBuilder, px, white,
};
use html_page::{PICTURE_WIDTH, Page, PagePicture};
use markdown::ImageLink;
use protocol::{Attachment, AttachmentKind, HostPath, Item, ItemId, MAX_ATTACHMENT};
use theme::ActiveTheme;
use ui::{
    Button, ButtonSize, ButtonVariant, Color, FileIcon, Icon, IconName, IconSize, MONOSPACE,
    Spinner, Text, TextSize, Tooltip, TooltipExt, keep_press,
};

use crate::{
    ThreadView, ThreadViewEvent, secret_scan,
    tools::{ShownImage, shown_page},
};

const CARD_WIDTH: Pixels = px(124.);
const CARD_HEIGHT: Pixels = px(88.);
const FOOTER: Pixels = px(26.);
// Two rows of cards and half of a third, which says there's more to scroll to.
const STRIP_MAX: Pixels = px(228.);
const SNIPPET_TEXT: Pixels = px(6.5);
const SNIPPET_LINE: Pixels = px(9.);
// What fits on a card.
const SNIPPET_LINES: usize = 6;
const SNIPPET_COLUMNS: usize = 48;
// How much of a file is looked at for its first lines.
const SNIPPET_BYTES: usize = 4096;
// A sent file comes from the host whole, so a big one isn't fetched for its first lines.
const SNIPPET_FETCH_MAX: u64 = 256 * 1024;
// An image the agent shows: at most this tall, and never a sliver.
const SHOWN_HEIGHT: Pixels = px(360.);
const SHOWN_MIN: Pixels = px(24.);
const RADIUS: Pixels = px(10.);
// Of a picture inside a 1px border: `overflow_hidden` clips to a rectangle, so it rounds itself.
const PICTURE_RADIUS: Pixels = px(9.);
const GAP: Pixels = px(6.);
const CARD_GAP: Pixels = px(8.);

// What a card shows of a file.
#[derive(Clone)]
pub(crate) enum Preview {
    Image(Arc<Image>),
    // Its first lines.
    Text(SharedString),
}

impl Preview {
    pub fn image(&self) -> Option<&Arc<Image>> {
        match self {
            Preview::Image(image) => Some(image),
            Preview::Text(_) => None,
        }
    }
}

// An attachment in the composer: read, then uploaded to the host, before it can be sent.
#[derive(Clone)]
pub(crate) struct Pending {
    pub id: usize,
    pub name: SharedString,
    pub size: u64,
    pub preview: Option<Preview>,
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
            _ if matches!(self.preview, Some(Preview::Image(_))) => AttachmentKind::Image,
            _ => AttachmentKind::File,
        }
    }
}

// An image on the host, or an attached file with text to show.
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
    Ready(Preview),
    // With its own size in pixels, which only the file itself says.
    Linked(LinkedImage),
    Failed,
}

impl Thumbnail {
    pub fn preview(&self) -> Option<&Preview> {
        match self {
            Thumbnail::Ready(preview) => Some(preview),
            _ => None,
        }
    }

    pub fn image(&self) -> Option<&Arc<Image>> {
        match self {
            Thumbnail::Ready(preview) => preview.image(),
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

// A preview for a file the user picked: an image models take, by its name, or its first lines.
pub(crate) fn preview(name: &str, bytes: &[u8]) -> Option<Preview> {
    let ext = Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase);
    let format = match ext.as_deref() {
        Some("png") => ImageFormat::Png,
        Some("jpg" | "jpeg") => ImageFormat::Jpeg,
        Some("gif") => ImageFormat::Gif,
        Some("webp") => ImageFormat::Webp,
        _ => return snippet(bytes).map(Preview::Text),
    };
    let image = Image::from_bytes(format, bytes.to_vec());
    Some(Preview::Image(Arc::new(image)))
}

// A file's first lines. `None` if it isn't text, or has a secret, which shouldn't be on screen.
pub(crate) fn snippet(bytes: &[u8]) -> Option<SharedString> {
    let head = &bytes[..bytes.len().min(SNIPPET_BYTES)];
    if head.contains(&0) || head.starts_with(b"%PDF") {
        return None;
    }
    let text = match str::from_utf8(head) {
        Ok(text) => text,
        // The cut went through a character.
        Err(err) if err.error_len().is_none() && head.len() < bytes.len() => {
            str::from_utf8(&head[..err.valid_up_to()]).ok()?
        }
        Err(_) => return None,
    };
    let text = text.trim_start_matches('\u{feff}');
    if !secret_scan::scan(text).is_empty() {
        return None;
    }
    let lines: Vec<String> = (text.lines())
        .skip_while(|line| line.trim().is_empty())
        .take(SNIPPET_LINES)
        .map(|line| {
            (line.replace('\t', "    ").chars())
                .filter(|c| !c.is_control())
                .take(SNIPPET_COLUMNS)
                .collect()
        })
        .collect();
    (!lines.is_empty()).then(|| lines.join("\n").into())
}

// Whether to fetch a file from the host to show its first lines.
pub(crate) fn may_have_snippet(attachment: &Attachment) -> bool {
    attachment.kind == AttachmentKind::File
        && attachment.size <= SNIPPET_FETCH_MAX
        && attachment.media_type != "application/pdf"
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
                .gap(CARD_GAP)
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
    let is_image = pending.kind() == AttachmentKind::Image;
    let preview = (pending.preview.as_ref())
        .filter(|preview| failed.is_none() && (is_image || preview.image().is_none()));
    let state = match &pending.state {
        PendingState::Uploading => CardState::Busy,
        PendingState::Ready(_) => CardState::Ready,
        PendingState::Failed(_) => CardState::Failed,
    };
    let viewable = preview.is_some_and(|preview| preview.image().is_some());
    let remove = div()
        .id(ElementId::Name(format!("{group}-remove").into()))
        .absolute()
        .top(px(4.))
        .right(px(4.))
        .size(px(18.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(colors.bg.opacity(0.75))
        .opacity(0.)
        .group_hover(group.clone(), |style| style.opacity(1.))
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
    file_card(&pending.name, preview, state, cx)
        .id(ElementId::Name(group.clone()))
        .group(group)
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
        .justify_end()
        .gap(CARD_GAP)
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
                _ => {
                    // Not the image of a file that's only named like one.
                    let preview = (thumbnail.and_then(Thumbnail::preview))
                        .filter(|preview| preview.image().is_none());
                    file_card(&attachment.name, preview, CardState::Ready, cx).into_any_element()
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

// Pages the agent made (`render_html`) one after another. A click opens one beside the chat.
pub(crate) fn page_cards(items: &[Item], cx: &Context<ThreadView>) -> AnyElement {
    div()
        .py(px(4.))
        .flex()
        .flex_wrap()
        .gap(CARD_GAP)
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
    let footer = div()
        .h(px(28.))
        .px(px(9.))
        .flex()
        .items_center()
        .gap(GAP)
        .rounded_b(PICTURE_RADIUS)
        .border_t_1()
        .border_color(colors.border)
        .bg(colors.raised)
        .child(
            Icon::new(IconName::Globe)
                .icon_size(IconSize::XSmall)
                .text_color(if open { colors.text } else { colors.muted }),
        )
        .child(
            div().flex_1().min_w_0().child(
                Text::new(page.title.clone())
                    .size(TextSize::Small)
                    .truncate(true),
            ),
        );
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
        .rounded(RADIUS)
        .border_1()
        .border_color(if open { lit } else { colors.border })
        .cursor_pointer()
        .hover(move |style| style.border_color(lit))
        .child(PagePicture::new(page.clone(), PICTURE_RADIUS))
        .child(footer.w(PICTURE_WIDTH))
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

// A sent image: as big as a card, all picture.
fn image_tile(state: ImageState, cx: &App) -> AnyElement {
    let colors = &cx.theme().colors;
    let tile = div()
        .relative()
        .w(CARD_WIDTH)
        .h(CARD_HEIGHT)
        .rounded(RADIUS)
        .overflow_hidden()
        .border_1()
        .border_color(colors.border)
        .bg(colors.raised)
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
                .rounded(PICTURE_RADIUS)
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
enum CardState {
    Ready,
    Busy,
    Failed,
}

// What's in the file, or its icon, over its name.
fn file_card(name: &str, preview: Option<&Preview>, state: CardState, cx: &App) -> Div {
    let colors = &cx.theme().colors;
    let failed = state == CardState::Failed;
    let busy = state == CardState::Busy;
    let content = match preview {
        Some(Preview::Image(image)) => Some(
            img(image.clone())
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .rounded_t(PICTURE_RADIUS)
                .object_fit(ObjectFit::Cover)
                .into_any_element(),
        ),
        Some(Preview::Text(text)) => Some(snippet_text(text.clone(), cx).into_any_element()),
        None if failed => Some(
            Icon::new(IconName::DangerCircle)
                .icon_size(IconSize::Large)
                .color(Color::Danger)
                .into_any_element(),
        ),
        None if busy => None,
        None => Some(FileIcon::new(name).icon_size(px(22.)).into_any_element()),
    };
    // The icon is already above the name when there's nothing else to show.
    let has_icon = matches!(preview, Some(Preview::Text(_)));
    let footer = div()
        .flex_none()
        .h(FOOTER)
        .px(px(7.))
        .flex()
        .items_center()
        .gap(px(5.))
        .rounded_b(PICTURE_RADIUS)
        .border_t_1()
        .border_color(colors.border)
        .bg(colors.raised)
        .when(has_icon, |this| {
            this.child(FileIcon::new(name).icon_size(px(13.)))
        })
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis_middle()
                .text_size(TextSize::XSmall.px())
                .text_color(colors.text)
                .child(SharedString::from(name.to_owned())),
        );
    div()
        .relative()
        .flex_none()
        .w(CARD_WIDTH)
        .h(CARD_HEIGHT)
        .flex()
        .flex_col()
        .rounded(RADIUS)
        .border_1()
        .border_color(if failed {
            colors.danger.opacity(0.5)
        } else {
            colors.border
        })
        .bg(colors.bg)
        .child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .flex()
                .items_center()
                .justify_center()
                .children(content)
                .when(busy, |this| {
                    this.child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .size_full()
                            .rounded_t(PICTURE_RADIUS)
                            .bg(colors.bg.opacity(0.5))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(Spinner::new().size(IconSize::Small)),
                    )
                }),
        )
        .child(footer)
}

fn snippet_text(text: SharedString, cx: &App) -> Div {
    let colors = &cx.theme().colors;
    div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .child(
            div()
                .mx(px(8.))
                .mt(px(7.))
                .overflow_hidden()
                .whitespace_nowrap()
                .font_family(MONOSPACE)
                .text_size(SNIPPET_TEXT)
                .line_height(SNIPPET_LINE)
                .text_color(colors.muted)
                .child(text),
        )
        .child(
            div()
                .absolute()
                .bottom_0()
                .left_0()
                .w_full()
                .h(px(30.))
                .bg(linear_gradient(
                    180.,
                    linear_color_stop(colors.bg.opacity(0.), 0.),
                    linear_color_stop(colors.bg, 1.),
                )),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_snippet_is_text_without_secrets() {
        assert_eq!(
            snippet(b"\nfn a() {\r\n\tb();\n}").as_deref(),
            Some("fn a() {\n    b();\n}")
        );
        assert!(snippet(b"\x00\x01").is_none());
        // Cut in the middle of a character.
        let long = format!("a{}", "\u{e9}".repeat(SNIPPET_BYTES));
        assert!(snippet(long.as_bytes()).is_some());
        let key = ["sk_", "live_", "51Hx9fKq2mNp8RtVw3Yz"].concat();
        assert!(snippet(format!("KEY={key}").as_bytes()).is_none());
    }
}
