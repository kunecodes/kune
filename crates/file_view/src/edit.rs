use std::sync::Arc;

use client::ClientError;
use gpui::{
    AnyElement, App, Context, IntoElement, ParentElement, SharedString, Styled, Window, div, px,
};
use gpui_base::input::Rope;
use protocol::ErrorCode;
use theme::ActiveTheme;
use ui::{Button, ButtonSize, ButtonVariant, Text, TextSize};

use crate::{
    FileView, FileViewEvent,
    change::merge,
    endings::{restore, to_lf},
    indent,
    unsaved::{Kept, Unsaved},
    view::{Content, language},
};

// The file as it was last read or written, which the edits are to.
pub(crate) struct OnDisk {
    // With its line endings.
    raw: String,
    text: Arc<str>,
    // `None` if it can't be written.
    version: Option<String>,
}

impl OnDisk {
    pub fn new(raw: String, version: Option<String>) -> Self {
        Self {
            text: to_lf(&raw).into(),
            raw,
            version,
        }
    }
}

pub(crate) enum Trouble {
    // It changed on the disk in lines that were edited here too.
    Clash(OnDisk),
    // Deleted, with edits that aren't saved.
    Gone,
    Failed(SharedString),
}

impl FileView {
    pub fn is_unsaved(&self) -> bool {
        self.unsaved
    }

    pub fn is_saving(&self) -> bool {
        self.saving.is_some() || self.save_once_loaded
    }

    pub(crate) fn text(&self, cx: &App) -> String {
        let text = self.editor.read(cx).text().to_string();
        // Pasted text can have others, on Windows.
        to_lf(&text).into_owned()
    }

