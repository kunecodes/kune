use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{LazyLock, Mutex, PoisonError},
    thread,
    time::Duration,
};

use objc2_app_kit::{NSApplicationActivationPolicy, NSRunningApplication, NSWorkspace};
use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFString, CFType, CGPoint, CGSize};
use objc2_core_graphics::{
    CGWindowListCopyWindowInfo, CGWindowListOption, kCGWindowAlpha, kCGWindowBounds,
    kCGWindowIsOnscreen, kCGWindowLayer, kCGWindowName, kCGWindowNumber, kCGWindowOwnerPID,
};

use super::{
    access, apps,
    area::Area,
    ax::{Attributes, Element, Value},
    front,
};
use crate::{Access, Error, Window};

const FIND_TRIES: usize = 10;
const FIND_AGAIN: Duration = Duration::from_millis(3);
/// The first of the system's own layers, for the Dock. Windows that float are below it.
const DOCK_LAYER: i64 = 20;
/// Where menus are.
pub(super) const MENU_LAYER: i64 = 101;
/// What the subroles of windows people use have in common, unlike bubbles and tooltips.
const WINDOWS: [&str; 5] = [
    "AXStandardWindow",
    "AXDialog",
    "AXSystemDialog",
    "AXFloatingWindow",
    "AXSystemFloatingWindow",
];

/// A window as the window server has it.
#[derive(Clone, Debug)]
pub(super) struct Shown {
    pub id: u32,
    pub pid: i32,
    pub layer: i64,
    pub title: String,
    pub area: Area,
    pub on_screen: bool,
}

/// An app that runs.
#[derive(Clone, Debug)]
pub(super) struct Running {
    pub name: String,
    pub id: Option<String>,
    /// Its bundle, or its program without one.
    pub path: Option<PathBuf>,
    has_windows: bool,
}

/// A window of an app, as accessibility has it.
#[derive(Clone)]
pub(super) struct Handle {
    pub id: u32,
    pub pid: i32,
    pub element: Element,
    pub title: String,
    pub area: Area,
    pub minimized: bool,
}

/// Which element is which window. Apple has no public way to ask, so they're matched by where they
/// are and their title. Once known it's kept, as two windows can come to look the same.
static KNOWN: LazyLock<Mutex<HashMap<u32, Element>>> = LazyLock::new(Mutex::default);

/// A window, and whose it is.
pub(super) struct Found {
    pub handle: Handle,
    pub app: Running,
}

pub(super) fn windows() -> Result<Vec<Window>, Error> {
    access::check(Access::Accessibility)?;
    let front = front::app();
    let mut focused = false;
    let windows = all().into_iter().map(|Found { handle, app }| {
        let is_first = !focused && !handle.minimized && Some(handle.pid) == front;
        focused |= is_first;
        Window {
            id: handle.id,
            app: app.name,
            title: handle.title,
            focused: is_first,
            minimized: handle.minimized,
        }
    });
    Ok(windows.collect())
}

/// Topmost first, and minimized ones last.
pub(super) fn all() -> Vec<Found> {
    let shown = shown();
    let mut apps: Vec<i32> = Vec::new();
    for window in shown.iter().filter(|window| window.layer < DOCK_LAYER) {
        if !apps.contains(&window.pid) {
            apps.push(window.pid);
        }
    }
    let mut found: Vec<Found> = Vec::new();
    for pid in apps {
        let Some(app) = running(pid).filter(|app| app.has_windows) else {
            continue;
        };
        if !is_off_limits(pid, &app) {
            let own = handles(pid, &shown).into_iter();
            found.extend(own.map(|handle| Found {
                handle,
                app: app.clone(),
            }));
        }
    }
    let place = |id: u32| shown.iter().position(|window| window.id == id);
    found.retain(|found| {
        let handle = &found.handle;
        handle.minimized || place(handle.id).is_some_and(|at| shown[at].on_screen)
    });
    found.sort_by_key(|found| (found.handle.minimized, place(found.handle.id)));
    found
}

/// The window, if it's still there and agents may use it.
pub(super) fn find(id: u32) -> Result<Handle, Error> {
    access::check(Access::Accessibility)?;
    let missing = Error::NoWindow(id);
    let Some(window) = by_id(id) else {
        return Err(missing);
    };
    let pid = window.pid;
    if !running(pid).is_some_and(|app| !is_off_limits(pid, &app)) {
        return Err(missing);
    }
    let known = lock().get(&id).cloned();
    if let Some(element) = known {
        match read(&element, pid) {
            Ok(Some(read)) => return Ok(Handle { id, ..read }),
            Err(Error::NotResponding) => return Err(Error::NotResponding),
            _ => {
                lock().remove(&id);
            }
        }
    }
    (handles(pid, &self::shown()).into_iter())
        .find(|handle| handle.id == id)
        .ok_or(missing)
}

