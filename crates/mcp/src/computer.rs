use base64::{Engine, prelude::BASE64_STANDARD};
use computer_use::{Action, Direction, Report, Stop, Window};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    Backend, Origin,
    tools::{Args, Tool, no_arguments},
};

// Listed only while the user has computer use turned on.
pub(crate) const TOOLS: &[Tool] = &[
    Tool {
        name: "list_windows",
        description: "The open windows on this computer, topmost first: each one's ID, app and \
            title. A window without a title belongs to an app you haven't been allowed to use \
            yet. Kune's own windows aren't listed.",
        input_schema: no_arguments,
        read_only: true,
    },
    Tool {
        name: "read_window",
        description: "A window's elements as an outline. Those you can use have a ref, like \
            [e12 click], for `use_window`; a ref keeps working for as long as the element is \
            there. The first time you want an app, the user is asked to let this thread use it. \
            If they decline, don't try to get at it in another way.",
        input_schema: window_schema,
        read_only: true,
    },
    Tool {
        name: "screenshot_window",
        description: "A picture of a window, for what `read_window` can't tell: how it looks, \
            images, apps that show no elements. Asks the user like `read_window` does.",
        input_schema: window_schema,
        read_only: true,
    },
    Tool {
        name: "use_window",
        description: "Clicks, writes and scrolls in apps, in the background: the user keeps their \
            mouse and keyboard. Does the actions in order, stops at the first that fails, and \
            answers with what changed: ~ for changed elements, + for new ones, - for gone ones. \
            Put every step you're already sure of in one call, like all fields of a form, and read \
            the window again only when the answer isn't enough. Before something that can't be \
            undone or that others will see, like sending, buying or deleting, call \
            `request_approval`, unless the user asked for exactly that.",
        input_schema: use_window_schema,
        read_only: false,
    },
];

fn window_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "window": { "type": "integer", "description": "An ID from `list_windows`." },
        },
        "required": ["window"],
        "additionalProperties": false,
    })
}

fn use_window_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "actions": {
                "type": "array",
                "minItems": 1,
                "items": {
                    "type": "object",
                    "properties": {
                        "do": { "type": "string", "enum": ["click", "set_text", "scroll"] },
                        "element": {
                            "type": "string",
                            "description": "A ref from `read_window`, like e12.",
                        },
                        "text": {
                            "type": "string",
                            "description": "For set_text: replaces all of the field's text.",
                        },
                        "direction": {
                            "type": "string",
                            "enum": ["up", "down", "left", "right"],
                            "description": "For scroll, by a page.",
                        },
                    },
                    "required": ["do", "element"],
                    "additionalProperties": false,
                },
            },
        },
        "required": ["actions"],
        "additionalProperties": false,
    })
}

#[derive(Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
enum Step {
    Click { element: String },
    SetText { element: String, text: String },
    Scroll { element: String, direction: Way },
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Way {
    Up,
    Down,
    Left,
    Right,
}

impl From<Step> for Action {
    fn from(step: Step) -> Self {
        match step {
            Step::Click { element } => Self::Click { element },
            Step::SetText { element, text } => Self::SetText { element, text },
            Step::Scroll { element, direction } => Self::Scroll {
                element,
                direction: match direction {
                    Way::Up => Direction::Up,
                    Way::Down => Direction::Down,
                    Way::Left => Direction::Left,
                    Way::Right => Direction::Right,
                },
            },
        }
    }
}

// The content of its result. An answer about an app starts with a line naming it, which the
// timeline's row takes the name from.
pub(crate) async fn call(
    backend: &dyn Backend,
    origin: Origin,
    name: &str,
    args: &Args<'_>,
) -> Result<Vec<Value>, String> {
    Ok(match name {
        "list_windows" => {
            let windows = backend.list_windows(origin).await?;
            let lines: Vec<String> = windows.iter().map(line).collect();
            vec![text(match lines.is_empty() {
                true => "No windows are open.".into(),
                false => lines.join("\n"),
            })]
        }
        "read_window" => {
            let (window, outline) = (backend.read_window(origin, args.required("window")?)).await?;
            vec![text(format!("App: {}\n{outline}", window.app))]
        }
        "screenshot_window" => {
            let (window, shot) =
                (backend.screenshot_window(origin, args.required("window")?)).await?;
            let about = format!(
                "App: {}\n{} x {} pixels",
                window.app, shot.width, shot.height
            );
            let data = BASE64_STANDARD.encode(shot.png);
            vec![
                text(about),
                json!({ "type": "image", "data": data, "mimeType": "image/png" }),
            ]
        }
        "use_window" => {
            let steps: Vec<Step> = args.required("actions")?;
            if steps.is_empty() {
                return Err("invalid argument actions: there are none".into());
            }
            let count = steps.len();
            let actions = steps.into_iter().map(Action::from).collect();
            let report = backend.use_window(origin, actions).await?;
            let told = told(count, &report);
            if report.done == 0 {
                return Err(told);
            }
            vec![text(told)]
        }
        other => return Err(format!("unknown tool: {other}")),
    })
}

fn text(text: String) -> Value {
    json!({ "type": "text", "text": text })
}

fn line(window: &Window) -> String {
    let mut line = format!("{} {}", window.id, window.app);
    if !window.title.is_empty() {
        line.push_str(&format!(" {:?}", window.title));
    }
    for (on, state) in [
        (window.focused, " focused"),
        (window.minimized, " minimized"),
    ] {
        line.push_str(if on { state } else { "" });
    }
    line
}

fn told(count: usize, report: &Report) -> String {
    let done = report.done;
    let mut text = match report.apps.is_empty() {
        true => String::new(),
        false => format!("App: {}\n", report.apps.join(", ")),
    };
    match &report.stopped {
        None => text.push_str("Done."),
        Some(Stop::Failed(error)) => text.push_str(&format!(
            "Did {done} of {count}. Action {} failed: {error}.",
            done + 1
        )),
        Some(Stop::Busy) => text.push_str(&format!(
            "Did {done} of {count}. The app is still busy with the last one: don't repeat it, \
             look at what it opened."
        )),
    }
    let mut changes: Vec<String> = report.changes.lines().map(str::to_owned).collect();
    changes
        .extend((report.new_windows.iter()).map(|window| format!("New window {}", line(window))));
    if !changes.is_empty() {
        text.push_str(" What changed:\n");
        text.push_str(&changes.join("\n"));
    } else if done > 0 {
        text.push_str(" Nothing changed that shows.");
    }
    text
}
