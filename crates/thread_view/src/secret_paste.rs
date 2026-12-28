use std::ops::Range;

use client::{Client, ClientError};
use gpui::{
    App, AppContext, Context, Div, Entity, Focusable, InteractiveElement, IntoElement,
    ParentElement, SharedString, Styled, Subscription, Window, div, prelude::FluentBuilder, px,
};
use protocol::{ProjectId, Secret, secret_name};
use theme::ActiveTheme;
use ui::{
    Button, ButtonVariant, Color, InputSize, MONOSPACE, Modal, Paste, Text, TextInput,
    TextInputEvent, TextSize,
};

use crate::{
    ThreadView,
    secret::{SECRET_ICON, replaces_note, save_error},
    secret_scan::{Found, scan},
};

// A paste with keys or passwords in it, held back until it's clear what to do with them.
pub(crate) struct SecretPaste {
    client: Client,
    project_id: ProjectId,
    text: String,
    rows: Vec<Row>,
    saving: bool,
    error: Option<SharedString>,
}

struct Row {
    value: String,
    preview: SharedString,
    ranges: Vec<Range<usize>>,
    name: Entity<TextInput>,
    _typing: Subscription,
}

impl SecretPaste {
    // `None` when there's nothing to ask about.
    pub fn new(
        client: Client,
        project_id: ProjectId,
        text: &str,
        window: &mut Window,
        cx: &mut Context<ThreadView>,
    ) -> Option<Self> {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let found = scan(&text);
        if found.is_empty() {
            return None;
        }
        let rows = (found.into_iter())
            .map(|found| Row::new(found, window, cx))
            .collect();
        Some(Self {
            client,
            project_id,
            text,
            rows,
            saving: false,
            error: None,
        })
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        let input = self.rows[0].name.clone();
        window.focus(&input.focus_handle(cx), cx);
        input.update(cx, |input, cx| input.select_all_text(cx));
    }

    // `None` while one has no name or shares it.
    fn names(&self, cx: &App) -> Option<Vec<String>> {
        let names: Vec<String> = (self.rows.iter())
            .map(|row| secret_name(row.name.read(cx).value()))
            .collect::<Option<_>>()?;
        let shared = (names.iter().enumerate()).any(|(ix, name)| names[..ix].contains(name));
        (!shared).then_some(names)
    }

    // The text around the secrets, and their names in place of them.
    fn pieces<'a>(&'a self, names: &'a [String]) -> Vec<Piece<'a>> {
        let mut spots: Vec<(&Range<usize>, &str)> = (self.rows.iter().zip(names))
            .flat_map(|(row, name)| row.ranges.iter().map(move |range| (range, name.as_str())))
            .collect();
        spots.sort_by_key(|(range, _)| range.start);
        let mut pieces = Vec::new();
        let mut at = 0;
        let mut after_name = false;
        let push = |text: &'a str, after_name: bool, pieces: &mut Vec<Piece<'a>>| {
            // A mention brings a space along.
            let text = match after_name {
                true => text.strip_prefix(' ').unwrap_or(text),
                false => text,
            };
            if !text.is_empty() {
                pieces.push(Piece::Text(text));
            }
        };
        for (range, name) in spots {
            push(&self.text[at..range.start], after_name, &mut pieces);
            pieces.push(Piece::Secret(name));
            at = range.end;
            after_name = true;
        }
        push(self.text[at..].trim_end(), after_name, &mut pieces);
        pieces
    }

    fn content(&self, cx: &App) -> Div {
        let store = self.client.host_store().read(cx);
        let saved = store
            .project(self.project_id)
            .map(|project| project.secrets.as_slice())
            .unwrap_or_default();
        let names: Vec<_> = (self.rows.iter())
            .map(|row| secret_name(row.name.read(cx).value()))
            .collect();
        let border = cx.theme().colors.border;
        let rows = self.rows.iter().enumerate().map(|(ix, row)| {
            let name = names[ix].as_ref();
            let note = match name {
                None => Some("Give it a name".to_owned()),
                Some(name) if names[..ix].contains(&names[ix]) => {
                    Some(format!("Another one is called {name}"))
                }
                Some(name) => replaces_note(saved, name),
            };
            let mut found = div()
                .flex_1()
                .min_w_0()
                .child(
                    Text::new(row.preview.clone())
                        .size(TextSize::Small)
                        .monospace(true)
                        .color(Color::Muted)
                        .truncate(true),
                )
                .children(note.map(|note| {
                    Text::new(note)
                        .size(TextSize::XSmall)
                        .color(Color::Muted)
                        .truncate(true)
                }));
            found.style().flex_grow = Some(1.3);
            div()
                .min_h(px(40.))
                .px(px(12.))
                .py(px(4.))
                .flex()
                .items_center()
                .gap(px(12.))
                .when(ix > 0, |this| this.border_t_1().border_color(border))
                .child(found)
                .child(
                    div()
                        .debug_selector(move || format!("secret-paste-name-{ix}"))
                        .flex_1()
                        .min_w_0()
                        .font_family(MONOSPACE)
                        .child(row.name.clone()),
                )
        });
        let rows = div()
            .flex()
            .flex_col()
            .rounded(px(8.))
            .border_1()
            .border_color(border)
            .children(rows);
        div()
            .debug_selector(|| "secret-paste".into())
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(rows)
            .children(
                (self.error.clone())
                    .map(|error| Text::new(error).size(TextSize::Small).color(Color::Danger)),
            )
    }
}