    // From before a restart, or from before its tab was closed with the app.
    pub(crate) fn restore_unsaved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let unsaved = Unsaved::global(cx);
        let Some(Kept { text, base }) = unsaved.read(cx).get(&self.key).cloned() else {
            return;
        };
        self.on_disk = Some(OnDisk {
            raw: base.to_string(),
            text: base,
            version: None,
        });
        self.show_first(&text.to_string(), window, cx);
        self.editor
            .update(cx, |editor, cx| editor.set_readonly(false, cx));
        self.content = Content::Text;
        self.edited(cx);
    }

    fn show_first(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let tab = indent::of(text, language(&self.key.path));
        self.editor.update(cx, |editor, cx| {
            editor.set_tab_size(tab, cx);
            editor.set_value(text.to_owned(), window, cx);
        });
    }

    // Edits that aren't saved stay, with what's new on the disk around them.
    pub(crate) fn disk_changed(
        &mut self,
        new: OnDisk,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match &self.on_disk {
            None => self.show_first(&new.text, window, cx),
            Some(base) => {
                let mine = self.text(cx);
                let shown = if mine == *base.text {
                    new.text.to_string()
                } else if *new.text == *base.text || *new.text == *mine {
                    mine
                } else {
                    match merge(&base.text, &mine, &new.text, false) {
                        Some(merged) => merged,
                        None => {
                            self.trouble = Some(Trouble::Clash(new));
                            cx.notify();
                            return;
                        }
                    }
                };
                self.set_text(&shown, window, cx);
            }
        }
        self.now_on_disk(new, cx);
    }

    fn now_on_disk(&mut self, new: OnDisk, cx: &mut Context<Self>) {
        let locked = new.version.is_none();
        self.on_disk = Some(new);
        self.trouble = None;
        self.edited(cx);
        // That also forgets what could be undone.
        let readonly = locked && !self.unsaved;
        self.editor
            .update(cx, |editor, cx| editor.set_readonly(readonly, cx));
    }

    // After any change to the text or to what it's compared with.
    pub(crate) fn edited(&mut self, cx: &mut Context<Self>) {
        let Some(disk) = &self.on_disk else {
            return;
        };
        let text = self.editor.read(cx).text().clone();
        let gone = matches!(self.trouble, Some(Trouble::Gone));
        self.unsaved = gone || !is_same(&text, &disk.text);
        if !self.unsaved {
            self.trouble = None;
        }
        let kept = self.unsaved.then(|| Kept {
            text,
            base: disk.text.clone(),
        });
        let key = self.key.clone();
        Unsaved::global(cx).update(cx, |unsaved, cx| unsaved.set(&key, kept, cx));
        self.marks.update(cx, |marks, cx| marks.text_changed(cx));
        self.preview_behind = true;
        if self.previewing {
            self.update_preview(cx);
        }
        cx.notify();
    }

    pub(crate) fn update_preview(&mut self, cx: &mut Context<Self>) {
        if let Some(preview) = self.preview.clone().filter(|_| self.preview_behind) {
            let text = self.text(cx);
            preview.update(cx, |preview, cx| preview.set_text(text, cx));
        }
        self.preview_behind = false;
    }

    // Ends in `FileViewEvent::Saved` or `SaveFailed`.
    pub fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Typing's last event may still be on its way.
        self.edited(cx);
        let Some(disk) = self.on_disk.as_ref().filter(|_| self.unsaved) else {
            return cx.emit(FileViewEvent::Saved);
        };
        if self.saving.is_some() {
            self.save_again = true;
            return;
        }
        let gone = matches!(self.trouble, Some(Trouble::Gone));
        if matches!(self.trouble, Some(Trouble::Clash(_))) {
            return cx.emit(FileViewEvent::SaveFailed);
        }
        if !gone && disk.version.is_none() {
            // Restored, and what's there now isn't known yet.
            if self.loading.is_some() {
                self.save_once_loaded = true;
                return;
            }
            return self.save_failed("this file is read-only".into(), cx);
        }
        if !gone {
            self.trouble = None;
        }
        // It could have been read before what's written now.
        if self.loading.take().is_some() {
            self.stale = true;
        }
        let text = self.text(cx);
        let raw = restore(&disk.raw, &text);
        let version = disk.version.clone().filter(|_| !gone);
        let path = self.key.path.clone();
        let write = (self.client).write_file(self.key.root, path, raw.clone(), version, cx);
        self.saving = Some(cx.spawn_in(window, async move |this, cx| {
            let result = write.await;
            this.update_in(cx, |this, window, cx| {
                this.written((raw, text), result, window, cx)
            })
            .ok();
        }));
        cx.notify();
    }

    fn written(
        &mut self,
        (raw, text): (String, String),
        result: Result<Option<String>, ClientError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // This drops the task this runs in, so nothing may wait from here on.
        self.saving = None;
        let again = std::mem::take(&mut self.save_again);
        match result {
            Ok(Some(version)) => {
                let disk = OnDisk {
                    raw,
                    text: text.into(),
                    version: Some(version),
                };
                self.now_on_disk(disk, cx);
                if self.stale {
                    self.load(window, cx);
                }
                match again {
                    true => self.save(window, cx),
                    false => cx.emit(FileViewEvent::Saved),
                }
            }
            // Someone else's change comes in first.
            Ok(None) => {
                self.save_once_loaded = true;
                self.load(window, cx);
            }
            Err(ClientError::Command(error)) if error.code == ErrorCode::NotFound => {
                self.trouble = Some(Trouble::Gone);
                self.edited(cx);
                cx.emit(FileViewEvent::SaveFailed);
            }
            Err(error) => {
                let why = match error {
                    ClientError::Command(error) => error.message.into(),
                    ClientError::Disconnected => "not connected to this device".into(),
                    error => error.to_string().into(),
                };
                self.save_failed(why, cx);
                if self.stale {
                    self.load(window, cx);
                }
            }
        }
    }

    // `why` as it goes on after a colon.
    pub(crate) fn save_failed(&mut self, why: SharedString, cx: &mut Context<Self>) {
        self.trouble = Some(Trouble::Failed(why));
        cx.emit(FileViewEvent::SaveFailed);
        cx.notify();
    }

    pub(crate) fn save_after_load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match (std::mem::take(&mut self.save_once_loaded), &self.trouble) {
            (true, None) => self.save(window, cx),
            (true, Some(_)) => cx.emit(FileViewEvent::SaveFailed),
            (false, _) => {}
        }
    }

    // Mine only where both changed the same lines.
    pub(crate) fn keep_mine(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mine = self.text(cx);
        let Some((base, theirs)) = self.end_clash() else {
            return;
        };
        if let Some(merged) = merge(&base.text, &mine, &theirs.text, true) {
            self.set_text(&merged, window, cx);
        }
        self.now_on_disk(theirs, cx);
        self.save(window, cx);
    }

    // Undoing it brings the edits back.
    pub(crate) fn take_theirs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, theirs)) = self.end_clash() else {
            return;
        };
        self.set_text(&theirs.text, window, cx);
        self.now_on_disk(theirs, cx);
    }

    fn end_clash(&mut self) -> Option<(OnDisk, OnDisk)> {
        match self.trouble.take()? {
            Trouble::Clash(theirs) => Some((self.on_disk.take()?, theirs)),
            other => {
                self.trouble = Some(other);
                None
            }
        }
    }

    pub(crate) fn trouble_bar(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let button = |id: &'static str, label: &'static str| {
            Button::new(id).label(label).size(ButtonSize::XSmall)
        };
        let retry = |label| {
            button("file-save-again", label)
                .on_click(cx.listener(|this, _, window, cx| this.save(window, cx)))
        };
        let (text, buttons): (SharedString, _) = match self.trouble.as_ref()? {
            Trouble::Clash(_) => (
                "This file also changed on disk, in the lines you edited".into(),
                vec![
                    button("file-take-theirs", "Use theirs")
                        .variant(ButtonVariant::Ghost)
                        .on_click(cx.listener(|this, _, window, cx| this.take_theirs(window, cx))),
                    button("file-keep-mine", "Keep mine")
                        .on_click(cx.listener(|this, _, window, cx| this.keep_mine(window, cx))),
                ],
            ),
            Trouble::Gone => (
                "This file was deleted, but your changes are still here".into(),
                vec![retry("Save")],
            ),
            Trouble::Failed(why) => (
                format!("Couldn't save: {why}").into(),
                vec![retry("Try again")],
            ),
        };
        let colors = &cx.theme().colors;
        let bar = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(4.))
            .pl(px(12.))
            .pr(px(6.))
            .py(px(6.))
            .border_y_1()
            .border_color(colors.border)
            .bg(colors.warning.opacity(0.1))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Text::new(text).size(TextSize::Small)),
            )
            .children(buttons);
        Some(bar.into_any_element())
    }
}

fn is_same(text: &Rope, disk: &str) -> bool {
    *text == *disk
        || (text.chunks().any(|chunk| chunk.contains('\r')) && to_lf(&text.to_string()) == disk)
}
