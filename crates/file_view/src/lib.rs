mod change;
mod edit;
mod endings;
mod gutter;
mod highlighter;
mod indent;
mod preview;
mod scrollbar;
#[cfg(test)]
mod tests;
mod unsaved;
mod view;

pub use unsaved::{FileKey, Unsaved, flush_unsaved, init_unsaved};
pub use view::{FileView, FileViewEvent};

use gpui::{App, KeyBinding, KeyBindingContextPredicate, actions};
use gpui_base::input::{
    AutoClosingPair, BracketPair, Redo, language_config::LanguageConfig, set_language_config,
};
use keymap::Command;

actions!(
    file_view,
    [
        AddToChat,
        Find,
        FindNext,
        FindPrevious,
        Replace,
        Save,
        TogglePreview
    ]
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
    init_languages(cx);
    keymap::register(
        cx,
        [
            command("Save file", Save)
                .description("Saves your changes to the open file")
                .default_keys("secondary-s"),
            command("Find in file", Find)
                .description("Searches the open file")
                .default_keys("secondary-f"),
            command("Find next", FindNext)
                .description("Goes to the next match in the open file")
                .default_keys("secondary-g"),
            command("Find previous", FindPrevious)
                .description("Goes to the match before in the open file")
                .default_keys("secondary-shift-g"),
            command("Replace in file", Replace)
                .description("Finds and replaces text in the open file")
                .default_keys(match cfg!(target_os = "macos") {
                    true => "cmd-alt-f",
                    false => "ctrl-h",
                }),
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
    if !cfg!(target_os = "macos") {
        kept.push(KeyBinding::new("ctrl-shift-z", Redo, Some("Input")));
    }
    cx.clear_key_bindings();
    cx.bind_keys(kept);
}

// The engine closes quotes everywhere, which gets in the way where one alone means something: an
// apostrophe, or a Rust lifetime.
fn init_languages(cx: &mut App) {
    let brackets = [("(", ")"), ("[", "]"), ("{", "}")];
    for (language, quotes) in [
        ("rs", &["\""][..]),
        ("md", &[]),
        ("markdown", &[]),
        ("txt", &[]),
        ("log", &[]),
    ] {
        let quotes = quotes.iter().map(|quote| (*quote, *quote));
        let pairs = (brackets.into_iter().chain(quotes))
            .map(|(open, close)| AutoClosingPair::new(open, close));
        let config = LanguageConfig::default()
            .brackets(brackets.map(|(open, close)| BracketPair::new(open, close)))
            .auto_closing_pairs(pairs);
        set_language_config(language, config, cx);
    }
}
