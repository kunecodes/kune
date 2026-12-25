use std::{
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use base64::{Engine, prelude::BASE64_STANDARD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    LinkPreview,
    fetch::Page,
    icon::{self, LinkIcon},
};

const DAY: u64 = 24 * 60 * 60;
const FRESH: u64 = 7 * DAY;
// A page without a title or an icon may just have been down.
const FRESH_EMPTY: u64 = DAY;
const KEPT: Duration = Duration::from_secs(30 * DAY);

// A file per link, named by its hash.
pub(crate) struct Cache {
    dir: PathBuf,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    title: Option<String>,
    // A PNG in base64.
    icon: Option<String>,
    fetched_at: u64,
}

impl Cache {
    pub fn new(dir: &Path) -> Self {
        Self {
            dir: dir.to_owned(),
        }
    }

    fn file(&self, url: &str) -> PathBuf {
        let name = hex::encode(Sha256::digest(url.as_bytes()));
        self.dir.join(format!("{name}.json"))
    }

    // And whether it's still fresh.
    pub fn read(&self, url: &str) -> Option<(LinkPreview, bool)> {
        let entry: Entry = serde_json::from_slice(&fs::read(self.file(url)).ok()?).ok()?;
        let icon = (entry.icon.as_deref())
            .and_then(|icon| BASE64_STANDARD.decode(icon).ok())
            .and_then(|png| icon::decode(&png));
        let fresh = match entry.title.is_none() && icon.is_none() {
            true => FRESH_EMPTY,
            false => FRESH,
        };
        let preview = LinkPreview {
            title: entry.title.map(Into::into),
            icon: icon.map(LinkIcon::new),
        };
        Some((preview, now().saturating_sub(entry.fetched_at) < fresh))
    }

    pub fn write(&self, url: &str, page: &Page) {
        let icon = page.icon.as_ref().and_then(icon::encode);
        let entry = Entry {
            title: page.title.clone(),
            icon: icon.map(|png| BASE64_STANDARD.encode(png)),
            fetched_at: now(),
        };
        if let Err(err) = self.save(&self.file(url), &entry) {
            tracing::warn!("couldn't save a link preview: {err}");
        }
    }

    fn save(&self, file: &Path, entry: &Entry) -> io::Result<()> {
        let partial = file.with_extension("tmp");
        fs::write(&partial, serde_json::to_vec(entry)?)?;
        fs::rename(&partial, file)
    }

    pub fn prune(&self) {
        let Ok(files) = fs::read_dir(&self.dir) else {
            return;
        };
        for file in files.flatten() {
            let old = (file.metadata().and_then(|file| file.modified()).ok())
                .and_then(|modified| modified.elapsed().ok())
                .is_some_and(|age| age > KEPT);
            if old {
                let _ = fs::remove_file(file.path());
            }
        }
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}
