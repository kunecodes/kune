use std::{
    fs,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex, PoisonError, RwLock},
    time::{Duration, Instant},
};

use objc2_foundation::{NSBundle, NSFileManager, NSString};

use super::list::{self, Running};
use crate::{Error, KnownApp, names};

/// Where apps are. Safari is in a volume of its own.
const FOLDERS: [&str; 4] = [
    "/Applications",
    "/System/Applications",
    "/System/Volumes/Preboot/Cryptexes/App/System/Applications",
    "~/Applications",
];
const FINDER: &str = "/System/Library/CoreServices/Finder.app";
/// Folders in those with more apps, like Utilities.
const DEEPEST: usize = 3;
/// They'd run any command, past the approval that the agent's own commands need.
const TERMINALS: [&str; 14] = [
    "com.apple.Terminal",
    "com.apple.ScriptEditor2",
    "com.apple.Automator",
    "com.googlecode.iterm2",
    "com.mitchellh.ghostty",
    "dev.warp.",
    "net.kovidgoyal.kitty",
    "org.alacritty",
    "io.alacritty",
    "com.github.wez.wezterm",
    "co.zeit.hyper",
    "org.tabby",
    "dev.commandline.waveterm",
    "com.raphaelamorim.rio",
];
/// How the IDs of Kune and its development build start.
const OWN_IDS: &str = "codes.kune.";

/// One that can be opened.
#[derive(Clone, Debug)]
pub(super) struct App {
    pub name: String,
    pub path: PathBuf,
    id: String,
}

static LISTED: Mutex<Option<(Instant, Vec<App>)>> = Mutex::new(None);
const LISTED_FOR: Duration = Duration::from_secs(10 * 60);

static BLOCKED: RwLock<Vec<KnownApp>> = RwLock::new(Vec::new());

pub(crate) fn block(apps: Vec<KnownApp>) {
    *BLOCKED.write().unwrap_or_else(PoisonError::into_inner) = apps;
}

pub(super) fn is_blocked(app: &Running) -> bool {
    let blocked = BLOCKED.read().unwrap_or_else(PoisonError::into_inner);
    (blocked.iter()).any(|blocked| blocked.covers(app.id.as_deref(), app.path.as_deref()))
}

/// Where macOS asks the person to allow something, or for their password.
const PROMPTS: [&str; 5] = [
    "com.apple.UserNotificationCenter",
    "com.apple.SecurityAgent",
    "com.apple.LocalAuthentication.UIAgent",
    "com.apple.coreservices.uiagent",
    "com.apple.accessibility.universalAccessAuthWarn",
];

pub(super) fn is_prompt(app: &Running) -> bool {
    (app.id.as_deref()).is_some_and(|id| PROMPTS.iter().any(|own| id.eq_ignore_ascii_case(own)))
}

/// Another copy of this app counts too.
pub(super) fn is_own(app: &Running) -> bool {
    static NAME: LazyLock<Option<String>> = LazyLock::new(|| {
        let path = std::env::current_exe().ok()?;
        Some(path.file_name()?.to_string_lossy().into_owned())
    });
    let is_program = |path: &PathBuf| {
        let program = match path.extension().is_some_and(|end| end == "app") {
            true => bundle(path)
                .and_then(|bundle| Some(bundle.executablePath()?.lastPathComponent().to_string())),
            false => path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned()),
        };
        program.is_some() && program == *NAME
    };
    (app.id.as_deref()).is_some_and(|id| id.starts_with(OWN_IDS))
        || app.path.as_ref().is_some_and(is_program)
}

pub(crate) fn known_apps() -> Result<Vec<KnownApp>, Error> {
    let mut known: Vec<KnownApp> = Vec::new();
    for app in installed() {
        add(&mut known, app.name, Some(app.id), Some(app.path));
    }
    for app in list::all_running().into_iter().filter_map(list::running) {
        let is_known =
            (known.iter()).any(|known| known.covers(app.id.as_deref(), app.path.as_deref()));
        if !is_known && !is_own(&app) {
            add(&mut known, app.name, app.id, app.path);
        }
    }
    let blocked = BLOCKED.read().unwrap_or_else(PoisonError::into_inner);
    known.retain(|app| {
        !(blocked.iter()).any(|blocked| {
            blocked.name == app.name || app.ids.iter().any(|id| blocked.covers(Some(id), None))
        })
    });
    known.sort_by_cached_key(|app| app.name.to_lowercase());
    Ok(known)
}

fn add(known: &mut Vec<KnownApp>, name: String, id: Option<String>, path: Option<PathBuf>) {
    let at = known.iter().position(|app| app.name == name);
    let at = at.unwrap_or_else(|| {
        known.push(KnownApp {
            name,
            ..KnownApp::default()
        });
        known.len() - 1
    });
    known[at].ids.extend(id);
    known[at].programs.extend(path);
}

impl KnownApp {
    /// Rather too much than too little, as it's what keeps agents out.
    fn covers(&self, id: Option<&str>, path: Option<&Path>) -> bool {
        let by_id = id.is_some_and(|id| {
            self.ids.iter().any(|own| {
                // Chromium names websites installed as apps after itself: `com.google.Chrome.app.…`.
                id.eq_ignore_ascii_case(own)
                    || (id.get(..own.len())).is_some_and(|start| start.eq_ignore_ascii_case(own))
                        && id[own.len()..].starts_with(".app.")
            })
        });
        // Helpers with windows of their own are inside its bundle.
        by_id || path.is_some_and(|path| self.programs.iter().any(|own| path.starts_with(own)))
    }
}

