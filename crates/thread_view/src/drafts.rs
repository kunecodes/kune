use std::{
    collections::BTreeMap,
    fmt, fs, io,
    path::{Path, PathBuf},
    str::FromStr,
    time::Duration,
};

use client::{ProjectRef, ThreadRef};
use gpui::{App, AppContext, Context, Entity, Global, SharedString, Task};
use protocol::{ContentBlock, ForkedFrom, HarnessId, RunConfig, WorktreeBase};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{attachments::Thumbnails, thread_view::Outgoing};

const SAVE_DELAY: Duration = Duration::from_millis(500);
const TITLE_CHARS: usize = 120;

// Not the ID of the thread it becomes: each try to create that gets its own. Sorts by age.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DraftId(Uuid);

impl DraftId {
    pub fn generate() -> Self {
        Self(Uuid::now_v7())
    }
}

impl fmt::Display for DraftId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl fmt::Debug for DraftId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DraftId({self})")
    }
}

impl FromStr for DraftId {
    type Err = uuid::Error;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Uuid::parse_str(text).map(Self)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum DraftKey {
    New(DraftId),
    Thread(ThreadRef),
}

// What a new thread's draft will create it with.
#[derive(Clone, PartialEq)]
pub(crate) struct Start {
    pub project: ProjectRef,
    pub harness: HarnessId,
    pub worktree: Option<WorktreeBase>,
    pub config: RunConfig,
    pub from: Option<ForkedFrom>,
}

#[derive(Clone)]
pub struct Kept {
    pub(crate) outgoing: Outgoing,
    // `None` for a thread that's there already.
    pub(crate) start: Option<Start>,
}

// A new thread's draft, as a list shows it.
#[derive(Clone, PartialEq, Debug)]
pub struct DraftSummary {
    pub id: DraftId,
    pub project: ProjectRef,
    pub harness: HarnessId,
    pub title: SharedString,
}

// Every composer's unsent message. Notifies when a draft comes, goes or is listed differently,
// not on every key.
#[derive(Default)]
pub struct Drafts {
    kept: BTreeMap<DraftKey, Kept>,
    // `None` keeps them in memory only.
    file: Option<PathBuf>,
    dirty: bool,
    save: Option<Task<()>>,
}

struct GlobalDrafts(Entity<Drafts>);

impl Global for GlobalDrafts {}

// Loads the saved drafts; without it they're kept in memory only.
pub fn init_drafts(cx: &mut App) {
    let drafts = cx.new(|_| Drafts::load(paths::drafts_file()));
    cx.set_global(GlobalDrafts(drafts.clone()));
    cx.on_app_quit(move |cx| {
        drafts.update(cx, |drafts, _| drafts.flush());
        async {}
    })
    .detach();
}

// Before another process takes over: writes what's still waiting to be saved.
pub fn flush_drafts(cx: &mut App) {
    Drafts::global(cx).update(cx, |drafts, _| drafts.flush());
}

impl Drafts {
    fn flush(&mut self) {
        self.save = None;
        self.save_now();
    }

    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(drafts) = cx.try_global::<GlobalDrafts>() {
            return drafts.0.clone();
        }
        let drafts = cx.new(|_| Self::default());
        cx.set_global(GlobalDrafts(drafts.clone()));
        drafts
    }

    pub fn has(&self, key: DraftKey) -> bool {
        self.kept.contains_key(&key)
    }

    // `None` for one with nothing written on it, kept only for the thread it continues.
    pub fn summary(&self, id: DraftId) -> Option<DraftSummary> {
        let kept = self.kept.get(&DraftKey::New(id))?;
        if kept.outgoing.is_empty() {
            return None;
        }
        let start = kept.start.as_ref()?;
        let title: String = kept.outgoing.preview().chars().take(TITLE_CHARS).collect();
        Some(DraftSummary {
            id,
            project: start.project,
            harness: start.harness.clone(),
            title: title.into(),
        })
    }

