use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use gpui::{App, BorrowAppContext, Global, SharedString, Task, Window, WindowAppearance};
use settings::{Settings, SyncedSettings};

use crate::{DARK, LIGHT, Theme, ThemeError, ThemeFile};

const POLL_INTERVAL: Duration = Duration::from_millis(500);
const SAVE_DELAY: Duration = Duration::from_millis(400);
// Before a file's name in the settings, so it can't be taken for a built-in theme's.
const CUSTOM: &str = "user:";
const GUIDE: &str = include_str!("guide.md");

// A theme from the themes folder.
#[derive(Clone, Debug)]
pub struct CustomTheme {
    pub id: SharedString,
    pub path: PathBuf,
    pub file: ThemeFile,
    // The last one that worked; none if the file never did.
    pub theme: Option<Theme>,
    pub error: Option<SharedString>,
    unsaved: bool,
}

impl CustomTheme {
    pub fn name(&self) -> SharedString {
        match self.file.name.trim() {
            "" => stem(&self.path).into(),
            name => name.to_owned().into(),
        }
    }
}

// Observe it to follow the custom themes.
#[derive(Default)]
pub struct Themes {
    dir: PathBuf,
    custom: Vec<CustomTheme>,
    preview: Option<SharedString>,
    arrived: Vec<SharedString>,
    // Goes up with each change made here, so a read of the folder from before it is dropped.
    revision: usize,
    missing: Option<String>,
    save: Option<Task<()>>,
    // Built-in ones changed on disk while a debug build runs.
    edited: HashMap<String, Theme>,
}

impl Global for Themes {}

impl Themes {
    // The themes that came into the folder since the last call, put there by someone else.
    pub fn take_arrived(cx: &mut App) -> Vec<SharedString> {
        match cx.try_global::<Self>() {
            Some(themes) if !themes.arrived.is_empty() => {
                std::mem::take(&mut cx.global_mut::<Self>().arrived)
            }
            _ => Vec::new(),
        }
    }

    fn get(&self, id: &str) -> Option<&CustomTheme> {
        self.custom.iter().find(|theme| theme.id == id)
    }

    fn get_mut(&mut self, id: &str) -> Option<&mut CustomTheme> {
        self.custom.iter_mut().find(|theme| theme.id == id)
    }

    fn sort(&mut self) {
        (self.custom).sort_by_key(|theme| (theme.name().to_lowercase(), theme.id.clone()));
    }
}

/// Call after `settings::init`.
pub fn init(cx: &mut App) {
    init_in(paths::themes_dir().to_owned(), cx);
}

pub(crate) fn init_in(dir: PathBuf, cx: &mut App) {
    let stamps = scan(&dir);
    cx.set_global(Themes {
        dir: dir.clone(),
        ..Themes::default()
    });
    take(read(&stamps), cx);
    cx.global_mut::<Themes>().arrived.clear();
    apply(cx);
    cx.observe_global::<SyncedSettings>(apply).detach();
    cx.on_app_quit(|cx| {
        save(cx);
        async {}
    })
    .detach();
    watch(dir, stamps, cx);
    #[cfg(debug_assertions)]
    watch_builtin(cx);
}

// Call for each window: the system only tells windows when it turns light or dark.
pub fn follow_system(window: &Window) {
    window.observe_window_appearance(|_, cx| apply(cx)).detach();
}

pub fn custom(cx: &App) -> &[CustomTheme] {
    (cx.try_global::<Themes>()).map_or(&[], |themes| &themes.custom)
}

pub fn find(id: &str, cx: &App) -> Option<Theme> {
    let Some(themes) = cx.try_global::<Themes>() else {
        return Theme::builtin(id);
    };
    if let Some(theme) = themes.edited.get(id) {
        return Some(theme.clone());
    }
    match themes.get(id) {
        Some(custom) => custom.theme.clone(),
        None => Theme::builtin(id),
    }
}

fn system_is_light(cx: &App) -> bool {
    matches!(
        cx.window_appearance(),
        WindowAppearance::Light | WindowAppearance::VibrantLight
    )
}

// The theme the settings ask for, whether it exists or not.
pub fn active_id(cx: &App) -> &str {
    let settings = cx.settings();
    match settings.match_system {
        false => &settings.theme,
        true if system_is_light(cx) => &settings.light_theme,
        true => &settings.dark_theme,
    }
}

