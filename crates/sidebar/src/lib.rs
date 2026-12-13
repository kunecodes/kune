mod relative_time;
mod sidebar;

use client::Client;
use gpui::{App, KeyBinding, PathPromptOptions, actions};

pub use sidebar::Sidebar;

actions!(sidebar, [SelectNext, SelectPrev, Confirm, Collapse, Expand]);

const CONTEXT: &str = "Sidebar";

/// Binds the list's navigation keys. Call once at startup.
pub fn init(cx: &mut App) {
    let context = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("down", SelectNext, context),
        KeyBinding::new("up", SelectPrev, context),
        KeyBinding::new("enter", Confirm, context),
        KeyBinding::new("left", Collapse, context),
        KeyBinding::new("right", Expand, context),
    ]);
}

/// Opens the system folder picker and adds the chosen folder as a project. A failure is only
/// logged for now; the project shows up through the `HostStore` like any other.
pub fn add_project(cx: &mut App) {
    let paths = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some("Add project".into()),
    });
    cx.spawn(async move |cx| {
        let path = match paths.await {
            Ok(Ok(Some(paths))) => paths.into_iter().next(),
            Ok(Err(err)) => {
                tracing::error!("folder picker failed: {err:#}");
                None
            }
            _ => None,
        };
        let Some(path) = path else {
            return;
        };
        let created =
            cx.update(|cx| Client::global(cx).create_project(path.as_path().into(), None, cx));
        if let Err(err) = created.await {
            tracing::warn!(path = %path.display(), "couldn't add project: {err}");
        }
    })
    .detach();
}
