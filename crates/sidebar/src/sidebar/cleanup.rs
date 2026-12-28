use std::{
    collections::{BTreeMap, HashSet},
    time::Duration,
};

use client::{Client, ConnectionStatus, ThreadRef};
use gpui::{App, Context};
use protocol::Timestamp;
use settings::Settings;
use ui::{Toast, ToastKind};
use workspace::Workspace;

use super::{Sidebar, active_row, warn_on_error};
use crate::model::Row;

// How exactly `kept_threads` is noted: each note is a write to disk.
const NOTE_EVERY: i64 = 60 * 60 * 1000;

impl Sidebar {
    // Takes along the threads under it, but for those still working: archiving would stop them.
    pub(super) fn mark_done(&self, id: ThreadRef, cx: &App) {
        let toast = |_| Toast::new(ToastKind::Success, "Marked as done");
        archive(self.with_kids(id, cx), toast, cx);
    }

    pub(super) fn reopen(&self, id: ThreadRef, cx: &App) {
        unarchive(self.with_kids(id, cx), cx);
    }

    fn with_kids(&self, id: ThreadRef, cx: &App) -> Vec<ThreadRef> {
        let model = self.saved_model(cx);
        let families = model.families();
        let kids = families
            .get(&id)
            .into_iter()
            .flat_map(|family| &family.kids);
        let kids = kids.filter(|kid| !kid.is_working()).map(|kid| kid.id);
        std::iter::once(id).chain(kids).collect()
    }

    // Archives this device's inactive threads. Other devices see to their own: only they know
    // which have a draft or a section there.
    pub(super) fn clean_up(&mut self, now: Timestamp, cx: &mut Context<Self>) {
        let after = cx.settings().cleanup_after();
        // A tick late, so nothing goes while the user is still picking the days.
        let settled = std::mem::replace(&mut self.cleanup_after, after) == after;
        let Some(after) = after.filter(|_| settled) else {
            return;
        };
        let client = Client::local(cx);
        let connected = matches!(client.status().read(cx), ConnectionStatus::Connected { .. });
        if !connected || !client.host_store().read(cx).is_loaded() {
            return;
        }

        let since = now.0 - after.as_millis() as i64;
        let active = active_row(&Workspace::global(cx), cx);
        let model = self.saved_model(cx);
        let mut notes = BTreeMap::new();
        let mut inactive = Vec::new();
        for thread in &model.threads {
            if thread.done || thread.id.host != client.host_id() {
                continue;
            }
            let key = thread.id.to_string();
            // Reading or unpinning an old thread doesn't touch `updated_at`, and shouldn't make
            // it go at once.
            let noted = cx.device_settings().kept_threads.get(&key).copied();
            if active == Some(Row::Thread(thread.id)) || model.is_kept(thread) {
                let recent = noted.filter(|noted| now.0 - noted < NOTE_EVERY);
                notes.insert(key, recent.unwrap_or(now.0));
            } else if thread.updated_at.0.max(noted.unwrap_or(i64::MIN)) < since {
                inactive.push(thread.id);
            } else if let Some(noted) = noted {
                notes.insert(key, noted);
            }
        }
        cx.update_device_settings(|settings| settings.kept_threads = notes);
        // A thread and the ones under it go together, or not yet.
        let gone: HashSet<ThreadRef> = inactive.iter().copied().collect();
        let families = model.families();
        let staying: HashSet<ThreadRef> = (families.values())
            .filter(|family| family.members().any(|thread| !gone.contains(&thread.id)))
            .flat_map(|family| family.members().map(|thread| thread.id))
            .collect();
        inactive.retain(|id| !staying.contains(id));
        let toast = |count| {
            let threads = if count == 1 { "thread" } else { "threads" };
            let message = format!("Marked {count} inactive {threads} as done");
            Toast::new(ToastKind::Info, message).duration(Duration::from_secs(10))
        };
        archive(inactive, toast, cx);
    }
}

// Pins and sections still name an archived thread, so undoing puts it back in its place.
fn archive(ids: Vec<ThreadRef>, toast: impl FnOnce(usize) -> Toast + 'static, cx: &App) {
    let remove_worktree = cx.settings().remove_archived_worktrees;
    let tasks: Vec<_> = (ids.into_iter())
        .filter_map(|id| {
            let client = Client::for_host(id.host, cx)?;
            let task = client.archive_thread(id.thread, true, remove_worktree, cx);
            Some((id, task))
        })
        .collect();
    if tasks.is_empty() {
        return;
    }
    cx.spawn(async move |cx| {
        let mut archived = Vec::new();
        for (id, task) in tasks {
            match task.await {
                Ok(_) => archived.push(id),
                Err(err) => tracing::warn!(thread = %id, "couldn't archive the thread: {err}"),
            }
        }
        if archived.is_empty() {
            return;
        }
        cx.update(|cx| {
            toast(archived.len())
                .action("Undo", move |_, cx| unarchive(archived, cx))
                .show(cx)
        });
    })
    .detach();
}

fn unarchive(ids: Vec<ThreadRef>, cx: &App) {
    for id in ids {
        if let Some(client) = Client::for_host(id.host, cx) {
            let task = client.archive_thread(id.thread, false, false, cx);
            warn_on_error(id, "unarchive", task, cx);
        }
    }
}
