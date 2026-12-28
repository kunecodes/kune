use std::{collections::HashSet, rc::Rc};

use gpui::{
    Action, App, Global, KeyBinding, KeyBindingContextPredicate, Keystroke, OperatingSystem,
    SharedString,
};
use settings::{Settings, SyncedSettings};

pub struct Command {
    action: Box<dyn Action>,
    label: SharedString,
    description: Option<SharedString>,
    keywords: Option<SharedString>,
    group: Option<SharedString>,
    fold: Option<SharedString>,
    default_keys: Option<SharedString>,
    context: Option<SharedString>,
    in_palette: bool,
    in_settings: bool,
}

impl Command {
    pub fn new(label: impl Into<SharedString>, action: impl Action) -> Self {
        Self {
            action: Box::new(action),
            label: label.into(),
            description: None,
            keywords: None,
            group: None,
            fold: None,
            default_keys: None,
            context: None,
            in_palette: true,
            in_settings: true,
        }
    }

    /// Whether the command palette lists it. Default `true`.
    pub fn in_palette(mut self, in_palette: bool) -> Self {
        self.in_palette = in_palette;
        self
    }

    pub fn shows_in_palette(&self) -> bool {
        self.in_palette
    }

    /// Whether the settings dialog lists it among the shortcuts. Default `true`.
    pub fn in_settings(mut self, in_settings: bool) -> Self {
        self.in_settings = in_settings;
        self
    }

    pub fn shows_in_settings(&self) -> bool {
        self.in_settings
    }

    /// What it does, shown under the label. Short, no trailing period.
    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }

    // Other words people look for it by, separated by spaces. Never shown.
    pub fn keywords(mut self, keywords: impl Into<SharedString>) -> Self {
        self.keywords = Some(keywords.into());
        self
    }

    /// Heading the settings dialog lists it under.
    pub fn group(mut self, group: impl Into<SharedString>) -> Self {
        self.group = Some(group.into());
        self
    }

    /// The settings dialog lists neighbours with the same `fold` as one row with this label,
    /// which opens onto them.
    pub fn fold(mut self, fold: impl Into<SharedString>) -> Self {
        self.fold = Some(fold.into());
        self
    }

    /// The shortcut it has until the user changes it, in GPUI's keystroke syntax. `secondary-`
    /// is cmd on macOS and ctrl elsewhere.
    pub fn default_keys(mut self, keys: impl Into<SharedString>) -> Self {
        self.default_keys = Some(keys.into());
        self
    }

    /// Key context the binding applies in, e.g. `"AppShell"`. Without one it applies everywhere.
    pub fn context(mut self, context: impl Into<SharedString>) -> Self {
        self.context = Some(context.into());
        self
    }

    /// The action's name, e.g. `"app_shell::ToggleSettings"`. Its key in `settings.keybindings`.
    pub fn name(&self) -> &'static str {
        self.action.name()
    }

    pub fn action(&self) -> &dyn Action {
        self.action.as_ref()
    }

    pub fn label(&self) -> &SharedString {
        &self.label
    }

    pub fn description_text(&self) -> Option<&SharedString> {
        self.description.as_ref()
    }

    pub fn keywords_text(&self) -> Option<&SharedString> {
        self.keywords.as_ref()
    }

    pub fn group_label(&self) -> Option<&SharedString> {
        self.group.as_ref()
    }

    pub fn fold_label(&self) -> Option<&SharedString> {
        self.fold.as_ref()
    }

    pub fn default_shortcut(&self) -> Option<&SharedString> {
        self.default_keys.as_ref()
    }

    pub fn key_context(&self) -> Option<&SharedString> {
        self.context.as_ref()
    }

    /// The shortcut in effect: the user's override if there is one, otherwise the default.
    pub fn keys(&self, cx: &App) -> Option<SharedString> {
        match cx.settings().keybindings.get(self.name()) {
            Some(keys) => keys
                .as_deref()
                .map(str::trim)
                .filter(|keys| !keys.is_empty())
                .map(|keys| SharedString::from(keys.to_string())),
            None => self.default_keys.clone(),
        }
    }

    /// Whether the shortcut in effect differs from the default.
    pub fn is_modified(&self, cx: &App) -> bool {
        let os = cx.platform_info().os;
        let canonical = |keys: Option<&str>| keys.map(|keys| normalize(keys, os));
        canonical(self.keys(cx).as_deref()) != canonical(self.default_keys.as_deref())
    }

    fn binding(&self, cx: &App) -> Option<KeyBinding> {
        let keys = self.keys(cx)?;
        let predicate = match self
            .context
            .as_deref()
            .map(KeyBindingContextPredicate::parse)
        {
            None => None,
            Some(Ok(predicate)) => Some(Rc::new(predicate)),
            Some(Err(err)) => {
                tracing::warn!("{}: bad key context: {err}", self.name());
                return None;
            }
        };
        KeyBinding::load(&keys, self.action.boxed_clone(), predicate, false, None, cx)
            .inspect_err(|err| tracing::warn!("{}: bad shortcut {keys:?}: {err}", self.name()))
            .ok()
    }
}

#[derive(Default)]
struct Registry {
    commands: Vec<Command>,
}

impl Global for Registry {}

/// Call after `settings::init`.
pub fn init(cx: &mut App) {
    cx.default_global::<Registry>();
    let mut applied = cx.settings().keybindings.clone();
    cx.observe_global::<SyncedSettings>(move |cx| {
        if cx.settings().keybindings != applied {
            applied = cx.settings().keybindings.clone();
            apply(cx);
        }
    })
    .detach();
}

