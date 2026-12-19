use std::{
    fs, io,
    path::{Path, PathBuf},
};

use base64::prelude::{BASE64_STANDARD, Engine as _};
use protocol::{Attachment, AttachmentKind, HostPath, MAX_ATTACHMENT};

use crate::HostError;

const MAX_NAME: usize = 120;
const FALLBACK_NAME: &str = "attachment";
const OCTET_STREAM: &str = "application/octet-stream";

const EXTENSIONS: &[(&str, &str)] = &[
    ("png", "image/png"),
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("gif", "image/gif"),
    ("webp", "image/webp"),
    ("svg", "image/svg+xml"),
    ("bmp", "image/bmp"),
    ("pdf", "application/pdf"),
    ("json", "application/json"),
    ("txt", "text/plain"),
    ("md", "text/markdown"),
    ("csv", "text/csv"),
    ("html", "text/html"),
];

// Each upload gets its own folder, so the file keeps the name the user gave it. Blocking.
pub(crate) fn store(dir: &Path, name: &str, data: &str) -> Result<Attachment, HostError> {
    let name = file_name(name);
    if data.len() as u64 > MAX_ATTACHMENT.div_ceil(3) * 4 {
        return Err(too_large(&name));
    }
    let bytes = BASE64_STANDARD
        .decode(data)
        .map_err(|_| HostError::InvalidRequest(format!("{name} isn't base64")))?;
    if bytes.len() as u64 > MAX_ATTACHMENT {
        return Err(too_large(&name));
    }
    keep(dir, &name, &bytes).map_err(HostError::Attachment)
}

// Blocking.
pub(crate) fn keep(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<Attachment> {
    let name = file_name(name);
    let folder = dir.join(uuid::Uuid::now_v7().simple().to_string());
    let path = folder.join(&name);
    fs::create_dir_all(&folder)?;
    fs::write(&path, bytes)?;
    let media_type = media_type(&name, bytes);
    Ok(Attachment {
        kind: AttachmentKind::of(media_type),
        name,
        path: HostPath::from(path.as_path()),
        media_type: media_type.to_owned(),
        size: bytes.len() as u64,
    })
}

// Only files under `dir`: a client gets nothing else off the host this way. Blocking.
pub(crate) fn read(dir: &Path, path: &HostPath) -> Result<(String, String), HostError> {
    let not_found = || HostError::NotFound(format!("no attachment {path}"));
    let file = stored(dir, path.as_path()).ok_or_else(not_found)?;
    let bytes = fs::read(&file).map_err(|_| not_found())?;
    if bytes.len() as u64 > MAX_ATTACHMENT {
        return Err(too_large(path.as_str()));
    }
    let media_type = media_type(&file.to_string_lossy(), &bytes);
    Ok((media_type.to_owned(), BASE64_STANDARD.encode(bytes)))
}

pub(crate) fn exists(dir: &Path, path: &HostPath) -> bool {
    stored(dir, path.as_path()).is_some_and(|file| file.is_file())
}

fn stored(dir: &Path, path: &Path) -> Option<PathBuf> {
    let dir = fs::canonicalize(dir).ok()?;
    let file = fs::canonicalize(path).ok()?;
    (file.starts_with(&dir) && file != dir).then_some(file)
}

fn too_large(name: &str) -> HostError {
    let mb = MAX_ATTACHMENT / (1024 * 1024);
    HostError::InvalidRequest(format!("{name} is over the {mb} MB limit"))
}

// The last part of `name`, safe as a file name on every OS.
pub(crate) fn file_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let cleaned: String = base
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let cleaned = cleaned.trim_matches([' ', '.']);
    if cleaned.is_empty() {
        return FALLBACK_NAME.to_owned();
    }
    if cleaned.chars().count() <= MAX_NAME {
        return cleaned.to_owned();
    }
    // Too long: keep the extension and as much of the stem as fits.
    let ext = Path::new(cleaned)
        .extension()
        .and_then(|ext| ext.to_str())
        .filter(|ext| ext.chars().count() < 16)
        .map(|ext| format!(".{ext}"))
        .unwrap_or_default();
    let stem: String = cleaned
        .chars()
        .take(MAX_NAME - ext.chars().count())
        .collect();
    format!("{}{ext}", stem.trim_end_matches([' ', '.']))
}

