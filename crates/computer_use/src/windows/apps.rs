use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError, RwLock, mpsc},
    thread,
    time::{Duration, Instant},
};

use windows::{
    Win32::{
        Foundation::{HWND, PROPERTYKEY},
        Storage::{
            EnhancedStorage::PKEY_Link_TargetParsingPath, FileSystem::FILE_FLAGS_AND_ATTRIBUTES,
        },
        System::Com::{
            COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoTaskMemFree,
            CoUninitialize,
        },
        UI::{
            Shell::{
                BHID_EnumItems, IEnumShellItems, IShellItem, IShellItem2, SEE_MASK_FLAG_NO_UI,
                SEE_MASK_NOASYNC, SHCreateItemFromParsingName, SHELLEXECUTEINFOW, SHGFI_EXETYPE,
                SHGetFileInfoW, SIGDN, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING,
                ShellExecuteExW,
            },
            WindowsAndMessaging::SW_SHOWNOACTIVATE,
        },
    },
    core::{HSTRING, Interface, PCWSTR, PWSTR, w},
};

use super::list;
use crate::{Error, KnownApp, names};

/// The first listing after signing in can take a few seconds.
const LIST_LIMIT: Duration = Duration::from_secs(10);
const EXPLORER: &str = "Microsoft.Windows.Explorer";
/// Terminals would run any command, past the approval that the agent's own commands need. These are
/// the ones that aren't console programs themselves.
const TERMINALS: [&str; 5] = ["wt", "warp", "mintty", "git-bash", "powershell_ise"];
/// Those from the Store, by how their IDs start.
const STORE_TERMINALS: [&str; 3] = [
    "Microsoft.WindowsTerminal",
    "Microsoft.PowerShell",
    "CanonicalGroupLimited",
];

/// One in the start menu.
#[derive(Clone, Debug)]
pub(super) struct Installed {
    name: String,
    /// Its app user model ID, which its windows often carry too.
    id: String,
    /// Store apps have none.
    program: Option<PathBuf>,
}

/// An app that can be opened.
pub(super) struct App {
    pub name: String,
    /// Several versions can share a name.
    versions: Vec<Installed>,
    others: Vec<String>,
}

/// The start menu's, as listing it takes about half a second.
static LISTED: Mutex<Option<(Instant, Vec<Installed>)>> = Mutex::new(None);
const LISTED_FOR: Duration = Duration::from_secs(10 * 60);

static BLOCKED: RwLock<Vec<KnownApp>> = RwLock::new(Vec::new());

pub(crate) fn block(apps: Vec<KnownApp>) {
    *BLOCKED.write().unwrap_or_else(PoisonError::into_inner) = apps;
}

pub(super) fn is_blocked(window: HWND) -> bool {
    let blocked = BLOCKED.read().unwrap_or_else(PoisonError::into_inner);
    if blocked.is_empty() {
        return false;
    }
    let (id, path) = (list::app_id(window), list::app(window));
    (blocked.iter()).any(|app| app.covers(id.as_deref(), path.as_deref()))
}

pub(crate) fn known_apps() -> Result<Vec<KnownApp>, Error> {
    let mut known: Vec<KnownApp> = Vec::new();
    for app in installed()? {
        if !app.name.to_lowercase().contains("uninstall") {
            add(&mut known, app.name, Some(app.id), app.program);
        }
    }
    let open = in_shell(|| {
        let windows = list::windows()?.into_iter().map(|window| {
            let hwnd = HWND(window.id as usize as *mut _);
            (window.app, list::app_id(hwnd), list::app(hwnd))
        });
        Ok(windows.collect::<Vec<_>>())
    })?;
    let open = (open.recv_timeout(LIST_LIMIT)).unwrap_or_else(|_| Ok(Vec::new()))?;
    for (name, id, path) in open {
        let is_known = (known.iter()).any(|app| app.covers(id.as_deref(), path.as_deref()));
        if !is_known && path.is_some() {
            add(&mut known, name, id, path);
        }
    }
    known.retain(|app| !app.is_blocked());
    known.sort_by_cached_key(|app| app.name.to_lowercase());
    Ok(known)
}

fn add(known: &mut Vec<KnownApp>, name: String, id: Option<String>, program: Option<PathBuf>) {
    let at = known.iter().position(|app| app.name == name);
    let at = at.unwrap_or_else(|| {
        known.push(KnownApp {
            name,
            ..KnownApp::default()
        });
        known.len() - 1
    });
    known[at].ids.extend(id);
    known[at].programs.extend(program);
}

