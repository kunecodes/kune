use base64::{Engine, prelude::BASE64_STANDARD};
use computer_use::{
    Action, Direction, How, Keys, Open, Opened, Place, Report, Screenshot, Spot, Stop, Tap, Target,
    Window,
};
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
            title. Kune's own windows aren't listed, nor those of apps the user keeps you out of. The first \
            time you use any of these tools, the user may be asked to let this thread use their \
            apps. If they decline, don't try to get at them in another way.",
        input_schema: no_arguments,
        read_only: true,
    },
    Tool {
        name: "open_app",
        description: "Opens an installed app behind the user's windows and answers with its \
            windows. If it has some open already, it only tells you those, and if they're all \
            minimized, it restores one. Terminals can't be opened.",
        input_schema: open_app_schema,
        read_only: false,
    },
    Tool {
        name: "read_window",
        description: "A window's elements as an outline. Those you can use have a ref, like \
            [e12 click], for `use_window`; a ref keeps working for as long as the element is \
            there.",
        input_schema: window_schema,
        read_only: true,
    },
    Tool {
        name: "screenshot_window",
        description: "A picture of a window with its open menus, for what `read_window` can't \
            tell: how it looks, images, apps that show no elements. `use_window` can click at \
            positions in it.",
        input_schema: window_schema,
        read_only: true,
    },
    Tool {
        name: "use_window",
        description: "Clicks, drags, writes and scrolls in apps, in the background: the user keeps their \
            mouse and keyboard. Only `type` and `press` can't: they bring the app to the front for \
            a moment, once the user pauses. So use `set_text` \
            and `click` where they do, and keys for the rest: shortcuts, enter, editors, adding \
            to a text. Prefer elements. Where there are none, as in games, drawings and some \
            editors, give a position in your latest picture of the window; the answer then has a \
            new one. Does the actions in order, stops at the first that fails, and \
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

fn open_app_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "app": {
                "type": "string",
                "description": "Its name in the start menu, or part of it, like Spotify.",
            },
            "window": {
                "type": "integer",
                "description": "Instead of app: the ID of a minimized window to restore.",
            },
        },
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
                        "do": {
                            "type": "string",
                            "enum": [
                                "click", "double_click", "right_click", "drag", "scroll",
                                "set_text", "type", "press",
                            ],
                        },
                        "element": {
                            "type": "string",
                            "description": "A ref from `read_window`, like e12.",
                        },
                        "window": {
                            "type": "integer",
                            "description": "Instead of an element. With x and y, for the clicks \
                                and scroll: that position. For type and press: whatever has the \
                                focus in this window, or in its open dialog.",
                        },
                        "x": {
                            "type": "integer",
                            "description": "In pixels of your latest picture of the window, from \
                                its left.",
                        },
                        "y": { "type": "integer", "description": "The same, from its top." },
                        "to_x": {
                            "type": "integer",
                            "description": "For drag, which goes straight from x and y to here.",
                        },
                        "to_y": { "type": "integer" },
                        "points": {
                            "type": "array",
                            "items": {
                                "type": "array",
                                "items": { "type": "integer" },
                                "minItems": 2,
                                "maxItems": 2,
                            },
                            "description": "For drag, instead of x, y, to_x and to_y: the \
                                [x, y] of each point to go through without letting go, to draw \
                                freely. It goes through them in a smooth curve, so a few are \
                                enough: 8 make a circle, with the first again at the end to close \
                                it. Turns of over 50 degrees stay sharp.",
                        },
                        "text": {
                            "type": "string",
                            "description": "For set_text: replaces all of the field's text. For type: goes in at \
                                the caret, and line breaks press enter, which sends in many chats.",
                        },
                        "direction": {
                            "type": "string",
                            "enum": ["up", "down", "left", "right"],
                            "description": "For scroll, by a page.",
                        },
                        "keys": {
                            "type": "string",
                            "description": "For press: one shortcut or several with spaces \
                                between, like ctrl+s or \"ctrl+end enter\". Not those for the \
                                whole computer, like win or alt+tab.",
                        },
                    },
                    "required": ["do"],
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
    Click {
        #[serde(flatten)]
        on: Where,
    },
    DoubleClick {
        #[serde(flatten)]
        on: Where,
    },
    RightClick {
        #[serde(flatten)]
        on: Where,
    },
    Drag {
        window: u32,
        x: Option<u32>,
        y: Option<u32>,
        to_x: Option<u32>,
        to_y: Option<u32>,
        points: Option<Vec<(u32, u32)>>,
    },
    SetText {
        element: String,
        text: String,
    },
    Scroll {
        #[serde(flatten)]
        at: Where,
        direction: Way,
    },
    Type {
        element: Option<String>,
        window: Option<u32>,
        text: String,
    },
    Press {
        element: Option<String>,
        window: Option<u32>,
        keys: String,
    },
}

#[derive(Deserialize)]
struct Where {
    element: Option<String>,
    window: Option<u32>,
    x: Option<u32>,
    y: Option<u32>,
}

impl TryFrom<Where> for Place {
    type Error = String;