fn apply(cx: &mut App) {
    let previewed = (cx.global::<Themes>().preview.clone()).and_then(|id| find(&id, cx));
    let theme = previewed.unwrap_or_else(|| {
        let id = active_id(cx).to_owned();
        let found = find(&id, cx);
        let fallback = match cx.settings().match_system && system_is_light(cx) {
            true => LIGHT,
            false => DARK,
        };
        // The settings keep it: the file may come back, or be on another device.
        let missing = found.is_none().then_some(id);
        if cx.global::<Themes>().missing != missing {
            if let Some(id) = &missing {
                tracing::warn!("no usable theme {id:?}, using {fallback:?}");
            }
            cx.global_mut::<Themes>().missing = missing;
        }
        found
            .or_else(|| Theme::builtin(fallback))
            .unwrap_or_else(Theme::dark)
    });
    if cx.try_global::<Theme>() != Some(&theme) {
        cx.set_global(theme);
        cx.refresh_windows();
    }
}

// Following the system, a theme takes the place of the light or the dark one.
pub fn select(id: &str, cx: &mut App) {
    let light = find(id, cx).is_some_and(|theme| theme.is_light());
    let id = id.to_owned();
    cx.update_settings(|settings| match (settings.match_system, light) {
        (false, _) => settings.theme = id,
        (true, true) => settings.light_theme = id,
        (true, false) => settings.dark_theme = id,
    });
}

// Keeps the theme that's on, as far as it suits the system.
pub fn set_match_system(on: bool, cx: &mut App) {
    if cx.settings().match_system == on {
        return;
    }
    let active = active_id(cx).to_owned();
    let light = find(&active, cx).is_some_and(|theme| theme.is_light());
    cx.update_settings(|settings| {
        settings.match_system = on;
        match (on, light) {
            (false, _) => settings.theme = active,
            (true, true) => settings.light_theme = active,
            (true, false) => settings.dark_theme = active,
        }
    });
}

// Shows a theme without choosing it, while it's being edited.
pub fn preview(id: Option<SharedString>, cx: &mut App) {
    if (cx.try_global::<Themes>()).is_some_and(|themes| themes.preview != id) {
        cx.global_mut::<Themes>().preview = id;
        apply(cx);
    }
}

pub fn create(mut file: ThemeFile, cx: &mut App) -> Result<SharedString, ThemeError> {
    if file.name.trim().is_empty() {
        file.name = "My theme".into();
    }
    let theme = file.resolve()?;
    let themes = cx.global::<Themes>();
    fs::create_dir_all(&themes.dir)?;
    let path = free_path(&themes.dir, &file.name);
    settings::save_json(&path, &file)?;
    let id = id_of(&path);
    let made = CustomTheme {
        id: id.clone(),
        path,
        file,
        theme: Some(theme),
        error: None,
        unsaved: false,
    };
    cx.update_global::<Themes, _>(|themes, _| {
        themes.custom.push(made);
        themes.sort();
        themes.revision += 1;
    });
    cx.refresh_windows();
    Ok(id)
}

pub fn duplicate(id: &str, cx: &mut App) -> Result<SharedString, ThemeError> {
    let file = match cx.global::<Themes>().get(id) {
        Some(custom) => ThemeFile {
            name: format!("{} copy", custom.name()),
            ..custom.file.clone()
        },
        None => {
            let theme = Theme::builtin(id).ok_or_else(|| ThemeError::Base(id.to_owned()))?;
            ThemeFile::based_on(id, format!("My {}", theme.name))
        }
    };
    create(file, cx)
}

pub fn import(json: &str, cx: &mut App) -> Result<SharedString, ThemeError> {
    let file = ThemeFile::parse(json)?;
    // Any other JSON file would do otherwise.
    if file.colors.is_empty() && file.syntax.is_empty() && file.terminal.is_empty() {
        return Err(ThemeError::Empty);
    }
    create(file, cx)
}

pub fn export(id: &str, cx: &App) -> Option<String> {
    let file = match custom(cx).iter().find(|theme| theme.id == id) {
        Some(custom) => custom.file.clone(),
        None => ThemeFile::whole(&Theme::builtin(id)?),
    };
    serde_json::to_string_pretty(&file).ok()
}