impl KnownApp {
    /// Rather too much than too little, as it's what keeps agents out.
    fn covers(&self, id: Option<&str>, path: Option<&Path>) -> bool {
        if id.is_some_and(|id| self.ids.iter().any(|own| own.eq_ignore_ascii_case(id))) {
            return true;
        }
        let Some(path) = path else {
            return false;
        };
        self.programs.iter().any(|program| {
            if lowercase(path) == lowercase(program) {
                return true;
            }
            // Discord's entry starts `Update.exe`, which starts the app from a folder below it.
            let starter = (program.file_stem()).is_some_and(|s| s.eq_ignore_ascii_case("update"));
            is_beside(path, program)
                && (starter
                    || same_file(path, program)
                    || list::called(path).eq_ignore_ascii_case(&self.name))
        })
    }

    fn is_blocked(&self) -> bool {
        let blocked = BLOCKED.read().unwrap_or_else(PoisonError::into_inner);
        blocked.iter().any(|app| {
            app.name == self.name
                || self.ids.iter().any(|id| app.covers(Some(id), None))
                || (self.programs.iter())
                    .any(|program| !is_shared(program) && app.programs.contains(program))
        })
    }
}

/// Browsers start every website that's installed as an app with one program, `chrome_proxy.exe`.
fn is_shared(program: &Path) -> bool {
    let name = program.file_stem().unwrap_or_default().to_string_lossy();
    name.to_lowercase().ends_with("_proxy")
}

fn same_file(path: &Path, other: &Path) -> bool {
    let name = |path: &Path| path.file_name().map(|name| name.to_ascii_lowercase());
    name(path) == name(other)
}

/// So that opening the first app needn't wait for it.
pub(super) fn list_early() {
    let list = || {
        let mut listed = LISTED.lock().unwrap_or_else(PoisonError::into_inner);
        if listed.is_none()
            && let Ok(all) = installed()
        {
            *listed = Some((Instant::now(), all));
        }
    };
    let _ = (thread::Builder::new().name("computer-use-apps".into())).spawn(list);
}

pub(super) fn find(name: &str) -> Result<App, Error> {
    let mut listed = LISTED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((at, all)) = listed.as_ref()
        && at.elapsed() < LISTED_FOR
        && let Ok(app) = pick(name, all.clone())
    {
        return Ok(app);
    }
    let all = installed()?;
    *listed = Some((Instant::now(), all.clone()));
    drop(listed);
    pick(name, all)
}

fn pick(name: &str, all: Vec<Installed>) -> Result<App, Error> {
    let (versions, others) = {
        let names: Vec<&str> = all.iter().map(|app| app.name.as_str()).collect();
        let name = names::find(name, &names)?.to_owned();
        all.into_iter()
            .partition::<Vec<_>, _>(|app| app.name == name)
    };
    Ok(App {
        name: versions[0].name.clone(),
        versions,
        others: others.into_iter().map(|app| app.id).collect(),
    })
}

impl App {
    pub fn allowed(&self) -> Result<(), Error> {
        let mut known = Vec::new();
        for app in self.versions.iter().cloned() {
            add(&mut known, app.name, Some(app.id), app.program);
        }
        match known.iter().any(KnownApp::is_blocked) {
            true => Err(Error::AppBlocked(self.name.clone())),
            false => Ok(()),
        }
    }

    pub fn owns(&self, window: HWND) -> bool {
        if let Some(id) = list::app_id(window) {
            if (self.versions.iter()).any(|app| app.id.eq_ignore_ascii_case(&id)) {
                return true;
            }
            // A website installed as an app runs in its browser's program.
            if self
                .others
                .iter()
                .any(|other| other.eq_ignore_ascii_case(&id))
            {
                return false;
            }
        }
        let Some(path) = list::app(window) else {
            return false;
        };
        (self.versions.iter().filter_map(|app| app.program.as_ref())).any(|program| {
            // Some start a newer version of themselves from a folder beside them.
            let newer = same_file(&path, program) && is_beside(&path, program);
            newer || lowercase(&path) == lowercase(program)
        })
    }

    /// Also by a helper of it. Only for windows that show up while it opens: games are in Steam's
    /// folder too.
    pub fn may_own(&self, window: HWND) -> bool {
        self.owns(window)
            || list::app(window).is_some_and(|path| {
                (self.versions.iter().filter_map(|app| app.program.as_ref()))
                    .any(|program| is_beside(&path, program))
            })
    }

    /// Tells how it went once Windows is done, which can wait for the person's OK.
    pub fn launch(&self) -> Result<mpsc::Receiver<Result<(), Error>>, Error> {
        let app = &self.versions[0];
        let known = |name: &OsStr| {
            TERMINALS
                .iter()
                .any(|known| name.eq_ignore_ascii_case(known))
        };
        let runs_commands = STORE_TERMINALS
            .iter()
            .any(|known| app.id.starts_with(known))
            || (app.program.as_deref()).is_some_and(|program| {
                program.file_stem().is_some_and(known) || is_console(program)
            });
        if runs_commands {
            return Err(Error::Terminal(app.name.clone()));
        }
        let file = HSTRING::from(format!("shell:AppsFolder\\{}", app.id));
        in_shell(move || {
            let mut info = SHELLEXECUTEINFOW {
                cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
                fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
                lpVerb: w!("open"),
                lpFile: PCWSTR(file.as_ptr()),
                nShow: SW_SHOWNOACTIVATE.0,
                ..Default::default()
            };
            Ok(unsafe { ShellExecuteExW(&mut info) }?)
        })
    }
}

