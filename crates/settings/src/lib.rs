mod device;
mod file;
mod synced;

use std::{path::Path, time::Duration};

use gpui::{App, Global, Task};
use serde::de::DeserializeOwned;

pub use device::{
    DeviceSettings, DisplayState, Rect, SavedFile, SavedTab, TabsState, TerminalShell,
    UpdateChannel, WindowMode, WindowState, WorkbenchState, WorktreeLocation,
};
pub use synced::{
    AutoCompact, BranchNaming, ChatWidth, FollowUp, IdleCompact, ModelDefaults, ModelRef, SendKey,
    SidebarGroupBy, SidebarSection, SyncedSettings, TerminalCursor, TimeFormat, WorktreeStart,
};

pub use file::save as save_json;

use file::Loaded;

pub const VERSION: u32 = 1;

const POLL_INTERVAL: Duration = Duration::from_millis(250);
const DEVICE_SAVE_DELAY: Duration = Duration::from_millis(500);

pub trait Settings {
    fn settings(&self) -> &SyncedSettings;
    fn device_settings(&self) -> &DeviceSettings;
    /// Applies `f` and saves `settings.json` right away if anything changed.
    fn update_settings(&mut self, f: impl FnOnce(&mut SyncedSettings));
    /// Applies `f` and saves `device.json` after a short delay, coalescing bursts of updates.
    fn update_device_settings(&mut self, f: impl FnOnce(&mut DeviceSettings));
}

impl Settings for App {
    fn settings(&self) -> &SyncedSettings {
        self.global::<SyncedSettings>()
    }

    fn device_settings(&self) -> &DeviceSettings {
        self.global::<DeviceSettings>()
    }

    fn update_settings(&mut self, f: impl FnOnce(&mut SyncedSettings)) {
        let mut settings = self.settings().clone();
        f(&mut settings);
        if settings == *self.settings() {
            return;
        }
        set_settings(settings, self);
        save_settings(self);
    }

    fn update_device_settings(&mut self, f: impl FnOnce(&mut DeviceSettings)) {
        let mut settings = self.device_settings().clone();
        f(&mut settings);
        if settings == *self.device_settings() {
            return;
        }
        self.set_global(settings);

        let timer = self.background_executor().timer(DEVICE_SAVE_DELAY);
        // On the main thread so it can't race the quit flush.
        let task = self.spawn(async move |cx| {
            timer.await;
            cx.update(save_device_settings);
        });
        let store = self.global_mut::<DeviceStore>();
        store.dirty = true;
        store.save = Some(task);
    }
}

/// Call before anything reads settings. `channel` is the one this build came from.
pub fn init(channel: UpdateChannel, cx: &mut App) {
    let _ = device::BUILD_CHANNEL.set(channel);
    let path = paths::settings_file();
    let stamp = file::stamp(path);
    let (settings, writable) = load::<SyncedSettings>(path);
    cx.set_global(settings);
    cx.set_global(SyncedStore {
        writable,
        persist: true,
    });

    let (settings, writable) = load::<DeviceSettings>(paths::device_settings_file());
    cx.set_global(settings);
    cx.set_global(DeviceStore {
        writable,
        persist: true,
        dirty: false,
        save: None,
    });
    cx.on_app_quit(|cx| {
        flush(cx);
        async {}
    })
    .detach();

    watch(stamp, cx);
}

/// For tests: nothing is loaded, saved or watched.
#[cfg(any(test, feature = "test-support"))]
pub fn init_in_memory(synced: SyncedSettings, device: DeviceSettings, cx: &mut App) {
    cx.set_global(synced);
    cx.set_global(SyncedStore {
        writable: true,
        persist: false,
    });
    cx.set_global(device);
    cx.set_global(DeviceStore {
        writable: true,
        persist: false,
        dirty: false,
        save: None,
    });
}

pub fn ensure_settings_file(cx: &App) {
    if !paths::settings_file().exists() {
        save_settings(cx);
    }
}

// Before another process takes over: writes what's still waiting to be saved.
pub fn flush(cx: &mut App) {
    cx.global_mut::<DeviceStore>().save = None;
    save_device_settings(cx);
}

