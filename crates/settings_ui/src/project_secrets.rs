use client::{Client, ClientError, ProjectRef};
use gpui::{
    App, AppContext, Context, Entity, Focusable, IntoElement, ParentElement, RenderOnce,
    SharedString, Styled, Subscription, Task, Window, div, prelude::FluentBuilder, px,
};
use protocol::{Project, Secret, secret_name};
use ui::{Button, ButtonVariant, Color, TextInput, TextInputEvent};

use crate::{
    categories::{CONTROL_WIDTH, Item, row_with_reset},
    projects::{element_id, failure, offline, record},
};

// On a project's page: a row to add one, then one for each it has.
pub(crate) fn items(id: ProjectRef, cx: &App) -> Vec<Item> {
    let add = Item::build("Add a secret", Vec::new(), move |_| {
        AddRow { id }.into_any_element()
    });
    let names = record(id, cx).map(|project| project.secrets);
    let secrets = (names.unwrap_or_default().into_iter()).map(|name| {
        Item::build(name.clone(), Vec::new(), move |_| {
            let name = name.clone();
            SecretRow { id, name }.into_any_element()
        })
    });
    (std::iter::once(add).chain(secrets))
        .map(|item| item.section("Secrets"))
        .collect()
}

fn save(
    id: ProjectRef,
    name: String,
    value: String,
    replace: bool,
    cx: &App,
) -> Task<Result<Project, ClientError>> {
    match Client::for_host(id.host, cx) {
        Some(client) => client.save_secret(id.project, name, Secret(value), replace, cx),
        None => Task::ready(Err(ClientError::Disconnected)),
    }
}

fn input(
    placeholder: &'static str,
    masked: bool,
    window: &mut Window,
    cx: &mut App,
) -> Entity<TextInput> {
    cx.new(|cx| {
        TextInput::new(window, cx)
            .placeholder(placeholder)
            .masked(masked)
    })
}

// Trimmed: a pasted value often brings its line break along.
fn typed(input: &Entity<TextInput>, cx: &App) -> Option<String> {
    let text = input.read(cx).value().trim();
    (!text.is_empty()).then(|| text.to_owned())
}

struct AddForm {
    id: ProjectRef,
    name: Entity<TextInput>,
    value: Entity<TextInput>,
    saving: bool,
    error: Option<SharedString>,
    _events: [Subscription; 2],
}

impl AddForm {
    fn new(id: ProjectRef, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = input("Name", false, window, cx);
        let value = input("Value", true, window, cx);
        let _events = [&name, &value].map(|input| {
            cx.subscribe_in(
                input,
                window,
                |this, _, event: &TextInputEvent, window, cx| match event {
                    TextInputEvent::Submitted => this.save(window, cx),
                    TextInputEvent::Changed => {
                        this.error = None;
                        cx.notify();
                    }
                    _ => {}
                },
            )
        });
        Self {
            id,
            name,
            value,
            saving: false,
            error: None,
            _events,
        }
    }