    fn try_from(at: Where) -> Result<Self, String> {
        match (at.element, at.window, at.x, at.y) {
            (Some(element), _, None, None) => Ok(Self::Element(element)),
            (None, Some(window), Some(x), Some(y)) => Ok(Self::Spot(Spot { window, x, y })),
            _ => Err(
                "invalid argument actions: clicks and scroll need an element, or a window, x and y"
                    .into(),
            ),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Way {
    Up,
    Down,
    Left,
    Right,
}

fn target(element: Option<String>, window: Option<u32>) -> Result<Target, String> {
    match (element, window) {
        (Some(element), None) => Ok(Target::Element(element)),
        (None, Some(window)) => Ok(Target::Window(window)),
        _ => Err("invalid argument actions: type and press need an element or a window".into()),
    }
}

impl TryFrom<Step> for Action {
    type Error = String;

    fn try_from(step: Step) -> Result<Self, String> {
        Ok(match step {
            Step::Click { on } => Self::Click {
                on: on.try_into()?,
                tap: Tap::Single,
            },
            Step::DoubleClick { on } => Self::Click {
                on: on.try_into()?,
                tap: Tap::Double,
            },
            Step::RightClick { on } => Self::Click {
                on: on.try_into()?,
                tap: Tap::Right,
            },
            Step::Drag {
                window,
                x,
                y,
                to_x,
                to_y,
                points,
            } => {
                let mut spots: Vec<(u32, u32)> = x.zip(y).into_iter().collect();
                match (points, to_x.zip(to_y)) {
                    (Some(points), None) => spots.extend(points),
                    (None, Some(to)) if !spots.is_empty() => spots.push(to),
                    _ => spots.clear(),
                }
                if spots.len() < 2 {
                    return Err(
                        "invalid argument actions: drag needs either points, or x, y, \
                                to_x and to_y"
                            .into(),
                    );
                }
                let (x, y) = spots.remove(0);
                Self::Drag {
                    from: Spot { window, x, y },
                    through: spots,
                }
            }
            Step::SetText { element, text } => Self::SetText { element, text },
            Step::Type {
                element,
                window,
                text,
            } => Self::Type {
                into: target(element, window)?,
                text,
            },
            Step::Press {
                element,
                window,
                keys,
            } => Self::Press {
                into: target(element, window)?,
                keys: Keys::parse(&keys)
                    .map_err(|error| format!("invalid argument actions: {error}"))?,
            },
            Step::Scroll { at, direction } => Self::Scroll {
                at: at.try_into()?,
                direction: match direction {
                    Way::Up => Direction::Up,
                    Way::Down => Direction::Down,
                    Way::Left => Direction::Left,
                    Way::Right => Direction::Right,
                },
            },
        })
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
        "open_app" => {
            let what = match (args.optional("app")?, args.optional("window")?) {
                (Some(app), None) => Open::App(app),
                (None, Some(window)) => Open::Window(window),
                _ => return Err("invalid arguments: give either app or window".into()),
            };
            vec![text(opened(&backend.open_app(origin, what).await?))]
        }
        "read_window" => {
            let (window, outline) = (backend.read_window(origin, args.required("window")?)).await?;
            vec![text(format!("App: {}\n{outline}", window.app))]
        }
        "screenshot_window" => {
            let (window, shot) =
                (backend.screenshot_window(origin, args.required("window")?)).await?;
            let about = format!("App: {}\n{}", window.app, size(&shot));
            vec![text(about), image(shot)]
        }
        "use_window" => {
            let steps: Vec<Step> = args.required("actions")?;
            if steps.is_empty() {
                return Err("invalid argument actions: there are none".into());
            }
            let count = steps.len();
            let actions = steps
                .into_iter()
                .map(Action::try_from)
                .collect::<Result<_, _>>()?;
            let report = backend.use_window(origin, actions).await?;
            let told = told(count, &report);
            if report.done == 0 && report.picture.is_none() {
                return Err(told);
            }
            let mut content = vec![text(told)];
            content.extend(report.picture.map(|picture| image(picture.shot)));
            content
        }
        other => return Err(format!("unknown tool: {other}")),
    })
}

fn text(text: String) -> Value {
    json!({ "type": "text", "text": text })
}

fn image(shot: Screenshot) -> Value {
    let data = BASE64_STANDARD.encode(shot.png);
    json!({ "type": "image", "data": data, "mimeType": "image/png" })
}

fn size(shot: &Screenshot) -> String {
    let mut size = format!("{} x {} pixels", shot.width, shot.height);
    if shot.stale {
        size.push_str(
            ". Other windows cover it fully and its app doesn't draw then, so the picture may be \
             old: trust `read_window`, or ask the user to uncover it",
        );
    }
    size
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

fn opened(opened: &Opened) -> String {
    let how = match opened.how {
        How::AlreadyOpen => "It was open already:",
        How::Restored => "It was minimized, and is open behind the user's windows now:",
        How::Started => "It's open behind the user's windows now:",
    };
    let mut lines = vec![format!("App: {}", opened.app), how.into()];
    lines.extend(opened.windows.iter().map(line));
    lines.join("\n")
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
    } else if done > 0 && report.picture.is_none() {
        text.push_str(" Nothing changed that shows.");
    }
    if let Some(picture) = &report.picture {
        let (window, size) = (picture.window, size(&picture.shot));
        text.push_str(&match picture.changed {
            false if picture.shot.stale || !changes.is_empty() => {
                format!("\nWindow {window}, {size}.")
            }
            true if picture.shot.stale => format!("\nWindow {window}, {size}."),
            true => format!("\nWindow {window} now, {size}."),
            false => format!(
                "\nWindow {window} looks the same as before, {size}. The app may not take that in \
                 the background, so don't just repeat it."
            ),
        });
    }
    text
}
