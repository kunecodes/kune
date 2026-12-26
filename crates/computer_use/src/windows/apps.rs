use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError, mpsc},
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
use crate::{Error, names};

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
            let newer = path.file_name().map(|name| name.to_ascii_lowercase())
                == program.file_name().map(|name| name.to_ascii_lowercase())
                && is_beside(&path, program);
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