struct SyncedStore {
    /// False while the file on disk is broken, so we don't clobber the user's edit.
    writable: bool,
    /// False for in-memory settings.
    persist: bool,
}

impl Global for SyncedStore {}

struct DeviceStore {
    writable: bool,
    persist: bool,
    dirty: bool,
    save: Option<Task<()>>,
}

impl Global for DeviceStore {}

fn load<T: DeserializeOwned + Default>(path: &Path) -> (T, bool) {
    match file::load(path) {
        Loaded::Missing => (T::default(), true),
        Loaded::Parsed(value) => (value, true),
        Loaded::Broken => (T::default(), false),
    }
}

fn set_settings(settings: SyncedSettings, cx: &mut App) {
    cx.set_global(settings);
    cx.refresh_windows();
}

fn save_settings(cx: &App) {
    let path = paths::settings_file();
    let store = cx.global::<SyncedStore>();
    if !store.persist {
        return;
    }
    if !store.writable {
        tracing::warn!("not saving {}: fix its errors first", path.display());
        return;
    }
    if let Err(err) = file::save(path, cx.settings()) {
        tracing::warn!("failed to save {}: {err}", path.display());
    }
}

fn save_device_settings(cx: &mut App) {
    let path = paths::device_settings_file();
    let store = cx.global_mut::<DeviceStore>();
    if !std::mem::take(&mut store.dirty) || !store.persist {
        return;
    }
    if !store.writable {
        tracing::warn!("not saving {}: fix its errors first", path.display());
        return;
    }
    if let Err(err) = file::save(path, cx.device_settings()) {
        tracing::warn!("failed to save {}: {err}", path.display());
    }
}

fn watch(mut last: Option<(std::time::SystemTime, u64)>, cx: &mut App) {
    let path = paths::settings_file();
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(POLL_INTERVAL).await;
            let now = file::stamp(path);
            if now == last {
                continue;
            }
            last = now;
            cx.update(reload_settings);
        }
    })
    .detach();
}

