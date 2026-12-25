use std::{
    collections::{HashMap, VecDeque},
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use gpui::{
    App, BorrowAppContext, Global, IntoElement, ParentElement, Pixels, RenderImage, RenderOnce,
    SharedString, Styled, StyledImage, Window, div, img, px,
};
use image::{Frame, RgbaImage, imageops::FilterType};
use sha2::{Digest, Sha256};
use theme::ActiveTheme;
use ui::{Color, Icon, IconName, IconSize};

use crate::Page;

/// How large a `PagePicture` is drawn.
pub const PICTURE_WIDTH: Pixels = px(218.);
const PICTURE_HEIGHT: Pixels = px(136.);
// Twice that, for sharp screens; halving it is clean on the others.
const PIXELS: (u32, u32) = (436, 272);
// In memory; the rest come back from their files.
const KEPT: usize = 40;
const KEPT_FILES: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// The top of a page as it first looks, in the app's current theme. It's made the first time
/// it's drawn. The corners it rounds are the top ones.
#[derive(IntoElement)]
pub struct PagePicture {
    page: Page,
    radius: Pixels,
}

impl PagePicture {
    pub fn new(page: Page, radius: Pixels) -> Self {
        Self { page, radius }
    }
}

// The page's key, and whether the theme is dark.
type Key = (SharedString, bool);

enum Picture {
    Making,
    Made(Arc<RenderImage>),
    Failed,
}

#[derive(Default)]
struct Pictures {
    all: HashMap<Key, Picture>,
    // Oldest first.
    made: VecDeque<Key>,
    waiting: VecDeque<(Key, SharedString)>,
    working: bool,
}

impl Global for Pictures {}

pub(crate) fn init(cx: &mut App) {
    cx.set_global(Pictures::default());
    cx.background_executor()
        .spawn(async { prune(paths::page_pictures_dir()) })
        .detach();
}

impl RenderOnce for PagePicture {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = &cx.theme().colors;
        let dark = colors.bg.l < 0.5;
        let frame = div()
            .w(PICTURE_WIDTH)
            .h(PICTURE_HEIGHT)
            .flex()
            .items_center()
            .justify_center()
            .rounded_t(self.radius)
            .bg(colors.surface);
        let key = (self.page.key.clone(), dark);
        let picture = (cx.try_global::<Pictures>()).map(|pictures| pictures.all.get(&key));
        match picture {
            Some(Some(Picture::Made(image))) => frame.child(
                img(image.clone())
                    .size_full()
                    .rounded_t(self.radius)
                    .object_fit(gpui::ObjectFit::Cover),
            ),
            Some(Some(Picture::Making)) => frame,
            Some(None) if crate::EMBEDS => {
                ask(key, self.page.html, window, cx);
                frame
            }
            _ => frame.child(
                Icon::new(IconName::Globe)
                    .icon_size(IconSize::Large)
                    .color(Color::Muted),
            ),
        }
    }
}

fn ask(key: Key, html: SharedString, window: &mut Window, cx: &mut App) {
    let start = cx.update_global(|pictures: &mut Pictures, _| {
        pictures.all.insert(key.clone(), Picture::Making);
        pictures.waiting.push_back((key, html));
        !std::mem::replace(&mut pictures.working, true)
    });
    if start {
        work(window, cx);
    }
}

// One at a time: each page is a web view of its own while its picture is made.
fn work(window: &mut Window, cx: &mut App) {
    window
        .spawn(cx, async move |cx| {
            let mut maker = Maker::default();
            loop {
                let next = cx.update_global(|pictures: &mut Pictures, _, _| {
                    let next = pictures.waiting.pop_front();
                    pictures.working = next.is_some();
                    next
                });
                let Ok(Some((key, html))) = next else {
                    return;
                };
                let file = file(paths::page_pictures_dir(), &html, key.1);
                let saved = cx.background_executor().spawn({
                    let file = file.clone();
                    async move { small(&fs::read(file).ok()?) }
                });
                let image = match saved.await {
                    Some(saved) => Some(saved),
                    None => match maker.make(html, key.1, cx).await {
                        Ok(png) => {
                            (cx.background_executor())
                                .spawn(async move {
                                    let image = small(&png)?;
                                    if let Err(error) = save(&file, &image) {
                                        tracing::warn!("couldn't save a page's picture: {error}");
                                    }
                                    Some(image)
                                })
                                .await
                        }
                        Err(error) => {
                            tracing::warn!("couldn't make a page's picture: {error}");
                            None
                        }
                    },
                };
                let kept = cx.update(|window, cx| keep(key, image, window, cx));
                if kept.is_err() {
                    return;
                }
            }
        })
        .detach();
}