/// Whether it's one people would call a window, and not a menu or sheet of one, as far as the apps
/// have been asked. `None` while one is being asked.
pub(super) fn is_known(id: u32) -> Option<bool> {
    (KNOWN.try_lock().ok()).map(|known| known.contains_key(&id))
}

pub(super) fn is_gone(id: u32) -> bool {
    by_id(id).is_none()
}

fn by_id(id: u32) -> Option<Shown> {
    // The quicker one leaves out minimized windows.
    [
        CGWindowListOption::OptionIncludingWindow,
        CGWindowListOption::OptionAll,
    ]
    .into_iter()
    .find_map(|option| (info(option, id).into_iter()).find(|window| window.id == id))
}

/// All windows of an app that people would call one.
pub(super) fn handles(pid: i32, shown: &[Shown]) -> Vec<Handle> {
    let Ok(elements) = Element::app(pid).get("AXWindows") else {
        return Vec::new();
    };
    let mut known = lock();
    known.retain(|id, _| shown.iter().any(|window| window.id == *id));
    let mut handles = Vec::new();
    for element in elements.elements() {
        let Ok(Some(read)) = read(&element, pid) else {
            continue;
        };
        let id = (known.iter())
            .find(|(_, own)| **own == element)
            .map(|(id, _)| *id)
            .or_else(|| {
                let fits = |window: &&Shown| {
                    window.pid == pid
                        && window.layer < DOCK_LAYER
                        && window.on_screen != read.minimized
                        && window.area.is_about(&read.area)
                        && !known.contains_key(&window.id)
                };
                let same_title = |window: &&Shown| window.title == read.title;
                (shown.iter().filter(fits).find(same_title))
                    .or_else(|| shown.iter().find(fits))
                    .map(|window| window.id)
            });
        if let Some(id) = id {
            known.insert(id, element);
            handles.push(Handle { id, ..read });
        }
    }
    handles
}

/// Without its ID, and `None` for bubbles, tooltips and the like.
fn read(element: &Element, pid: i32) -> Result<Option<Handle>, Error> {
    static ATTRIBUTES: LazyLock<Attributes> = LazyLock::new(|| {
        Attributes::new(&[
            "AXSubrole",
            "AXTitle",
            "AXPosition",
            "AXSize",
            "AXMinimized",
        ])
    });
    let values = element.all(&ATTRIBUTES)?;
    let [subrole, title, at, size, minimized] = &values[..] else {
        return Ok(None);
    };
    let text = |value: &Option<Value>| value.as_ref().and_then(Value::text).unwrap_or_default();
    let minimized = (minimized.as_ref()).and_then(Value::flag) == Some(true);
    let area = (at.as_ref().and_then(Value::point)).zip(size.as_ref().and_then(Value::size));
    if !minimized && !WINDOWS.contains(&text(subrole).as_str()) {
        return Ok(None);
    }
    Ok(area.map(|(at, size)| Handle {
        id: 0,
        pid,
        element: element.clone(),
        title: text(title),
        area: Area::new(at, size),
        minimized,
    }))
}

/// The menus, bubbles, sheets and others an app has open over a window, topmost first.
pub(super) fn popups(window: &Handle) -> Vec<Shown> {
    let shown = on_screen();
    let own = handles(window.pid, &shown);
    let is_own = |id: u32| own.iter().any(|handle| handle.id == id);
    (shown.into_iter())
        .take_while(|other| other.id != window.id)
        .filter(|other| {
            other.pid == window.pid
                && (other.layer < DOCK_LAYER || other.layer == MENU_LAYER)
                && other.area.overlaps(&window.area)
                && !is_own(other.id)
        })
        .collect()
}

/// Every window there is, topmost first, and those that don't show at the moment.
pub(super) fn shown() -> Vec<Shown> {
    let mut all = on_screen();
    let others = info(CGWindowListOption::OptionAll, 0);
    all.extend(others.into_iter().filter(|window| !window.on_screen));
    all
}

pub(super) fn on_screen() -> Vec<Shown> {
    info(
        CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements,
        0,
    )
}