fn reload_settings(cx: &mut App) {
    let path = paths::settings_file();
    let settings = match file::load(path) {
        Loaded::Missing => SyncedSettings::default(),
        Loaded::Parsed(settings) => settings,
        // Keep the last good settings while the user is mid-edit.
        Loaded::Broken => {
            cx.global_mut::<SyncedStore>().writable = false;
            return;
        }
    };
    cx.global_mut::<SyncedStore>().writable = true;
    if settings != *cx.settings() {
        tracing::info!("reloaded {}", path.display());
        set_settings(settings, cx);
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn missing_file_uses_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let (settings, writable) = load::<SyncedSettings>(&dir.path().join("settings.json"));
        assert_eq!(settings, SyncedSettings::default());
        assert!(writable);
    }

    #[test]
    fn file_layers_over_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        fs::write(
            &path,
            r#"{ "keybindings": { "app::Clear": "cmd-k", "app::Quit": null }, "unknown_key": 1 }"#,
        )
        .unwrap();
        let (settings, writable) = load::<SyncedSettings>(&path);
        assert_eq!(settings.keybindings["app::Clear"].as_deref(), Some("cmd-k"));
        assert_eq!(settings.keybindings["app::Quit"], None);
        assert_eq!(settings.theme, "dark");
        assert_eq!(settings.version, VERSION);
        assert!(writable);
    }

    #[test]
    fn compaction_points_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let json = r#"{ "auto_compact": { "claude_code": "never", "codex": { "at": 200000 } } }"#;
        fs::write(&path, json).unwrap();
        let (settings, writable) = load::<SyncedSettings>(&path);
        assert!(writable);
        assert_eq!(settings.auto_compact["claude_code"], AutoCompact::Never);
        assert_eq!(settings.auto_compact["codex"], AutoCompact::At(200_000));
        file::save(&path, &settings).unwrap();
        assert_eq!(load::<SyncedSettings>(&path).0, settings);
    }

    #[test]
    fn branch_prefixes_are_ones_git_takes() {
        let cleaned = |prefix: &str| {
            let settings = SyncedSettings {
                branch_prefix: prefix.into(),
                ..SyncedSettings::default()
            };
            settings.branch_prefix()
        };
        for prefix in ["kune/", "", "max-", "team/max/", "ä/"] {
            assert_eq!(cleaned(prefix), prefix);
        }
        assert_eq!(cleaned(" my team / "), "my-team-/");
        assert_eq!(cleaned("/-x//y..z~^:?*[\\/"), "x/y.z/");
        assert_eq!(cleaned("a.lock/.b/"), "a/b/");
        assert_eq!(cleaned("a@{b"), "a@b");
        assert_eq!(cleaned("//"), "");
    }

    #[test]
    fn broken_file_uses_defaults_and_is_read_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        fs::write(&path, r#"{ "theme": "#).unwrap();
        let (settings, writable) = load::<SyncedSettings>(&path);
        assert_eq!(settings, SyncedSettings::default());
        assert!(!writable);

        fs::write(&path, r#"{ "theme": 3 }"#).unwrap();
        assert!(!load::<SyncedSettings>(&path).1);
    }

    #[test]
    fn unknown_tab_kinds_load() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("device.json");
        fs::write(
            &path,
            r#"{ "tabs": { "open": [{ "type": "terminal", "id": 1 }, { "type": "thread", "thread_id": "x" }] } }"#,
        )
        .unwrap();
        let (settings, writable) = load::<DeviceSettings>(&path);
        assert!(writable);
        assert_eq!(
            settings.tabs.open,
            [
                SavedTab::Unknown,
                SavedTab::Thread {
                    thread_id: "x".into(),
                    host_id: None,
                }
            ]
        );
    }

    #[test]
    fn the_update_channel_starts_as_the_builds() {
        let _ = device::BUILD_CHANNEL.set(UpdateChannel::Preview);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("device.json");
        let channel = || load::<DeviceSettings>(&path).0.update_channel;
        assert_eq!(channel(), UpdateChannel::Preview);
        fs::write(&path, r#"{ "welcomed": true }"#).unwrap();
        assert_eq!(channel(), UpdateChannel::Preview);
        fs::write(&path, r#"{ "update_channel": "stable" }"#).unwrap();
        assert_eq!(channel(), UpdateChannel::Stable);
    }

    #[test]
    fn save_round_trips_without_leftovers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("device.json");
        let settings = DeviceSettings {
            window: Some(WindowState {
                mode: WindowMode::Maximized,
                bounds: Rect {
                    x: 10.0,
                    y: 20.0,
                    width: 1200.0,
                    height: 800.0,
                },
                display: None,
            }),
            workbench: WorkbenchState {
                left_sidebar_open: Some(false),
                left_sidebar_width: Some(300.0),
                right_tabs: Some(vec!["terminal".into(), "file".into()]),
                right_files: vec![SavedFile {
                    host_id: None,
                    project_id: "0193b2c4-0000-7000-8000-000000000002".into(),
                    thread_id: Some("0193b2c4-0000-7000-8000-000000000001".into()),
                    path: "src/lib.rs".into(),
                }],
                ..WorkbenchState::default()
            },
            tabs: TabsState {
                open: vec![
                    SavedTab::Thread {
                        thread_id: "0193b2c4-0000-7000-8000-000000000001".into(),
                        host_id: None,
                    },
                    SavedTab::Draft {
                        project_id: "0193b2c4-0000-7000-8000-000000000002".into(),
                        draft_id: Some("0193b2c4-0000-7000-8000-000000000005".into()),
                        host_id: Some("0193b2c4-0000-7000-8000-000000000003".into()),
                    },
                    SavedTab::Subagent {
                        thread_id: "0193b2c4-0000-7000-8000-000000000001".into(),
                        call_id: "0193b2c4-0000-7000-8000-000000000004".into(),
                        host_id: None,
                    },
                ],
                active: Some(0),
            },
            harness_paths: [("claude_code".into(), "/opt/bin/claude".into())].into(),
            ..DeviceSettings::default()
        };
        file::save(&path, &settings).unwrap();
        file::save(&path, &settings).unwrap();
        assert_eq!(load::<DeviceSettings>(&path), (settings, true));
        let entries: Vec<_> = fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(entries.len(), 1);
    }
}