// The bytes decide for the image types models take, so a misnamed file isn't sent as one.
pub(crate) fn media_type(name: &str, bytes: &[u8]) -> &'static str {
    if let Some(sniffed) = sniff(bytes) {
        return sniffed;
    }
    let ext = Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase);
    let by_name = ext.and_then(|ext| {
        (EXTENSIONS.iter())
            .find(|(known, _)| *known == ext)
            .map(|(_, media_type)| *media_type)
    });
    match by_name {
        Some(media_type) if AttachmentKind::of(media_type) == AttachmentKind::Image => OCTET_STREAM,
        Some(media_type) => media_type,
        None => OCTET_STREAM,
    }
}

pub(crate) fn extension(media_type: &str) -> Option<&'static str> {
    (EXTENSIONS.iter())
        .find(|(_, known)| *known == media_type)
        .map(|(ext, _)| *ext)
}

fn sniff(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n rest";

    #[test]
    fn stores_under_its_own_name() {
        let dir = tempfile::tempdir().unwrap();
        let data = BASE64_STANDARD.encode(PNG);
        let stored = store(dir.path(), "C:\\shots\\screen shot.png", &data).unwrap();
        assert_eq!(stored.name, "screen shot.png");
        assert_eq!(stored.kind, AttachmentKind::Image);
        assert_eq!(stored.media_type, "image/png");
        assert_eq!(stored.size, PNG.len() as u64);
        assert!(stored.path.as_str().ends_with("screen shot.png"));
        assert_eq!(fs::read(stored.path.as_path()).unwrap(), PNG);

        let again = store(dir.path(), "screen shot.png", &data).unwrap();
        assert_ne!(again.path, stored.path);
    }

    #[test]
    fn reads_only_what_it_stored() {
        let dir = tempfile::tempdir().unwrap();
        let attachments = dir.path().join("attachments");
        fs::create_dir_all(&attachments).unwrap();
        let stored = store(&attachments, "a.png", &BASE64_STANDARD.encode(PNG)).unwrap();
        let (media_type, data) = read(&attachments, &stored.path).unwrap();
        assert_eq!(media_type, "image/png");
        assert_eq!(BASE64_STANDARD.decode(data).unwrap(), PNG);
        assert!(exists(&attachments, &stored.path));

        let outside = dir.path().join("secret.txt");
        fs::write(&outside, "no").unwrap();
        let sneaky = attachments.join("..").join("secret.txt");
        for path in [outside, sneaky, attachments.clone()] {
            let path = HostPath::from(path.as_path());
            assert!(matches!(
                read(&attachments, &path),
                Err(HostError::NotFound(_))
            ));
            assert!(!exists(&attachments, &path));
        }
    }

    #[test]
    fn refuses_bad_uploads() {
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(
            store(dir.path(), "a.txt", "not base64!"),
            Err(HostError::InvalidRequest(_))
        ));
        let big = BASE64_STANDARD.encode(vec![0u8; MAX_ATTACHMENT as usize + 1]);
        assert!(matches!(
            store(dir.path(), "big.bin", &big),
            Err(HostError::InvalidRequest(_))
        ));
    }

    #[test]
    fn names_are_safe() {
        assert_eq!(file_name("../../etc/passwd"), "passwd");
        assert_eq!(file_name("a:b?.txt"), "a_b_.txt");
        assert_eq!(file_name(" .. "), FALLBACK_NAME);
        assert_eq!(file_name(""), FALLBACK_NAME);
        let long = format!("{}.png", "x".repeat(300));
        let name = file_name(&long);
        assert_eq!(name.chars().count(), MAX_NAME);
        assert!(name.ends_with(".png"));
    }

    #[test]
    fn media_types_trust_the_bytes_for_images() {
        assert_eq!(media_type("a.bin", PNG), "image/png");
        assert_eq!(media_type("a.png", b"not a png"), OCTET_STREAM);
        assert_eq!(media_type("A.PDF", b"%PDF"), "application/pdf");
        assert_eq!(media_type("notes.md", b"# hi"), "text/markdown");
        assert_eq!(media_type("x", b"?"), OCTET_STREAM);
        assert_eq!(media_type("a.webp", b"RIFF\0\0\0\0WEBPVP8 "), "image/webp");
    }
}