fn installed() -> Result<Vec<Installed>, Error> {
    let listed = in_shell(|| {
        let mut apps = Vec::new();
        unsafe {
            let folder: IShellItem = SHCreateItemFromParsingName(w!("shell:AppsFolder"), None)?;
            let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
            loop {
                let mut next = [None];
                let _ = items.Next(&mut next, None);
                let [Some(item)] = next else {
                    return Ok(apps);
                };
                apps.extend(read(&item));
            }
        }
    })?;
    (listed.recv_timeout(LIST_LIMIT))
        .map_err(|_| Error::Os("Windows doesn't list its apps".into()))?
}

/// `None` for what isn't an app, like links to websites, and for this one.
fn read(item: &IShellItem) -> Option<Installed> {
    let text = |kind: SIGDN| Some(taken(unsafe { item.GetDisplayName(kind) }.ok()?));
    let name = text(SIGDN_NORMALDISPLAY)?;
    let id = text(SIGDN_PARENTRELATIVEPARSING)?;
    let target = property(item, &PKEY_Link_TargetParsingPath);
    let program = match target {
        _ if id == EXPLORER => {
            Some(PathBuf::from(std::env::var_os("windir")?).join("explorer.exe"))
        }
        Some(target) => Some(PathBuf::from(target)),
        None => None,
    };
    let is_app = match &program {
        Some(program) => {
            (program.extension()).is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
                && !list::is_own_program(program)
        }
        None => id.contains('!'),
    };
    is_app.then_some(Installed { name, id, program })
}

fn property(item: &IShellItem, key: &PROPERTYKEY) -> Option<String> {
    let item: IShellItem2 = item.cast().ok()?;
    Some(taken(unsafe { item.GetString(key) }.ok()?))
}

fn taken(text: PWSTR) -> String {
    unsafe {
        let owned = String::from_utf16_lossy(text.as_wide());
        CoTaskMemFree(Some(text.0.cast()));
        owned
    }
}

fn is_console(program: &Path) -> bool {
    let path = HSTRING::from(program);
    let kind =
        unsafe { SHGetFileInfoW(&path, FILE_FLAGS_AND_ATTRIBUTES(0), None, 0, SHGFI_EXETYPE) };
    // The high word is the Windows version a program with windows needs.
    kind != 0 && kind >> 16 == 0
}

/// In the folder of a program or below it, unless that's where Windows has its own.
fn is_beside(path: &Path, program: &Path) -> bool {
    let Some(folder) = program.parent() else {
        return false;
    };
    let windows = std::env::var_os("windir").map(PathBuf::from);
    let shared = windows.is_some_and(|windows| lowercase(folder).starts_with(lowercase(&windows)));
    !shared && lowercase(path).starts_with(lowercase(folder))
}

fn lowercase(path: &Path) -> PathBuf {
    path.to_string_lossy().to_lowercase().into()
}

/// On a thread of its own: the shell wants another kind of COM than the worker has, and can hang.
fn in_shell<T: Send + 'static>(
    job: impl FnOnce() -> Result<T, Error> + Send + 'static,
) -> Result<mpsc::Receiver<Result<T, Error>>, Error> {
    let (answer, answered) = mpsc::channel();
    thread::Builder::new()
        .name("computer-use-shell".into())
        .spawn(move || unsafe {
            let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
            let _ = answer.send(com.ok().map_err(Error::from).and_then(|()| job()));
            if com.is_ok() {
                CoUninitialize();
            }
        })
        .map_err(|error| Error::Os(error.to_string()))?;
    Ok(answered)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blocked_app_covers_all_of_itself() {
        let app = |name: &str, program: &str| KnownApp {
            name: name.into(),
            ids: vec![format!("{name}.Id")],
            programs: vec![program.into()],
        };
        let runs = |app: &KnownApp, path: &str| app.covers(None, Some(Path::new(path)));

        let discord = app("Discord", r"C:\Apps\Discord\Update.exe");
        assert!(discord.covers(Some("discord.id"), None));
        assert!(runs(&discord, r"c:\apps\discord\app-1.2\Discord.exe"));
        assert!(!runs(&discord, r"C:\Apps\Other\Discord.exe"));

        let outlook = app("Outlook", r"C:\Office\OUTLOOK.EXE");
        assert!(runs(&outlook, r"C:\Office\outlook.exe"));
        assert!(runs(&outlook, r"C:\Office\17\outlook.exe"));
        assert!(!runs(&outlook, r"C:\Office\WINWORD.EXE"));
        assert!(!outlook.covers(None, None));
    }
}