/// The keymap owns every binding of a registered action: ones made elsewhere with
/// `cx.bind_keys` are dropped.
pub fn register(cx: &mut App, commands: impl IntoIterator<Item = Command>) {
    let registry = cx.default_global::<Registry>();
    for command in commands {
        registry.commands.retain(|c| c.name() != command.name());
        registry.commands.push(command);
    }
    apply(cx);
}

pub fn commands(cx: &App) -> &[Command] {
    cx.try_global::<Registry>()
        .map_or(&[], |registry| &registry.commands)
}

pub fn command<'a>(name: &str, cx: &'a App) -> Option<&'a Command> {
    commands(cx).iter().find(|command| command.name() == name)
}

pub fn keys_for(action: &dyn Action, cx: &App) -> Option<SharedString> {
    command(action.name(), cx)?.keys(cx)
}

pub fn set_keys(name: &str, keys: Option<&str>, cx: &mut App) {
    let os = cx.platform_info().os;
    let default = command(name, cx).and_then(|command| command.default_shortcut().cloned());
    let canonical = |keys: Option<&str>| keys.map(|keys| normalize(keys, os));
    let is_default = canonical(keys) == canonical(default.as_deref());
    let keys = keys.map(str::to_string);
    cx.update_settings(|settings| {
        if is_default {
            settings.keybindings.remove(name);
        } else {
            settings.keybindings.insert(name.to_string(), keys);
        }
    });
}

pub fn reset(name: &str, cx: &mut App) {
    cx.update_settings(|settings| {
        settings.keybindings.remove(name);
    });
}

pub fn is_valid(keys: &str, cx: &App) -> bool {
    let os = cx.platform_info().os;
    !keys.trim().is_empty()
        && keys
            .split_whitespace()
            .all(|keystroke| Keystroke::parse_with_os(keystroke, os).is_ok())
}

pub fn conflicts<'a>(name: &str, cx: &'a App) -> Vec<&'a Command> {
    let os = cx.platform_info().os;
    let Some(command) = command(name, cx) else {
        return Vec::new();
    };
    let Some(keys) = command.keys(cx).map(|keys| normalize(&keys, os)) else {
        return Vec::new();
    };
    commands(cx)
        .iter()
        .filter(|other| other.name() != name && other.context == command.context)
        .filter(|other| other.keys(cx).is_some_and(|k| normalize(&k, os) == keys))
        .collect()
}

fn apply(cx: &mut App) {
    let bindings: Vec<KeyBinding> = {
        let commands = commands(cx);
        let owned: HashSet<&str> = commands.iter().map(Command::name).collect();
        let keymap = cx.key_bindings();
        let keymap = keymap.borrow();
        let others = keymap
            .bindings()
            .filter(|binding| !owned.contains(binding.action().name()))
            .cloned();
        // Ours go last so they win over other bindings in the same context.
        others
            .chain(commands.iter().filter_map(|command| command.binding(cx)))
            .collect()
    };
    cx.clear_key_bindings();
    cx.bind_keys(bindings);
}

/// So `"secondary-b"` and `"cmd-b"` compare equal on macOS.
fn normalize(keys: &str, os: OperatingSystem) -> String {
    keys.split_whitespace()
        .map(|keystroke| match Keystroke::parse_with_os(keystroke, os) {
            Ok(keystroke) => keystroke.unparse(os),
            Err(_) => keystroke.to_lowercase(),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, actions};

    use super::*;

    actions!(test, [Toggle, Open, Other]);

    fn shortcuts(action: &dyn Action, cx: &App) -> Vec<String> {
        let os = cx.platform_info().os;
        cx.key_bindings()
            .borrow()
            .bindings_for_action(action)
            .map(|binding| {
                let keys = binding.keystrokes().iter();
                keys.map(|keystroke| keystroke.inner().unparse(os))
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect()
    }

    fn edit(cx: &mut TestAppContext, f: impl FnOnce(&mut SyncedSettings)) {
        cx.update(|cx| {
            let mut settings = cx.settings().clone();
            f(&mut settings);
            cx.set_global(settings);
        });
    }

    #[gpui::test]
    fn binds_defaults_then_follows_settings(cx: &mut TestAppContext) {
        cx.update(|cx| {
            cx.set_global(SyncedSettings::default());
            init(cx);
            cx.bind_keys([KeyBinding::new("ctrl-x", Other, None)]);
            register(
                cx,
                [
                    Command::new("Toggle", Toggle).default_keys("ctrl-b"),
                    Command::new("Open", Open).default_keys("ctrl-o"),
                ],
            );
            assert_eq!(shortcuts(&Toggle, cx), ["ctrl-b"]);
            assert_eq!(shortcuts(&Open, cx), ["ctrl-o"]);
        });

        edit(cx, |s| {
            s.keybindings
                .insert("test::Toggle".into(), Some("ctrl-k".into()));
            s.keybindings.insert("test::Open".into(), None);
        });
        cx.update(|cx| {
            assert_eq!(shortcuts(&Toggle, cx), ["ctrl-k"]);
            assert!(shortcuts(&Open, cx).is_empty());
            assert_eq!(shortcuts(&Other, cx), ["ctrl-x"]);
            assert!(command("test::Toggle", cx).unwrap().is_modified(cx));
        });

        edit(cx, |s| {
            s.keybindings
                .insert("test::Open".into(), Some("ctrl-k".into()));
        });
        cx.update(|cx| {
            let names: Vec<_> = conflicts("test::Toggle", cx)
                .iter()
                .map(|c| c.name())
                .collect();
            assert_eq!(names, ["test::Open"]);
        });

        edit(cx, |s| s.keybindings.clear());
        cx.update(|cx| {
            assert_eq!(shortcuts(&Toggle, cx), ["ctrl-b"]);
            assert!(!command("test::Toggle", cx).unwrap().is_modified(cx));
            assert!(conflicts("test::Toggle", cx).is_empty());
        });
    }
}
