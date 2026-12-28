use std::time::Duration;

use ::voice::{Model, SIZE, Voice};
use gpui::{
    AnyElement, App, Context, IntoElement, ParentElement, RenderOnce, SharedString, Styled, Task,
    Window, div, px,
};
use settings::{Microphone, Settings};
use ui::{Button, ButtonVariant, Color, Select, SelectOption, Switch};

use crate::{
    categories::{CONTROL_WIDTH, Item, dependent_row, row_with_reset, setting_row},
    updates::{download_fraction, download_size, progress_bar},
};

// For one that's plugged in or out while the page is open.
const LOOK_EVERY: Duration = Duration::from_secs(2);

pub(crate) fn items() -> Vec<Item> {
    vec![
        Item::new(
            "Microphone button",
            &["voice", "dictate", "dictation", "composer", "hide", "mic"],
            button_row,
        )
        .section("Dictation"),
        Item::new(
            "Speech model",
            &[
                "voice",
                "dictate",
                "dictation",
                "download",
                "speech to text",
                "transcribe",
                "english",
            ],
            model_row,
        )
        .section("Dictation"),
        Item::new(
            "Microphone",
            &["mic", "voice", "dictate", "input", "audio", "headset"],
            |cx| {
                dependent_row(
                    cx.device_settings().dictation,
                    MicrophoneRow.into_any_element(),
                )
            },
        )
        .section("Dictation"),
    ]
}

fn button_row(cx: &App) -> AnyElement {
    let set = |on: bool, cx: &mut App| {
        cx.update_device_settings(|settings| settings.dictation = on);
        cx.refresh_windows();
    };
    let on = cx.device_settings().dictation;
    setting_row(
        "Microphone button",
        "Next to the send button. Click it to dictate, hold it to talk hands-free",
        !on,
        move |cx| set(true, cx),
        Switch::new("settings-dictation")
            .checked(on)
            .on_change(move |on, _, cx| set(on, cx)),
    )
}

fn model_row(cx: &App) -> AnyElement {
    let Some(voice) = Voice::try_global(cx) else {
        return div().into_any_element();
    };
    let voice = voice.read(cx);
    let size = format!("{:.1} GB", SIZE as f64 / 1e9);
    let button =
        |id: &'static str, label: &'static str, act: fn(&mut Voice, &mut Context<Voice>)| {
            Button::new(id).label(label).on_click(move |_, _, cx| {
                Voice::global(cx).update(cx, act);
            })
        };
    let mut bar = None;
    let (description, control): (SharedString, Button) = match voice.model() {
        Model::Missing => (
            format!("Writes what you say, in English. Runs on this device, {size}").into(),
            button("settings-speech-download", "Download", Voice::download),
        ),
        Model::Downloading { received } => {
            bar = Some(download_fraction(received, SIZE));
            (
                format!("Downloading {}", download_size(received, SIZE)).into(),
                button("settings-speech-cancel", "Cancel", Voice::cancel_download),
            )
        }
        Model::Removing => (
            "Removing it".into(),
            button("settings-speech-remove", "Remove", Voice::remove)
                .variant(ButtonVariant::Ghost)
                .disabled(true),
        ),
        Model::Ready => (
            format!("Writes what you say, in English. Runs on this device, {size}").into(),
            button("settings-speech-remove", "Remove", Voice::remove).variant(ButtonVariant::Ghost),
        ),
    };
    let description = match voice.error() {
        Some(error) => (error.to_string().into(), Color::Danger),
        None => (description, Color::Muted),
    };
    div()
        .child(row_with_reset(
            "Speech model".into(),
            description,
            None,
            control,
        ))
        .children(bar.map(|bar| div().pb(px(14.)).child(progress_bar(bar, cx))))
        .into_any_element()
}

// Looks for microphones while it's shown.
struct Looking {
    _task: Task<()>,
}

impl Looking {
    fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            _task: cx.spawn(async move |_, cx| {
                loop {
                    let found = cx.update(|cx| {
                        let voice = Voice::try_global(cx)?;
                        Some(voice.update(cx, |voice, cx| voice.find_microphones(cx)))
                    });
                    let Some(found) = found else {
                        return;
                    };
                    found.await;
                    cx.background_executor().timer(LOOK_EVERY).await;
                }
            }),
        }
    }
}

#[derive(IntoElement)]
struct MicrophoneRow;

impl RenderOnce for MicrophoneRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        window.use_keyed_state("settings-looking-for-microphones", cx, Looking::new);
        let found = Voice::try_global(cx).map(|voice| voice.read(cx).microphones().clone());
        let found = found.unwrap_or_default();
        let chosen = cx.device_settings().microphone.clone();
        let mut options = vec![SelectOption::new(None, "System default")];
        options.extend(
            (found.all.iter()).map(|mic| SelectOption::new(Some(mic.clone()), mic.name.clone())),
        );
        // By ID: the name can change with the system's language.
        let connected = (chosen.as_ref())
            .and_then(|chosen| found.all.iter().find(|mic| mic.id == chosen.id))
            .cloned();
        let description = match (&chosen, &connected, &found.default) {
            (_, _, None) => "No microphone found".into(),
            (None, _, Some(default)) => default.clone(),
            (Some(_), Some(_), _) => "Used for dictation".into(),
            (Some(_), None, Some(default)) => {
                format!("Using {default} until it's back")
            }
        };
        if let (Some(chosen), None) = (&chosen, &connected) {
            let label = format!("{} (not connected)", chosen.name);
            options.push(SelectOption::new(Some(chosen.clone()), label));
        }
        setting_row(
            "Microphone",
            description,
            chosen.is_some(),
            |cx| choose(None, cx),
            div().min_w(CONTROL_WIDTH).child(
                Select::new("settings-microphone", options)
                    .value(Some(connected.or(chosen)))
                    .full_width(true)
                    .on_change(|microphone: &Option<Microphone>, _, cx| {
                        choose(microphone.clone(), cx)
                    }),
            ),
        )
    }
}

fn choose(microphone: Option<Microphone>, cx: &mut App) {
    cx.update_device_settings(|settings| settings.microphone = microphone);
    cx.refresh_windows();
}
