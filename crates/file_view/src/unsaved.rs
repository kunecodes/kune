use std::{collections::HashMap, fs, io, path::Path, path::PathBuf, sync::Arc, time::Duration};

use gpui::{App, AppContext, Context, Entity, Global, Task};
use gpui_base::input::Rope;
use protocol::{DeviceId, FileRoot};
use serde::{Deserialize, Serialize};

const SAVE_DELAY: Duration = Duration::from_millis(500);

#[derive(Clone, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub struct FileKey {
    pub host: DeviceId,
    pub root: FileRoot,
    pub path: String,
}

impl FileKey {
    // Once `from`, this file or a folder it's in, is at `to`. `None` for any other.
    pub fn moved(&self, from: &FileKey, to: &str) -> Option<Self> {
        let rest = self.path.strip_prefix(&from.path)?;
        let inside = rest.is_empty() || rest.starts_with('/');
        (inside && (self.host, self.root) == (from.host, from.root)).then(|| Self {
            path: format!("{to}{rest}"),
            ..self.clone()
        })
    }
}

#[derive(Clone)]
pub(crate) struct Kept {
    pub text: Rope,
    // What was on the disk as the edits were made, to tell them from later changes there.
    pub base: Arc<str>,
}

// Every file's text that isn't saved, in open tabs or not. On disk too, so quitting loses none.
#[derive(Default)]
pub struct Unsaved {
    // `None` keeps it in memory only.
    file: Option<PathBuf>,
    kept: HashMap<FileKey, Kept>,
    dirty: bool,
    save: Option<Task<()>>,
}

struct GlobalUnsaved(Entity<Unsaved>);

impl Global for GlobalUnsaved {}

// Before the window opens, whose tabs show what's in it.
pub fn init_unsaved(cx: &mut App) {
    let unsaved = cx.new(|_| Unsaved::load(paths::unsaved_file()));
    cx.set_global(GlobalUnsaved(unsaved));
    cx.on_app_quit(|cx| {
        flush_unsaved(cx);
        async {}
    })
    .detach();
}

// Before another process takes over: writes what's still waiting to be saved.
pub fn flush_unsaved(cx: &mut App) {
    Unsaved::global(cx).update(cx, |unsaved, _| {
        unsaved.save = None;
        unsaved.save_now();
    });
}

impl Unsaved {
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(unsaved) = cx.try_global::<GlobalUnsaved>() {
            return unsaved.0.clone();
        }
        let unsaved = cx.new(|_| Self::default());
        cx.set_global(GlobalUnsaved(unsaved.clone()));
        unsaved
    }

    pub fn has(&self, file: &FileKey) -> bool {
        self.kept.contains_key(file)
    }

    // For good: the file is as it's on the disk again.
    pub fn discard(&mut self, file: &FileKey, cx: &mut Context<Self>) {
        self.set(file, None, cx);
    }

    // `from`, a file or a folder, is at `to` now.
    pub fn moved(&mut self, from: &FileKey, to: &str, cx: &mut Context<Self>) {
        let moved: Vec<_> = (self.kept.keys())
            .filter_map(|file| Some((file.clone(), file.moved(from, to)?)))
            .collect();
        for (old, new) in moved {
            let kept = self.get(&old).cloned();
            self.set(&old, None, cx);
            self.set(&new, kept, cx);
        }
    }

    pub(crate) fn get(&self, file: &FileKey) -> Option<&Kept> {
        self.kept.get(file)
    }

    pub(crate) fn set(&mut self, file: &FileKey, kept: Option<Kept>, cx: &mut Context<Self>) {
        let had = self.has(file);
        let has = kept.is_some();
        match kept {
            Some(kept) => _ = self.kept.insert(file.clone(), kept),
            None => _ = self.kept.remove(file),
        }
        if had != has {
            cx.notify();
        }
        if had || has {
            self.save_soon(cx);
        }
    }

    fn save_soon(&mut self, cx: &mut Context<Self>) {
        if self.file.is_none() {
            return;
        }
        self.dirty = true;
        let timer = cx.background_executor().timer(SAVE_DELAY);
        // On the main thread so it can't race the quit flush.
        self.save = Some(cx.spawn(async move |this, cx| {
            timer.await;
            this.update(cx, |this, _| this.save_now()).ok();
        }));
    }

    fn save_now(&mut self) {
        let Some(path) = self.file.as_ref().filter(|_| self.dirty) else {
            return;
        };
        let files = (self.kept.iter())
            .map(|(file, kept)| SavedText {
                file: file.clone(),
                text: kept.text.to_string(),
                base: kept.base.to_string(),
            })
            .collect();
        match settings::save_json(path, &Saved { files }) {
            Ok(()) => self.dirty = false,
            Err(err) => tracing::warn!("failed to save {}: {err}", path.display()),
        }
    }

    fn load(path: &Path) -> Self {
        let mut this = Self {
            file: Some(path.to_owned()),
            ..Self::default()
        };
        let json = match fs::read(path) {
            Ok(json) => json,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return this,
            Err(err) => {
                tracing::warn!("not keeping unsaved files: {}: {err}", path.display());
                return Self::default();
            }
        };
        match serde_json::from_slice::<Saved>(&json) {
            Ok(saved) => {
                let kept = saved.files.into_iter().map(|saved| {
                    let kept = Kept {
                        text: Rope::from(saved.text),
                        base: saved.base.into(),
                    };
                    (saved.file, kept)
                });
                this.kept = kept.collect();
            }
            Err(err) => {
                tracing::warn!("failed to parse {}, set aside: {err}", path.display());
                if let Err(err) = fs::rename(path, path.with_extension("json.corrupt")) {
                    tracing::warn!("couldn't set it aside, not keeping unsaved files: {err}");
                    return Self::default();
                }
            }
        }
        this
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    files: Vec<SavedText>,
}

#[derive(Serialize, Deserialize)]
struct SavedText {
    #[serde(flatten)]
    file: FileKey,
    text: String,
    base: String,
}

#[cfg(test)]
mod tests {
    use protocol::ProjectId;

    use super::*;

    #[test]
    fn unsaved_text_comes_back_from_disk() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("unsaved.json");
        let file = FileKey {
            host: DeviceId::generate(),
            root: FileRoot {
                project_id: ProjectId::generate(),
                thread_id: None,
            },
            path: "src/a.rs".into(),
        };
        let mut unsaved = Unsaved::load(&path);
        let kept = Kept {
            text: Rope::from("mine\n"),
            base: "old\n".into(),
        };
        unsaved.kept.insert(file.clone(), kept);
        unsaved.dirty = true;
        unsaved.save_now();

        let loaded = Unsaved::load(&path);
        let kept = loaded.get(&file).unwrap();
        assert_eq!(
            (kept.text.to_string().as_str(), &*kept.base),
            ("mine\n", "old\n")
        );

        fs::write(&path, "{").unwrap();
        assert!(Unsaved::load(&path).kept.is_empty());
        assert!(path.with_extension("json.corrupt").exists());
    }
}