pub(super) fn find(name: &str) -> Result<App, Error> {
    let mut listed = LISTED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((at, all)) = listed.as_ref()
        && at.elapsed() < LISTED_FOR
        && let Ok(app) = pick(name, all)
    {
        return Ok(app);
    }
    let all = installed();
    let found = pick(name, &all);
    *listed = Some((Instant::now(), all));
    found
}

fn pick(wanted: &str, all: &[App]) -> Result<App, Error> {
    let shown: Vec<&str> = all.iter().map(|app| app.name.as_str()).collect();
    let found = match names::find(wanted, &shown) {
        Ok(name) => all.iter().find(|app| app.name == name),
        // Names are in the person's language, and an agent may know only the English one.
        Err(error) => {
            let files: Vec<String> = all.iter().map(App::file).collect();
            let files: Vec<&str> = files.iter().map(String::as_str).collect();
            let file = names::find(wanted, &files).map_err(|_| error)?;
            all.iter().find(|app| app.file() == file)
        }
    };
    found.cloned().ok_or_else(|| Error::NoApp(wanted.into()))
}

impl App {
    fn file(&self) -> String {
        let name = self.path.file_stem().unwrap_or_default();
        name.to_string_lossy().into_owned()
    }

    pub fn allowed(&self) -> Result<(), Error> {
        let blocked = BLOCKED.read().unwrap_or_else(PoisonError::into_inner);
        match (blocked.iter()).any(|blocked| blocked.covers(Some(&self.id), Some(&self.path))) {
            true => Err(Error::AppBlocked(self.name.clone())),
            false => Ok(()),
        }
    }

    pub fn owns(&self, app: &Running) -> bool {
        app.id.as_deref() == Some(&self.id)
            || (app.path.as_ref()).is_some_and(|path| path.starts_with(&self.path))
    }

    pub fn is_terminal(&self) -> bool {
        TERMINALS.iter().any(|known| self.id.starts_with(known))
    }
}

/// Those in the folders for them. Apps elsewhere are often disk images and copies.
fn installed() -> Vec<App> {
    let mut found = Vec::new();
    for folder in FOLDERS {
        let folder = match folder.strip_prefix("~/") {
            Some(own) => std::env::home_dir().unwrap_or_default().join(own),
            None => folder.into(),
        };
        collect(&folder, 1, &mut found);
    }
    found.extend(read(Path::new(FINDER)));
    let mut ids: Vec<String> = Vec::new();
    found.retain(|app| {
        let is_new = !ids.contains(&app.id);
        ids.push(app.id.clone());
        is_new
    });
    found
}

fn collect(folder: &Path, depth: usize, found: &mut Vec<App>) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|end| end == "app") {
            found.extend(read(&path));
        } else if depth < DEEPEST && path.is_dir() && path.extension().is_none() {
            collect(&path, depth + 1, found);
        }
    }
}

/// `None` for this app.
fn read(path: &Path) -> Option<App> {
    let id = bundle(path)?.bundleIdentifier()?.to_string();
    let shown = NSFileManager::defaultManager()
        .displayNameAtPath(&NSString::from_str(&path.to_string_lossy()))
        .to_string();
    let name = shown.strip_suffix(".app").unwrap_or(&shown).to_owned();
    (!id.starts_with(OWN_IDS)).then(|| App {
        name,
        path: path.to_owned(),
        id,
    })
}

fn bundle(path: &Path) -> Option<objc2::rc::Retained<NSBundle>> {
    NSBundle::bundleWithPath(&NSString::from_str(&path.to_string_lossy()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blocked_app_covers_all_of_itself() {
        let chrome = KnownApp {
            name: "Google Chrome".into(),
            ids: vec!["com.google.Chrome".into()],
            programs: vec!["/Applications/Google Chrome.app".into()],
        };
        assert!(chrome.covers(Some("com.google.chrome"), None));
        assert!(chrome.covers(Some("com.google.Chrome.app.abcdef"), None));
        assert!(!chrome.covers(Some("com.google.Chrome.canary"), None));
        let helper = "/Applications/Google Chrome.app/Contents/Frameworks/Helper.app";
        assert!(chrome.covers(None, Some(Path::new(helper))));
        assert!(!chrome.covers(None, Some(Path::new("/Applications/Google Chrome Dev.app"))));
        assert!(!chrome.covers(None, None));
    }

    #[test]
    fn apps_go_by_their_file_name_too() {
        let app = |name: &str, file: &str| App {
            name: name.into(),
            path: format!("/System/Applications/{file}.app").into(),
            id: format!("com.apple.{file}"),
        };
        let all = [app("Laskin", "Calculator"), app("Muistiot", "Notes")];
        assert_eq!(pick("laskin", &all).unwrap().name, "Laskin");
        assert_eq!(pick("Calculator", &all).unwrap().name, "Laskin");
        assert!(matches!(pick("Paint", &all), Err(Error::NoApp(_))));
    }
}
