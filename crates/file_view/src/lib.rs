mod change;
mod highlighter;
mod preview;
#[cfg(test)]
mod tests;
mod view;

pub use view::{FileView, FileViewEvent};

use gpui::{App, KeyBinding, KeyBindingContextPredicate, actions, px};
use gpui_base::{ScrollbarStyles, ScrollbarTheme};
use keymap::Command;
use theme::{ActiveTheme, Theme};

actions!(
    file_view,
    [AddToChat, Find, FindNext, FindPrevious, TogglePreview]
);

const CONTEXT: &str = "FileView";

// The editor's actions whose keys Kune needs: searching is ours, and the other two have the
// shortcuts for going back and forward.
const DROPPED: &[&str] = &[
    "input::Search",
    "input::Replace",
    "input::Indent",
    "input::Outdent",
];

/// Call after `keymap::init`.
pub fn init(cx: &mut App) {
    init_editor(cx);
    style_scrollbars(cx);
    cx.observe_global::<Theme>(style_scrollbars).detach();
    keymap::register(
        cx,
        [
            command("Find in file", Find)
                .description("Searches the open file")
                .default_keys("secondary-f"),
            command("Find next", FindNext)
                .description("Goes to the next match in the open file")
                .default_keys("secondary-g"),
            command("Find previous", FindPrevious)
                .description("Goes to the match before in the open file")
                .default_keys("secondary-shift-g"),
            command("Add to chat", AddToChat)
                .description("Adds the selected lines, or the whole file, to your message")
                .default_keys("secondary-l"),
            command("Toggle Markdown preview", TogglePreview)
                .description("Switches a Markdown file between its preview and source")
                .default_keys("secondary-shift-v"),
        ],
    );
}

fn command(label: &'static str, action: impl gpui::Action) -> Command {
    Command::new(label, action)
        .context(CONTEXT)
        .group("Files")
        .in_palette(false)
}

// gpui-base binds keys for all of its components, some in contexts Kune's own use too
// (`Popover`). Only the editor's are kept, by their context: it shares some actions with others.
fn init_editor(cx: &mut App) {
    let bindings = |cx: &App| -> Vec<KeyBinding> {
        let keymap = cx.key_bindings();
        let keymap = keymap.borrow();
        keymap.bindings().cloned().collect()
    };
    let mut kept = bindings(cx);
    cx.clear_key_bindings();
    gpui_base::init(cx);
    let editor = KeyBindingContextPredicate::Identifier("Input".into());
    kept.extend(bindings(cx).into_iter().filter(|binding| {
        binding
            .predicate()
            .is_some_and(|context| *context == editor)
            && !DROPPED.contains(&binding.action().name())
    }));
    cx.clear_key_bindings();
    cx.bind_keys(kept);
}

// As `ui::Scrollbar` draws them.
fn style_scrollbars(cx: &mut App) {
    let muted = cx.theme().colors.muted;
    let thumb = |opacity: f32, width: f32| {
        move |thumb: gpui_base::ScrollbarThumbStyle| {
            (thumb.bg(muted.opacity(opacity)))
                .width(px(width))
                .radius(px(width / 2.))
        }
    };
    let styles = ScrollbarStyles::default()
        .thumb(thumb(0.35, 6.))
        .thumb_hover(thumb(0.55, 6.))
        .thumb_active(thumb(0.7, 6.));
    gpui_base::Theme::global_mut(cx).scrollbar = ScrollbarTheme::new().with_styles(styles);
}