fn info(option: CGWindowListOption, window: u32) -> Vec<Shown> {
    let Some(list) = CGWindowListCopyWindowInfo(option, window) else {
        return Vec::new();
    };
    // Its documented contents: dictionaries by strings.
    let list = unsafe { list.cast_unchecked::<CFDictionary<CFString, CFType>>() };
    list.iter().filter_map(|window| describe(&window)).collect()
}

fn describe(window: &CFDictionary<CFString, CFType>) -> Option<Shown> {
    let number = |key: &CFString| window.get(key)?.downcast_ref::<CFNumber>()?.as_f64();
    let keys = unsafe {
        (
            kCGWindowNumber,
            kCGWindowOwnerPID,
            kCGWindowLayer,
            kCGWindowAlpha,
            kCGWindowName,
            kCGWindowIsOnscreen,
            kCGWindowBounds,
        )
    };
    let (id, pid, layer, alpha, name, on_screen, bounds) = keys;
    if number(alpha)? <= 0.0 {
        return None;
    }
    let bounds = window.get(bounds)?;
    let bounds = bounds.downcast_ref::<CFDictionary>()?;
    let bounds = unsafe { bounds.cast_unchecked::<CFString, CFType>() };
    let side = |key: &'static str| {
        (bounds.get(&CFString::from_static_str(key))?)
            .downcast_ref::<CFNumber>()?
            .as_f64()
    };
    Some(Shown {
        id: number(id)? as u32,
        pid: number(pid)? as i32,
        layer: number(layer)? as i64,
        title: (window.get(name))
            .and_then(|name| Some(name.downcast_ref::<CFString>()?.to_string()))
            .unwrap_or_default(),
        area: Area::new(
            CGPoint::new(side("X")?, side("Y")?),
            CGSize::new(side("Width")?, side("Height")?),
        ),
        on_screen: (window.get(on_screen))
            .and_then(|on| Some(on.downcast_ref::<CFBoolean>()?.as_bool()))
            .unwrap_or_default(),
    })
}

pub(super) fn running(pid: i32) -> Option<Running> {
    /// Processes with windows that aren't apps, like the window server.
    static OTHERS: LazyLock<Mutex<HashSet<i32>>> = LazyLock::new(Mutex::default);
    let others = || OTHERS.lock().unwrap_or_else(PoisonError::into_inner);
    let find = || NSRunningApplication::runningApplicationWithProcessIdentifier(pid);
    let app = match find() {
        Some(app) => {
            others().remove(&pid);
            app
        }
        None if others().contains(&pid) => return None,
        // For a few milliseconds now and then, macOS doesn't know an app that runs.
        None => {
            let app = (0..FIND_TRIES).find_map(|_| {
                thread::sleep(FIND_AGAIN);
                find()
            });
            if app.is_none() {
                others().insert(pid);
            }
            app?
        }
    };
    let path = |url: Option<objc2::rc::Retained<objc2_foundation::NSURL>>| {
        Some(PathBuf::from(url?.path()?.to_string()))
    };
    let path = path(app.bundleURL()).or_else(|| path(app.executableURL()));
    let name = (app.localizedName().map(|name| name.to_string()))
        .or_else(|| Some(path.as_ref()?.file_stem()?.to_string_lossy().into_owned()));
    Some(Running {
        name: name.unwrap_or_else(|| "Unknown app".into()),
        id: app.bundleIdentifier().map(|id| id.to_string()),
        path,
        has_windows: app.activationPolicy() != NSApplicationActivationPolicy::Prohibited,
    })
}

/// Those with a Dock icon.
pub(super) fn all_running() -> Vec<i32> {
    let apps = NSWorkspace::sharedWorkspace().runningApplications();
    (apps.iter())
        .filter(|app| app.activationPolicy() == NSApplicationActivationPolicy::Regular)
        .map(|app| app.processIdentifier())
        .collect()
}

/// Counts as not there for agents: this app, any copy of it, the system's own questions, and what
/// the person blocked. An agent could press Allow on its own request.
pub(super) fn is_off_limits(pid: i32, app: &Running) -> bool {
    pid == std::process::id() as i32
        || apps::is_own(app)
        || apps::is_prompt(app)
        || apps::is_blocked(app)
}

fn lock() -> std::sync::MutexGuard<'static, HashMap<u32, Element>> {
    KNOWN.lock().unwrap_or_else(PoisonError::into_inner)
}
