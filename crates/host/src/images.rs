use std::{
    fs, io,
    path::{Component, Path, Prefix},
    sync::atomic::{AtomicBool, Ordering},
};

use base64::prelude::{BASE64_STANDARD, Engine as _};
use mcp::ShownImage;
use percent_encoding::percent_decode_str;
use protocol::{AttachmentKind, MAX_ATTACHMENT, Reply};
use usvg::{ImageHrefResolver, Options, Tree};

use crate::{attachments, harness::GeneratedImage};

// Past these GPUI has no texture for it, or it takes too much memory to decode.
const MAX_SIDE: usize = 16_384;
const MAX_PIXELS: usize = 50_000_000;

// Copies an image inside `root` into the attachments, which is all a client can read, so it
// stays as it was shown. Errors are for the agent. Blocking.
pub(crate) fn show(attachments: &Path, root: &Path, path: &str) -> Result<ShownImage, String> {
    let bytes = read(root, path)?;
    let name = (Path::new(path).file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    keep(attachments, &name, &bytes).map_err(|why| format!("{path} {why}."))
}

// The same for an image the agent generated. A file is where the harness itself saved it, not a
// path the agent chose, so it may be anywhere. Blocking.
pub(crate) fn keep_generated(
    attachments: &Path,
    image: &GeneratedImage,
) -> Result<ShownImage, String> {
    let bytes = match image {
        GeneratedImage::Base64(data) => BASE64_STANDARD.decode(data).map_err(|e| e.to_string())?,
        GeneratedImage::File(path) => fs::read(path).map_err(|e| e.to_string())?,
    };
    if bytes.len() as u64 > MAX_ATTACHMENT {
        return Err("is over the size limit".into());
    }
    let ext = attachments::extension(attachments::media_type("", &bytes)).unwrap_or("png");
    keep(attachments, &format!("Generated image.{ext}"), &bytes)
}

// An image in an agent's markdown, as it is now: no copy is kept. Blocking.
pub(crate) fn linked(root: &Path, link: &str) -> Result<Reply, String> {
    let path = link_path(link);
    let (path, bytes) = match read(root, path) {
        Ok(bytes) => (path.into(), bytes),
        Err(error) => match percent_decode_str(path).decode_utf8() {
            Ok(decoded) if decoded != path => {
                let bytes = read(root, &decoded)?;
                (decoded, bytes)
            }
            _ => return Err(error),
        },
    };
    let (media_type, width, height) =
        check(&path, &bytes).map_err(|why| format!("{path} {why}."))?;
    Ok(Reply::Image {
        media_type: media_type.to_owned(),
        data: BASE64_STANDARD.encode(bytes),
        width,
        height,
    })
}

// `file:///C:/a.png` and the `/C:/a.png` Codex writes are both `C:/a.png`.
fn link_path(link: &str) -> &str {
    let path = link.strip_prefix("file://").unwrap_or(link);
    (path.strip_prefix('/'))
        .filter(|rest| matches!(rest.as_bytes(), [drive, b':', ..] if drive.is_ascii_alphabetic()))
        .unwrap_or(path)
}

// Errors say what's wrong with the image: "is a broken image".
fn keep(attachments: &Path, name: &str, bytes: &[u8]) -> Result<ShownImage, String> {
    let (_, width, height) = check(name, bytes)?;
    let attachment = (attachments::keep(attachments, name, bytes))
        .map_err(|error| format!("couldn't be copied: {error}"))?;
    Ok(ShownImage {
        attachment,
        width,
        height,
    })
}

// Its media type and size, if it's one clients can show.
fn check(name: &str, bytes: &[u8]) -> Result<(&'static str, u32, u32), String> {
    let media_type = attachments::media_type(name, bytes);
    let size = match AttachmentKind::of(media_type) {
        AttachmentKind::Image => raster_size(bytes),
        _ if media_type == "image/svg+xml" => svg_size(bytes),
        _ => Err("isn't a PNG, JPEG, GIF, WebP or SVG image".into()),
    };
    let (width, height) = size?;
    Ok((media_type, width, height))
}

fn read(root: &Path, path: &str) -> Result<Vec<u8>, String> {
    let failed = |error: io::Error| match error.kind() {
        io::ErrorKind::NotFound => format!("No file {path} in {}.", root.display()),
        _ => format!("Couldn't read {path}: {error}"),
    };
    let outside = || {
        format!(
            "{path} is outside {}: only images inside it can be shown. Save or copy it there first.",
            root.display()
        )
    };
    if on_another_share(root, Path::new(path)) {
        return Err(outside());
    }
    // Symlinks and `..` may lead anywhere; what counts is where they end up.
    let file = root.join(path).canonicalize().map_err(failed)?;
    if !file.starts_with(root.canonicalize().map_err(failed)?) {
        return Err(outside());
    }
    let meta = fs::metadata(&file).map_err(failed)?;
    if !meta.is_file() {
        return Err(format!("{path} isn't a file."));
    }
    if meta.len() > MAX_ATTACHMENT {
        let mb = MAX_ATTACHMENT / (1024 * 1024);
        return Err(format!("{path} is over the {mb} MB limit."));
    }
    fs::read(&file).map_err(failed)
}

// Windows signs in to a server just to look at a path on it, so an agent could send the user's
// credentials anywhere: these are refused before touching the file system.
fn on_another_share(root: &Path, path: &Path) -> bool {
    let (path, root) = (path.components().next(), root.components().next());
    match path {
        Some(Component::Prefix(prefix)) => {
            !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)) && path != root
        }
        _ => false,
    }
}