    fn filled(&self, cx: &App) -> Option<(String, String)> {
        let name = secret_name(self.name.read(cx).value())?;
        Some((name, typed(&self.value, cx)?))
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((name, value)) = self.filled(cx).filter(|_| !self.saving) else {
            return;
        };
        self.saving = true;
        self.error = None;
        // One that's there already is changed on its own row.
        let saved = save(self.id, name, value, false, cx);
        cx.spawn_in(window, async move |this, cx| {
            let result = saved.await;
            this.update_in(cx, |this, window, cx| {
                this.saving = false;
                match result {
                    Ok(_) => {
                        for input in [&this.name, &this.value] {
                            input.update(cx, |input, cx| input.set_text("", cx));
                        }
                        window.focus(&this.name.focus_handle(cx), cx);
                    }
                    Err(error) => this.error = Some(failure(error)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
}

#[derive(IntoElement)]
struct AddRow {
    id: ProjectRef,
}

impl RenderOnce for AddRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = self.id;
        let form = window.use_keyed_state(element_id("secret-add", id), cx, |window, cx| {
            AddForm::new(id, window, cx)
        });
        let offline = offline(id, cx);
        let AddForm {
            name,
            value,
            saving,
            error,
            ..
        } = form.read(cx);
        let description = match error {
            _ if offline => ("Its device is offline".into(), Color::Muted),
            Some(error) => (error.clone(), Color::Danger),
            None => (
                "Mention one with @ in a chat and the agent gets a private file with its value"
                    .into(),
                Color::Muted,
            ),
        };
        let control = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(div().w(px(140.)).child(name.clone()))
            .child(div().w(px(140.)).child(value.clone()))
            .child(
                Button::new(element_id("secret-add-save", id))
                    .label("Add")
                    .loading(*saving)
                    .disabled(offline || form.read(cx).filled(cx).is_none())
                    .on_click({
                        let form = form.clone();
                        move |_, window, cx| form.update(cx, |form, cx| form.save(window, cx))
                    }),
            );
        row_with_reset("Add a secret".into(), description, None, control)
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Step {
    #[default]
    Idle,
    Changing,
    Removing,
}

struct SecretEdit {
    id: ProjectRef,
    name: String,
    value: Entity<TextInput>,
    step: Step,
    running: bool,
    // The new value was just saved, which nothing else shows.
    changed: bool,
    error: Option<SharedString>,
    _events: Subscription,
}

impl SecretEdit {
    fn new(id: ProjectRef, name: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let value = input("New value", true, window, cx);
        let _events = cx.subscribe(&value, |this, _, event: &TextInputEvent, cx| match event {
            TextInputEvent::Submitted => this.change(cx),
            TextInputEvent::Changed => cx.notify(),
            _ => {}
        });
        Self {
            id,
            name,
            value,
            step: Step::Idle,
            running: false,
            changed: false,
            error: None,
            _events,
        }
    }

    fn go(&mut self, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        self.step = step;
        self.changed = false;
        self.error = None;
        self.value.update(cx, |input, cx| input.set_text("", cx));
        if step == Step::Changing {
            window.focus(&self.value.focus_handle(cx), cx);
        }
        cx.notify();
    }

    fn change(&mut self, cx: &mut Context<Self>) {
        if self.step != Step::Changing {
            return;
        }
        if let Some(value) = typed(&self.value, cx) {
            let saved = save(self.id, self.name.clone(), value, true, cx);
            self.run(saved, cx);
        }
    }

    fn remove(&mut self, cx: &mut Context<Self>) {
        let removed = match Client::for_host(self.id.host, cx) {
            Some(client) => client.remove_secret(self.id.project, self.name.clone(), cx),
            None => Task::ready(Err(ClientError::Disconnected)),
        };
        self.run(removed, cx);
    }

    fn run(&mut self, request: Task<Result<Project, ClientError>>, cx: &mut Context<Self>) {
        if self.running {
            return;
        }
        self.running = true;
        self.error = None;
        cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |this, cx| {
                this.running = false;
                match result {
                    Ok(_) => {
                        this.changed = this.step == Step::Changing;
                        this.step = Step::Idle;
                        this.value.update(cx, |input, cx| input.set_text("", cx));
                    }
                    Err(error) => this.error = Some(failure(error)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
}

#[derive(IntoElement)]
struct SecretRow {
    id: ProjectRef,
    name: String,
}

impl RenderOnce for SecretRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self { id, name } = self;
        let key = |what: &str| element_id(&format!("secret-{what}-{name}"), id);
        let edit = window.use_keyed_state(key("edit"), cx, |window, cx| {
            SecretEdit::new(id, name.clone(), window, cx)
        });
        let offline = offline(id, cx);
        let SecretEdit {
            value,
            step,
            running,
            changed,
            error,
            ..
        } = edit.read(cx);
        let (step, running) = (*step, *running);
        let empty = typed(value, cx).is_none();
        let description: (SharedString, Color) = match error {
            _ if offline => ("Its device is offline".into(), Color::Muted),
            Some(error) => (error.clone(), Color::Danger),
            None => {
                let note = match step {
                    Step::Removing => "Chats that mention it lose its value",
                    _ if *changed => "Value changed",
                    _ => "",
                };
                (note.into(), Color::Muted)
            }
        };
        let label = match step {
            Step::Removing => format!("Remove {name}?"),
            _ => name.clone(),
        };
        let go = |step: Step| {
            let edit = edit.clone();
            move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut App| {
                edit.update(cx, |edit, cx| edit.go(step, window, cx))
            }
        };
        let cancel = Button::new(key("cancel"))
            .label("Cancel")
            .variant(ButtonVariant::Ghost)
            .disabled(running)
            .on_click(go(Step::Idle));
        let control = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .map(|this| match step {
                Step::Idle => this
                    .child(
                        Button::new(key("change"))
                            .label("Change value")
                            .variant(ButtonVariant::Ghost)
                            .disabled(offline)
                            .on_click(go(Step::Changing)),
                    )
                    .child(
                        Button::new(key("remove"))
                            .label("Remove")
                            .variant(ButtonVariant::Ghost)
                            .disabled(offline)
                            .on_click(go(Step::Removing)),
                    ),
                Step::Changing => this
                    .child(div().w(CONTROL_WIDTH).child(value.clone()))
                    .child(cancel)
                    .child(
                        Button::new(key("save"))
                            .label("Save")
                            .loading(running)
                            .disabled(offline || empty)
                            .on_click({
                                let edit = edit.clone();
                                move |_, _, cx| edit.update(cx, |edit, cx| edit.change(cx))
                            }),
                    ),
                Step::Removing => this.child(cancel).child(
                    Button::new(key("confirm"))
                        .label("Remove")
                        .variant(ButtonVariant::Destructive)
                        .loading(running)
                        .disabled(offline)
                        .on_click({
                            let edit = edit.clone();
                            move |_, _, cx| edit.update(cx, |edit, cx| edit.remove(cx))
                        }),
                ),
            });
        row_with_reset(label.into(), description, None, control)
    }
}