    // Of new threads, the latest first.
    pub fn new_threads(&self) -> impl Iterator<Item = DraftSummary> + '_ {
        self.kept.keys().rev().filter_map(|key| match key {
            DraftKey::New(id) => self.summary(*id),
            DraftKey::Thread(_) => None,
        })
    }

    pub fn project(&self, id: DraftId) -> Option<ProjectRef> {
        let kept = self.kept.get(&DraftKey::New(id))?;
        Some(kept.start.as_ref()?.project)
    }

    pub(crate) fn get(&self, key: DraftKey) -> Option<&Kept> {
        self.kept.get(&key)
    }

    // Returns what was there.
    pub fn set(
        &mut self,
        key: DraftKey,
        kept: Option<Kept>,
        cx: &mut Context<Self>,
    ) -> Option<Kept> {
        if kept.is_none() && !self.has(key) {
            return None;
        }
        let listed = |this: &Self| {
            let summary = match key {
                DraftKey::New(id) => this.summary(id),
                DraftKey::Thread(_) => None,
            };
            (this.has(key), summary)
        };
        let before = listed(self);
        let old = match kept {
            Some(kept) => self.kept.insert(key, kept),
            None => self.kept.remove(&key),
        };
        if listed(self) != before {
            cx.notify();
        }
        self.save_soon(cx);
        old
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
        match settings::save_json(path, &self.saved()) {
            Ok(()) => self.dirty = false,
            Err(err) => tracing::warn!("failed to save {}: {err}", path.display()),
        }
    }

    fn saved(&self) -> Saved {
        let mut saved = Saved::default();
        for (key, Kept { outgoing, start }) in &self.kept {
            // Empty while its only attachment is still uploading.
            let content = outgoing.content();
            if content.is_empty() {
                continue;
            }
            match (key, start) {
                (DraftKey::New(id), Some(start)) => saved.new_threads.push(SavedNew {
                    id: *id,
                    project: start.project.to_string(),
                    harness: start.harness.clone(),
                    worktree: start.worktree.clone(),
                    config: start.config.clone(),
                    from: start.from,
                    content,
                }),
                (DraftKey::Thread(thread), _) => saved.threads.push(SavedThread {
                    thread: thread.to_string(),
                    content,
                }),
                (DraftKey::New(_), None) => {}
            }
        }
        saved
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
                tracing::warn!(
                    "not keeping drafts: failed to read {}: {err}",
                    path.display()
                );
                return Self::default();
            }
        };
        let saved: Saved = match serde_json::from_slice(&json) {
            Ok(saved) => saved,
            Err(err) => {
                tracing::warn!("failed to parse {}, set aside: {err}", path.display());
                if let Err(err) = fs::rename(path, path.with_extension("json.corrupt")) {
                    tracing::warn!("couldn't set it aside, not keeping drafts: {err}");
                    return Self::default();
                }
                return this;
            }
        };
        let outgoing = |content: &[ContentBlock]| {
            Outgoing::from_content(content, &mut 0, &Thumbnails::default())
        };
        for new in saved.new_threads {
            let (Ok(project), Some(outgoing)) = (new.project.parse(), outgoing(&new.content))
            else {
                continue;
            };
            let start = Some(Start {
                project,
                harness: new.harness,
                worktree: new.worktree,
                config: new.config,
                from: new.from,
            });
            (this.kept).insert(DraftKey::New(new.id), Kept { outgoing, start });
        }
        for of in saved.threads {
            let (Ok(thread), Some(outgoing)) = (of.thread.parse(), outgoing(&of.content)) else {
                continue;
            };
            let start = None;
            (this.kept).insert(DraftKey::Thread(thread), Kept { outgoing, start });
        }
        this
    }
}

// Messages as they'd be sent, so pills and uploaded attachments come back too.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    new_threads: Vec<SavedNew>,
    threads: Vec<SavedThread>,
}

#[derive(Serialize, Deserialize)]
struct SavedNew {
    id: DraftId,
    project: String,
    harness: HarnessId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    worktree: Option<WorktreeBase>,
    #[serde(default)]
    config: RunConfig,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    from: Option<ForkedFrom>,
    content: Vec<ContentBlock>,
}

#[derive(Serialize, Deserialize)]
struct SavedThread {
    thread: String,
    content: Vec<ContentBlock>,
}

#[cfg(test)]
mod tests {
    use protocol::{Attachment, AttachmentKind, DeviceId, LineRange, ProjectId, ThreadId, TurnId};

    use super::*;

    fn kept(content: &[ContentBlock], start: Option<Start>) -> Kept {
        Kept {
            outgoing: Outgoing::from_content(content, &mut 0, &Thumbnails::default()).unwrap(),
            start,
        }
    }

    #[test]
    fn drafts_come_back_from_disk() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("drafts.json");
        let host = DeviceId::generate();
        let start = Start {
            project: ProjectRef {
                host,
                project: ProjectId::generate(),
            },
            harness: HarnessId::CLAUDE_CODE,
            worktree: Some(WorktreeBase::Branch {
                name: "topic".into(),
            }),
            config: RunConfig {
                model: Some("opus".into()),
                ..RunConfig::default()
            },
            from: Some(ForkedFrom {
                thread_id: ThreadId::generate(),
                turn_id: TurnId::generate(),
            }),
        };
        let written = [
            ContentBlock::Text {
                text: "Look at ".into(),
            },
            ContentBlock::FileRef {
                path: "src/a file.rs".into(),
                lines: Some(LineRange { start: 4, end: 4 }),
            },
            ContentBlock::Text {
                text: " with ".into(),
            },
            ContentBlock::Secret {
                name: "TOKEN".into(),
                path: None,
            },
            ContentBlock::Text {
                text: " and\n\nthis".into(),
            },
            ContentBlock::Attachment(Attachment {
                name: "shot.png".into(),
                path: "/attachments/shot.png".into(),
                media_type: "image/png".into(),
                size: 3,
                kind: AttachmentKind::Image,
            }),
        ];
        let id = DraftId::generate();
        let thread = DraftKey::Thread(ThreadRef {
            host,
            thread: ThreadId::generate(),
        });
        let mut drafts = Drafts::load(&path);
        (drafts.kept).insert(DraftKey::New(id), kept(&written, Some(start.clone())));
        drafts.kept.insert(thread, kept(&written[..1], None));
        drafts.dirty = true;
        drafts.save_now();

        let loaded = Drafts::load(&path);
        let new = loaded.get(DraftKey::New(id)).unwrap();
        assert!(new.start == Some(start));
        assert_eq!(new.outgoing.content(), written);
        assert_eq!(
            loaded.summary(id).unwrap().title,
            "Look at @src/a file.rs:4 with @TOKEN and"
        );
        assert!(loaded.has(thread));

        fs::write(&path, "{").unwrap();
        assert!(Drafts::load(&path).kept.is_empty());
        assert!(path.with_extension("json.corrupt").exists());
    }
}