#[derive(Debug, PartialEq)]
enum Piece<'a> {
    Text(&'a str),
    Secret(&'a str),
}

impl Row {
    fn new(found: Found, window: &mut Window, cx: &mut Context<ThreadView>) -> Self {
        let name = cx.new(|cx| {
            TextInput::new(window, cx)
                .size(InputSize::Small)
                .bordered(false)
                .filled(false)
                .padding_x(px(0.))
                .placeholder("Name")
                .text(found.name)
        });
        let _typing = cx.subscribe_in(&name, window, |this, _, event, window, cx| match event {
            TextInputEvent::Changed => cx.notify(),
            TextInputEvent::Submitted => this.save_pasted(window, cx),
            _ => {}
        });
        Self {
            preview: preview(&found.value).into(),
            value: found.value,
            ranges: found.ranges,
            name,
            _typing,
        }
    }
}

// Enough of it to tell which one it is.
fn preview(value: &str) -> String {
    if value.contains('\n') {
        return "Private key".into();
    }
    let shown = if value.len() < 24 { 0 } else { 8 };
    let start: String = value.chars().take(shown).collect();
    format!("{start}••••••••")
}

impl ThreadView {
    // Before the composer takes the paste.
    pub(crate) fn catch_secrets(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project_id) = self.files(cx).map(|(root, _)| root.project_id) else {
            return;
        };
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return;
        };
        let client = self.client().clone();
        let Some(paste) = SecretPaste::new(client, project_id, &text, window, cx) else {
            return;
        };
        cx.stop_propagation();
        self.secret_paste = Some(paste);
        self.secret_paste_open = true;
        // The modal takes the focus as it opens.
        cx.on_next_frame(window, |this, window, cx| {
            if let Some(paste) = this
                .secret_paste
                .as_ref()
                .filter(|_| this.secret_paste_open)
            {
                paste.focus(window, cx);
            }
        });
        cx.notify();
    }

    // What it shows stays while it fades out, but the values go at once.
    fn close_paste(&mut self, cx: &mut Context<Self>) {
        self.secret_paste_open = false;
        if let Some(paste) = &mut self.secret_paste {
            paste.saving = false;
            paste.text.clear();
            for row in &mut paste.rows {
                row.value.clear();
                row.ranges.clear();
            }
        }
        cx.notify();
    }

    fn paste_anyway(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(paste) = self
            .secret_paste
            .as_ref()
            .filter(|_| self.secret_paste_open)
        {
            self.composer.update(cx, |input, cx| {
                input.insert_text(&paste.text, window, cx);
            });
        }
        self.close_paste(cx);
    }

    fn save_pasted(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.secret_paste_open;
        let Some(paste) = (self.secret_paste.as_mut()).filter(|paste| open && !paste.saving) else {
            return;
        };
        let Some(names) = paste.names(cx) else {
            return;
        };
        paste.saving = true;
        paste.error = None;
        let (client, project_id) = (paste.client.clone(), paste.project_id);
        let secrets: Vec<(String, Secret)> = (names.iter().cloned())
            .zip(paste.rows.iter().map(|row| Secret(row.value.clone())))
            .collect();
        cx.spawn_in(window, async move |this, cx| {
            let mut result: Result<(), ClientError> = Ok(());
            for (name, secret) in secrets {
                // A name that's taken says so in the modal.
                let save =
                    cx.update(|_, cx| client.save_secret(project_id, name, secret, true, cx));
                let Ok(save) = save else {
                    return;
                };
                if let Err(error) = save.await {
                    result = Err(error);
                    break;
                }
            }
            this.update_in(cx, |this, window, cx| {
                this.pasted_saved(names, result, window, cx)
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn pasted_saved(
        &mut self,
        names: Vec<String>,
        result: Result<(), ClientError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let composer = self.composer.clone();
        let Some(paste) = self.secret_paste.as_mut().filter(|paste| paste.saving) else {
            return;
        };
        if let Err(error) = result {
            tracing::warn!("couldn't save a pasted secret: {error}");
            paste.saving = false;
            paste.error = Some(save_error(&error));
            return cx.notify();
        }
        composer.update(cx, |input, cx| {
            for piece in paste.pieces(&names) {
                match piece {
                    Piece::Text(text) => input.insert_text(text, window, cx),
                    Piece::Secret(name) => {
                        input.insert_pill(&format!("@{name}"), name, SECRET_ICON, window, cx)
                    }
                }
            }
        });
        self.close_paste(cx);
    }

    pub(crate) fn paste_dialog(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let paste = self.secret_paste.as_ref();
        let several = paste.is_some_and(|paste| paste.rows.len() > 1);
        let saving = paste.is_some_and(|paste| paste.saving);
        let ready = paste.is_some_and(|paste| paste.names(cx).is_some());
        let this = cx.entity().downgrade();
        Modal::new("secret-paste-dialog")
            .open(self.secret_paste_open)
            .title(match several {
                true => "Save these as secrets?",
                false => "Save this as a secret?",
            })
            .description(
                "It’s kept with the project. The chat gets a mention of it, and the agent a \
                 private file with the value",
            )
            .when_some(paste, |modal, paste| modal.content(paste.content(cx)))
            .footer(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(
                        Button::new("secret-paste-text")
                            .label("Paste as text")
                            .disabled(saving)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.paste_anyway(window, cx)),
                            ),
                    )
                    .child(
                        Button::new("secret-paste-save")
                            .label("Save")
                            .variant(ButtonVariant::Accent)
                            .loading(saving)
                            .disabled(!ready)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.save_pasted(window, cx)),
                            ),
                    ),
            )
            .on_dismiss(move |_, cx| {
                this.update(cx, |this, cx| this.close_paste(cx)).ok();
            })
    }
}