// Shows at once and is saved a moment later, as a color changes with every move of the pointer.
pub fn edit(id: &str, change: impl FnOnce(&mut ThemeFile), cx: &mut App) {
    let task = cx.spawn(async move |cx| {
        cx.background_executor().timer(SAVE_DELAY).await;
        cx.update(save);
    });
    let changed = cx.update_global::<Themes, _>(|themes, _| {
        let Some(custom) = themes.get_mut(id) else {
            return false;
        };
        let mut file = custom.file.clone();
        // Else it changes under the pointer as the background gets lighter.
        file.base = Some(file.base_id().to_owned());
        change(&mut file);
        let Ok(theme) = file.resolve() else {
            return false;
        };
        if file == custom.file {
            return false;
        }
        custom.file = file;
        custom.theme = Some(theme);
        custom.error = None;
        custom.unsaved = true;
        themes.revision += 1;
        themes.save = Some(task);
        true
    });
    if changed {
        apply(cx);
        cx.refresh_windows();
    }
}

fn save(cx: &mut App) {
    if !cx
        .global::<Themes>()
        .custom
        .iter()
        .any(|theme| theme.unsaved)
    {
        return;
    }
    cx.update_global::<Themes, _>(|themes, _| {
        themes.save = None;
        themes.revision += 1;
        for theme in themes.custom.iter_mut().filter(|theme| theme.unsaved) {
            theme.unsaved = false;
            if let Err(err) = settings::save_json(&theme.path, &theme.file) {
                tracing::warn!("failed to save {}: {err}", theme.path.display());
            }
        }
        themes.sort();
    });
}

// What `restore` needs to bring a deleted theme back.
pub struct Deleted {
    path: PathBuf,
    contents: Vec<u8>,
    // The settings it was chosen in.
    theme: bool,
    light_theme: bool,
    dark_theme: bool,
    fallback: &'static str,
}

pub fn delete(id: &str, cx: &mut App) -> io::Result<Option<Deleted>> {
    // So the file has the last edits.
    save(cx);
    let Some(theme) = cx.global::<Themes>().get(id).cloned() else {
        return Ok(None);
    };
    let contents = fs::read(&theme.path)?;
    fs::remove_file(&theme.path)?;
    cx.update_global::<Themes, _>(|themes, _| {
        themes.custom.retain(|theme| theme.id != id);
        themes.revision += 1;
    });
    let settings = cx.settings();
    let deleted = Deleted {
        path: theme.path,
        contents,
        theme: settings.theme == id,
        light_theme: settings.light_theme == id,
        dark_theme: settings.dark_theme == id,
        fallback: match theme.theme.is_some_and(|theme| theme.is_light()) {
            true => LIGHT,
            false => DARK,
        },
    };
    cx.update_settings(|settings| {
        if deleted.theme {
            settings.theme = deleted.fallback.into();
        }
        if deleted.light_theme {
            settings.light_theme = LIGHT.into();
        }
        if deleted.dark_theme {
            settings.dark_theme = DARK.into();
        }
    });
    apply(cx);
    cx.refresh_windows();
    Ok(Some(deleted))
}

pub fn restore(deleted: Deleted, cx: &mut App) -> io::Result<()> {
    // Reading the folder again would lose edits that aren't in it yet.
    save(cx);
    fs::File::create_new(&deleted.path)?.write_all(&deleted.contents)?;
    let id = id_of(&deleted.path);
    take(read(&scan(&cx.global::<Themes>().dir)), cx);
    cx.update_global::<Themes, _>(|themes, _| {
        themes.arrived.retain(|arrived| *arrived != id);
        themes.revision += 1;
    });
    // Unless another one was chosen since.
    let id = id.to_string();
    cx.update_settings(|settings| {
        if deleted.theme && settings.theme == deleted.fallback {
            settings.theme = id.clone();
        }
        if deleted.light_theme && settings.light_theme == LIGHT {
            settings.light_theme = id.clone();
        }
        if deleted.dark_theme && settings.dark_theme == DARK {
            settings.dark_theme = id;
        }
    });
    apply(cx);
    cx.refresh_windows();
    Ok(())
}

// The folder with an up-to-date description of the format in it, for people and agents.
pub fn guide(cx: &App) -> io::Result<PathBuf> {
    let dir = &cx.global::<Themes>().dir;
    fs::create_dir_all(dir)?;
    let path = dir.join("README.md");
    if fs::read_to_string(&path).ok().as_deref() != Some(GUIDE) {
        fs::write(&path, GUIDE)?;
    }
    Ok(path)
}

type Stamps = BTreeMap<PathBuf, (Option<SystemTime>, u64)>;
type Loaded = (PathBuf, Result<(ThemeFile, Theme), ThemeError>);