fn raster_size(bytes: &[u8]) -> Result<(u32, u32), String> {
    let size = imagesize::blob_size(bytes).map_err(|_| "is a broken image")?;
    let (width, height) = (size.width, size.height);
    if width == 0 || height == 0 {
        return Err("is an empty image".into());
    }
    if width.max(height) > MAX_SIDE || width.saturating_mul(height) > MAX_PIXELS {
        return Err(format!(
            "is too large at {width}×{height}: at most {MAX_SIDE} pixels a side and {} megapixels",
            MAX_PIXELS / 1_000_000
        ));
    }
    Ok((width as u32, height as u32))
}

// Parsed as GPUI will. It would open files an SVG links to, on the device of whoever looks at
// it, so one that links to any is refused.
fn svg_size(bytes: &[u8]) -> Result<(u32, u32), String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "isn't an SVG in UTF-8")?;
    let links = AtomicBool::new(false);
    let options = Options {
        image_href_resolver: ImageHrefResolver {
            resolve_data: ImageHrefResolver::default_data_resolver(),
            resolve_string: Box::new(|_, _| {
                links.store(true, Ordering::Relaxed);
                None
            }),
        },
        ..Options::default()
    };
    let tree =
        Tree::from_str(text, &options).map_err(|error| format!("is a broken SVG: {error}"))?;
    if links.load(Ordering::Relaxed) {
        return Err("links to other images: embed them as data: URLs".into());
    }
    let side = |side: f32| (side.round() as u32).max(1);
    Ok((side(tree.size().width()), side(tree.size().height())))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    // Enough of a PNG for its size.
    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        bytes.extend(width.to_be_bytes());
        bytes.extend(height.to_be_bytes());
        bytes.extend([8, 6, 0, 0, 0, 0, 0, 0, 0]);
        bytes
    }

    struct Folders {
        dir: tempfile::TempDir,
        root: PathBuf,
        attachments: PathBuf,
    }

    impl Folders {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().join("project");
            let attachments = dir.path().join("attachments");
            fs::create_dir_all(root.join("shots")).unwrap();
            fs::create_dir_all(&attachments).unwrap();
            Self {
                dir,
                root,
                attachments,
            }
        }

        fn show(&self, path: &str) -> Result<ShownImage, String> {
            show(&self.attachments, &self.root, path)
        }

        fn svg(&self, svg: &str) -> Result<ShownImage, String> {
            fs::write(self.root.join("a.svg"), svg).unwrap();
            self.show("a.svg")
        }
    }

    #[test]
    fn shows_a_copy_of_an_image_in_the_project() {
        let folders = Folders::new();
        let file = folders.root.join("shots").join("home.png");
        fs::write(&file, png(640, 480)).unwrap();
        for path in ["shots/home.png", &file.to_string_lossy()] {
            let shown = folders.show(path).unwrap();
            assert_eq!((shown.width, shown.height), (640, 480));
            assert_eq!(shown.attachment.name, "home.png");
            assert_eq!(shown.attachment.media_type, "image/png");
            assert!(attachments::exists(
                &folders.attachments,
                &shown.attachment.path
            ));
        }
        let shown = folders.show("shots/home.png").unwrap();
        fs::remove_file(&file).unwrap();
        let (media_type, _) =
            attachments::read(&folders.attachments, &shown.attachment.path).unwrap();
        assert_eq!(media_type, "image/png", "the copy outlives the file");
    }

    #[test]
    fn refuses_anything_outside_the_project() {
        let folders = Folders::new();
        let outside = folders.dir.path().join("secret.png");
        fs::write(&outside, png(1, 1)).unwrap();
        let sibling = folders.dir.path().join("project-2");
        fs::create_dir_all(&sibling).unwrap();
        fs::write(sibling.join("a.png"), png(1, 1)).unwrap();
        for path in [
            "../secret.png",
            "shots/../../secret.png",
            "../project-2/a.png",
            &outside.to_string_lossy(),
        ] {
            let error = folders.show(path).unwrap_err();
            assert!(error.contains("is outside"), "{error}");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, folders.root.join("link.png")).unwrap();
            let error = folders.show("link.png").unwrap_err();
            assert!(error.contains("is outside"), "{error}");
        }
        assert_eq!(fs::read_dir(&folders.attachments).unwrap().count(), 0);
    }

    #[test]
    fn reads_links_as_agents_write_them() {
        let folders = Folders::new();
        let file = folders.root.join("shots").join("my home.png");
        fs::write(&file, png(640, 480)).unwrap();
        fs::write(folders.root.join("100%25.png"), png(1, 1)).unwrap();
        let absolute = file.to_string_lossy().replace('\\', "/");
        let rooted = format!("/{}", absolute.trim_start_matches('/'));
        for link in [
            "shots/my home.png",
            "./shots/my%20home.png",
            &absolute,
            &rooted,
            &format!("file://{rooted}"),
            &format!("file://{}", rooted.replace(' ', "%20")),
        ] {
            let Reply::Image {
                media_type,
                data,
                width,
                height,
            } = linked(&folders.root, link).unwrap()
            else {
                panic!("not an image: {link}");
            };
            assert_eq!((&*media_type, width, height), ("image/png", 640, 480));
            assert_eq!(BASE64_STANDARD.decode(data).unwrap(), png(640, 480));
        }
        assert!(linked(&folders.root, "100%25.png").is_ok(), "its own name");

        fs::write(folders.dir.path().join("secret.png"), png(1, 1)).unwrap();
        for link in ["../secret.png", "%2E%2E/secret.png"] {
            let error = linked(&folders.root, link).unwrap_err();
            assert!(error.contains("is outside"), "{error}");
        }
        assert!(linked(&folders.root, "gone.png").is_err());
        assert_eq!(fs::read_dir(&folders.attachments).unwrap().count(), 0);
    }

    #[cfg(windows)]
    #[test]
    fn never_looks_at_another_share() {
        let root = Path::new(r"C:\project");
        for path in [
            r"\\evil\share\a.png",
            "//evil/share/a.png",
            r"\\?\UNC\evil\share\a.png",
            r"\\.\pipe\a",
        ] {
            assert!(on_another_share(root, Path::new(path)), "{path}");
            let error = linked(root, &path.replace('\\', "%5C")).unwrap_err();
            assert!(
                error.contains("is outside") || error.contains("No file"),
                "{error}"
            );
        }
        for path in ["a.png", "C:/project/a.png", r"D:\a.png", r"\a.png"] {
            assert!(!on_another_share(root, Path::new(path)), "{path}");
        }
        let share = Path::new(r"\\nas\code\project");
        assert!(!on_another_share(
            share,
            Path::new(r"\\nas\code\project\a.png")
        ));
        assert!(on_another_share(share, Path::new(r"\\evil\code\a.png")));
    }

    #[test]
    fn refuses_what_isnt_an_image_it_can_show() {
        let folders = Folders::new();
        let refused = |path: &str, bytes: &[u8], why: &str| {
            fs::write(folders.root.join(path), bytes).unwrap();
            let error = folders.show(path).unwrap_err();
            assert!(error.contains(why), "{error}");
        };
        refused("notes.txt", b"hi", "isn't a PNG, JPEG, GIF, WebP or SVG");
        refused("fake.png", b"hi", "isn't a PNG, JPEG, GIF, WebP or SVG");
        refused("cut.png", b"\x89PNG\r\n\x1a\n", "broken image");
        refused("long.png", &png(100, 20_000), "too large at 100×20000");
        refused("wide.png", &png(10_000, 10_000), "too large");
        refused(
            "big.png",
            &vec![0; MAX_ATTACHMENT as usize + 1],
            "over the 10 MB limit",
        );
        assert!(folders.show("gone.png").unwrap_err().contains("No file"));
        assert!(folders.show("shots").unwrap_err().contains("isn't a file"));
    }

    #[test]
    fn keeps_a_copy_of_a_generated_image() {
        let folders = Folders::new();
        let file = folders.dir.path().join("exec-1.png");
        fs::write(&file, png(300, 200)).unwrap();
        let data = BASE64_STANDARD.encode(png(300, 200));
        for image in [GeneratedImage::Base64(data), GeneratedImage::File(file)] {
            let shown = keep_generated(&folders.attachments, &image).unwrap();
            assert_eq!((shown.width, shown.height), (300, 200));
            assert_eq!(shown.attachment.name, "Generated image.png");
            let path = &shown.attachment.path;
            assert!(attachments::exists(&folders.attachments, path));
        }
        for broken in [
            GeneratedImage::Base64("not base64".into()),
            GeneratedImage::Base64(BASE64_STANDARD.encode("hi")),
            GeneratedImage::Base64(BASE64_STANDARD.encode(vec![0; MAX_ATTACHMENT as usize + 1])),
            GeneratedImage::File(folders.dir.path().join("gone.png")),
        ] {
            assert!(keep_generated(&folders.attachments, &broken).is_err());
        }
    }

    #[test]
    fn svgs_have_their_own_size_and_no_links() {
        let folders = Folders::new();
        let open = r#"<svg xmlns="http://www.w3.org/2000/svg" "#;
        let shown = folders
            .svg(&format!(r#"{open} width="300" height="200"/>"#))
            .unwrap();
        assert_eq!((shown.width, shown.height), (300, 200));
        assert_eq!(shown.attachment.media_type, "image/svg+xml");
        let shown = folders.svg(&format!(r#"{open} viewBox="0 0 64 32"/>"#));
        let shown = shown.unwrap();
        assert_eq!((shown.width, shown.height), (64, 32));

        let image = |href: &str| {
            format!(
                r#"{open} width="9" height="9"><image width="9" height="9" href="{href}"/></svg>"#
            )
        };
        for href in ["/etc/logo.png", r"\\evil\share\a.png", "https://a.b/c.png"] {
            let error = folders.svg(&image(href)).unwrap_err();
            assert!(error.contains("links to other images"), "{error}");
        }
        folders
            .svg(&image("data:image/png;base64,iVBORw0KGgo="))
            .unwrap();
        assert!(folders.svg("<svg").unwrap_err().contains("broken SVG"));
    }
}