fn keep(key: Key, image: Option<RgbaImage>, window: &mut Window, cx: &mut App) {
    let dropped = cx.update_global(|pictures: &mut Pictures, _| {
        let Some(image) = image else {
            pictures.all.insert(key, Picture::Failed);
            return None;
        };
        (pictures.all).insert(key.clone(), Picture::Made(Arc::new(drawable(image))));
        pictures.made.push_back(key);
        let oldest = (pictures.made.len() > KEPT).then(|| pictures.made.pop_front())??;
        pictures.all.remove(&oldest)
    });
    if let Some(Picture::Made(image)) = dropped {
        window.drop_image(image).ok();
    }
    // The chat may be cached.
    window.refresh();
}

#[derive(Default)]
struct Maker {
    // Kept until the next is there: WebView2 quits with its last page and is slow to start.
    #[cfg(windows)]
    last: Option<crate::native::Native>,
}

impl Maker {
    #[cfg(windows)]
    async fn make(
        &mut self,
        html: SharedString,
        dark: bool,
        cx: &mut gpui::AsyncWindowContext,
    ) -> Result<Vec<u8>, String> {
        let (parent, scale) = cx
            .update(|window, _| (crate::native::Parent::of(window), window.scale_factor()))
            .map_err(|error| error.to_string())?;
        let timers = cx.background_executor().clone();
        let (native, png) = crate::native::picture(parent, html, dark, scale, &timers).await?;
        self.last = Some(native);
        png
    }

    #[cfg(not(windows))]
    async fn make(
        &mut self,
        _: SharedString,
        _: bool,
        _: &mut gpui::AsyncWindowContext,
    ) -> Result<Vec<u8>, String> {
        Err("there are no web views here".into())
    }
}

fn small(png: &[u8]) -> Option<RgbaImage> {
    let image = image::load_from_memory(png).ok()?;
    let (width, height) = PIXELS;
    Some(match (image.width(), image.height()) == PIXELS {
        true => image.into_rgba8(),
        false => (image.resize_exact(width, height, FilterType::Lanczos3)).into_rgba8(),
    })
}

fn drawable(mut image: RgbaImage) -> RenderImage {
    // GPUI draws BGRA.
    for pixel in image.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    RenderImage::new(vec![Frame::new(image)])
}

fn file(dir: &Path, html: &str, dark: bool) -> PathBuf {
    let name = hex::encode(Sha256::digest(html.as_bytes()));
    let theme = if dark { "dark" } else { "light" };
    dir.join(format!("{name}-{theme}.png"))
}

fn save(file: &Path, image: &RgbaImage) -> io::Result<()> {
    let mut png = io::Cursor::new(Vec::new());
    image
        .write_to(&mut png, image::ImageFormat::Png)
        .map_err(io::Error::other)?;
    fs::create_dir_all(file.parent().unwrap_or(Path::new("")))?;
    let partial = file.with_extension("tmp");
    fs::write(&partial, png.into_inner())?;
    fs::rename(&partial, file)
}

fn prune(dir: &Path) {
    for file in fs::read_dir(dir).into_iter().flatten().flatten() {
        let old = (file.metadata().and_then(|file| file.modified()).ok())
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age > KEPT_FILES);
        if old {
            fs::remove_file(file.path()).ok();
        }
    }
}

#[cfg(test)]
mod tests {
    use image::Rgba;

    use super::*;

    #[test]
    fn a_picture_is_saved_small_for_each_theme() {
        let dir = tempfile::tempdir().unwrap();
        let (light, dark) = (
            file(dir.path(), "<p>", false),
            file(dir.path(), "<p>", true),
        );
        assert_ne!(light, dark);
        assert_ne!(light, file(dir.path(), "<b>", false));

        let shot = RgbaImage::from_pixel(1120, 700, Rgba([200, 100, 50, 255]));
        let mut png = io::Cursor::new(Vec::new());
        shot.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let made = small(png.get_ref()).unwrap();
        assert_eq!(made.dimensions(), PIXELS);
        save(&light, &made).unwrap();
        assert_eq!(small(&fs::read(&light).unwrap()), Some(made));
        assert_eq!(small(b"not a picture"), None);
    }
}