fn scan(dir: &Path) -> Stamps {
    let Ok(entries) = fs::read_dir(dir) else {
        return Stamps::new();
    };
    (entries.flatten())
        .filter(|entry| entry.path().extension().is_some_and(|kind| kind == "json"))
        .filter_map(|entry| {
            // Follows links, which the entry's own doesn't.
            let meta = fs::metadata(entry.path()).ok()?;
            meta.is_file()
                .then(|| (entry.path(), (meta.modified().ok(), meta.len())))
        })
        .collect()
}

fn read(stamps: &Stamps) -> Vec<Loaded> {
    let load = |path: &Path| {
        let file = ThemeFile::parse(&fs::read_to_string(path)?)?;
        let theme = file.resolve()?;
        Ok((file, theme))
    };
    (stamps.keys())
        .map(|path| (path.clone(), load(path)))
        .collect()
}

// Makes the themes what the folder has. One that broke keeps its last colors.
fn take(loaded: Vec<Loaded>, cx: &mut App) {
    cx.update_global::<Themes, _>(|themes, _| {
        let mut old = std::mem::take(&mut themes.custom);
        for (path, result) in loaded {
            let id = id_of(&path);
            let known = old.iter().position(|theme| theme.id == id);
            let known = known.map(|ix| old.swap_remove(ix));
            let new = known.as_ref().is_none_or(|theme| theme.theme.is_none());
            let mut theme = known.unwrap_or(CustomTheme {
                id: id.clone(),
                path,
                file: ThemeFile::default(),
                theme: None,
                error: None,
                unsaved: false,
            });
            match result {
                Ok((file, colors)) => {
                    theme.file = file;
                    theme.theme = Some(colors);
                    theme.error = None;
                    if new {
                        themes.arrived.push(id);
                    }
                }
                Err(err) => {
                    tracing::warn!("can't use {}: {err}", theme.path.display());
                    theme.error = Some(err.to_string().into());
                }
            }
            themes.custom.push(theme);
        }
        themes.sort();
    });
}

fn watch(dir: PathBuf, mut last: Stamps, cx: &mut App) {
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(POLL_INTERVAL).await;
            let revision = cx.update(|cx| cx.global::<Themes>().revision);
            let (dir, seen) = (dir.clone(), last.clone());
            let changed = cx
                .background_executor()
                .spawn(async move {
                    let stamps = scan(&dir);
                    (stamps != seen).then(|| (read(&stamps), stamps))
                })
                .await;
            let Some((loaded, stamps)) = changed else {
                continue;
            };
            let taken = cx.update(|cx| {
                let themes = cx.global::<Themes>();
                if themes.revision != revision || themes.custom.iter().any(|theme| theme.unsaved) {
                    return false;
                }
                take(loaded, cx);
                apply(cx);
                cx.refresh_windows();
                true
            });
            if taken {
                last = stamps;
            }
        }
    })
    .detach();
}

#[cfg(debug_assertions)]
fn watch_builtin(cx: &mut App) {
    const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/themes");
    let mut last = scan(Path::new(DIR));
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(POLL_INTERVAL).await;
            let stamps = scan(Path::new(DIR));
            for (path, _) in stamps
                .iter()
                .filter(|(path, at)| last.get(*path) != Some(at))
            {
                let parsed = fs::read_to_string(path)
                    .map_err(|e| e.to_string())
                    .and_then(|json| serde_json::from_str(&json).map_err(|e| e.to_string()));
                match parsed {
                    Ok(theme) => cx.update(|cx| {
                        let themes = cx.global_mut::<Themes>();
                        themes.edited.insert(stem(path), theme);
                        apply(cx);
                    }),
                    Err(e) => tracing::warn!("theme reload failed: {e}"),
                }
            }
            last = stamps;
        }
    })
    .detach();
}

fn stem(path: &Path) -> String {
    (path.file_stem()).map_or_else(String::new, |stem| stem.to_string_lossy().into_owned())
}

fn id_of(path: &Path) -> SharedString {
    format!("{CUSTOM}{}", stem(path)).into()
}

fn free_path(dir: &Path, name: &str) -> PathBuf {
    let words: Vec<String> = (name.split(|c: char| !c.is_alphanumeric()))
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect();
    let slug: String = match words.is_empty() {
        true => "theme".into(),
        false => words.join("-").chars().take(48).collect(),
    };
    (1..)
        .map(|n| match n {
            1 => dir.join(format!("{slug}.json")),
            n => dir.join(format!("{slug}-{n}.json")),
        })
        .find(|path| !path.exists())
        .expect("a free name")
}
