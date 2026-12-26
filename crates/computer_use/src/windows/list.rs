use std::{
    collections::HashMap,
    ffi::c_void,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex, PoisonError},
};

use windows::{
    Win32::{
        Foundation::{CloseHandle, ERROR_SUCCESS, HWND, LPARAM, RECT},
        Graphics::Dwm::{
            DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DWMWINDOWATTRIBUTE, DwmGetWindowAttribute,
        },
        Storage::{
            EnhancedStorage::PKEY_AppUserModel_ID,
            FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW},
            Packaging::Appx::GetApplicationUserModelId,
        },
        System::Threading::{
            OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        },
        UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow},
        UI::WindowsAndMessaging::{
            EnumChildWindows, EnumWindows, GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetClassNameW,
            GetForegroundWindow, GetWindow, GetWindowLongW, GetWindowTextW,
            GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, WS_CAPTION,
            WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
        },
    },
    core::{BOOL, HSTRING, PWSTR, w},
};

use super::apps;
use crate::{Error, Window, names};

pub(super) const CHROMIUM: &str = "Chrome_WidgetWin_";
/// Hosts the windows of Store apps, whose own process only owns a child window.
const FRAME_HOST: &str = "ApplicationFrameHost";

const OWNERS: usize = 16;

/// This app's own, which no agent may use: it could give itself the person's OK.
static OWN_NAME: LazyLock<Option<String>> =
    LazyLock::new(|| std::env::current_exe().ok().map(|path| name(&path)));

pub(super) fn windows() -> Result<Vec<Window>, Error> {
    let handles = all();
    let focused = unsafe { GetForegroundWindow() };
    Ok(handles
        .into_iter()
        .filter(|&hwnd| is_app_window(hwnd))
        .filter_map(|hwnd| {
            let title = title(hwnd);
            (!title.is_empty()).then(|| {
                let app = app(hwnd).map_or_else(|| "Unknown app".into(), |path| called(&path));
                Window {
                    id: hwnd.0 as usize as u32,
                    app,
                    title,
                    focused: hwnd == focused,
                    minimized: unsafe { IsIconic(hwnd) }.as_bool(),
                }
            })
        })
        .collect())
}

pub(super) fn all() -> Vec<HWND> {
    let mut handles: Vec<HWND> = Vec::new();
    let _ = unsafe { EnumWindows(Some(collect), LPARAM(&raw mut handles as isize)) };
    handles
}

unsafe extern "system" fn collect(hwnd: HWND, into: LPARAM) -> BOOL {
    unsafe { (*(into.0 as *mut Vec<HWND>)).push(hwnd) };
    true.into()
}

pub(super) fn is_open(hwnd: HWND) -> bool {
    unsafe { IsWindow(Some(hwnd)) }.as_bool() && is_app_window(hwnd)
}

/// The menus, dialogs and other windows a window has open, topmost first.
pub(super) fn popups(owner: HWND) -> Vec<HWND> {
    let mut handles = all();
    handles.retain(|&hwnd| {
        // Clicks go through some, like drawn shadows.
        let through =
            unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32 & WS_EX_TRANSPARENT.0 != 0;
        hwnd != owner
            && unsafe { IsWindowVisible(hwnd) }.as_bool()
            && belongs_to(hwnd, owner)
            && !through
            && !is_cloaked(hwnd)
            && !is_off_limits(hwnd)
    });
    handles
}

pub(super) fn belongs_to(hwnd: HWND, owner: HWND) -> bool {
    std::iter::successors(Some(hwnd), |hwnd| {
        unsafe { GetWindow(*hwnd, GW_OWNER) }.ok()
    })
    .take(OWNERS)
    .any(|hwnd| hwnd == owner)
}

/// Suspended Store apps and windows on other desktops count as visible all the same.
pub(super) fn is_cloaked(hwnd: HWND) -> bool {
    attribute::<u32>(hwnd, DWMWA_CLOAKED).is_some_and(|cloaked| cloaked != 0)
}

fn is_app_window(hwnd: HWND) -> bool {
    let tool = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32 & WS_EX_TOOLWINDOW.0 != 0;
    unsafe { IsWindowVisible(hwnd) }.as_bool()
        && !tool
        && !is_cloaked(hwnd)
        && class(hwnd) != "Progman"
        && !is_off_limits(hwnd)
}

/// Counts as not there for agents.
pub(super) fn is_off_limits(hwnd: HWND) -> bool {
    is_own(hwnd) || apps::is_blocked(hwnd)
}

/// Another copy of it counts too.
fn is_own(hwnd: HWND) -> bool {
    let process = process(hwnd);
    process == std::process::id() || process_path(process).is_some_and(|path| is_own_program(&path))
}

pub(super) fn is_own_program(path: &Path) -> bool {
    (OWN_NAME.as_deref()).is_some_and(|own| name(path).eq_ignore_ascii_case(own))
}

pub(super) fn has_title_bar(hwnd: HWND) -> bool {
    let style = unsafe { GetWindowLongW(hwnd, GWL_STYLE) } as u32;
    style & WS_CAPTION.0 == WS_CAPTION.0
}

/// Without the invisible borders that Windows counts as part of a window.
pub(super) fn frame(hwnd: HWND) -> Option<RECT> {
    attribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS)
}

fn attribute<T: Default>(hwnd: HWND, attribute: DWMWINDOWATTRIBUTE) -> Option<T> {
    let mut value = T::default();
    unsafe {
        DwmGetWindowAttribute(
            hwnd,
            attribute,
            (&raw mut value).cast(),
            size_of::<T>() as u32,
        )
    }
    .ok()
    .map(|()| value)
}

pub(super) fn class(hwnd: HWND) -> String {
    let mut text = [0; 256];
    let length = unsafe { GetClassNameW(hwnd, &mut text) };
    String::from_utf16_lossy(&text[..length as usize])
}

pub(super) fn title(hwnd: HWND) -> String {
    let mut text = [0; 512];
    let length = unsafe { GetWindowTextW(hwnd, &mut text) };
    String::from_utf16_lossy(&text[..length as usize])
}

pub(super) fn app(hwnd: HWND) -> Option<PathBuf> {
    let host = process(hwnd);
    let path = process_path(host)?;
    if name(&path) != FRAME_HOST {
        return Some(path);
    }
    let mut children: Vec<HWND> = Vec::new();
    let _ = unsafe {
        EnumChildWindows(
            Some(hwnd),
            Some(collect),
            LPARAM(&raw mut children as isize),
        )
    };
    (children.into_iter().map(process))
        .find(|&process| process != host)
        .and_then(process_path)
}

/// Its app user model ID, which not every window has.
pub(super) fn app_id(hwnd: HWND) -> Option<String> {
    let own = || unsafe {
        let store: IPropertyStore = SHGetPropertyStoreForWindow(hwnd).ok()?;
        let id = store.GetValue(&PKEY_AppUserModel_ID).ok()?.to_string();
        (!id.is_empty()).then_some(id)
    };
    own().or_else(|| unsafe {
        let mut id = [0; 256];
        let mut length = id.len() as u32;
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process(hwnd)).ok()?;
        let read = GetApplicationUserModelId(handle, &mut length, Some(PWSTR(id.as_mut_ptr())));
        let _ = CloseHandle(handle);
        // The length counts the zero at the end.
        (read == ERROR_SUCCESS)
            .then(|| String::from_utf16_lossy(&id[..(length as usize).saturating_sub(1)]))
    })
}

fn process(hwnd: HWND) -> u32 {
    let mut process = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut process)) };
    process
}

fn name(path: &Path) -> String {
    path.file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

/// What a program calls itself, as its file is often named otherwise: Settings is
/// `SystemSettings.exe` and Helium `chrome.exe`.
pub(super) fn called(path: &Path) -> String {
    static CALLED: LazyLock<Mutex<HashMap<PathBuf, String>>> = LazyLock::new(Mutex::default);
    let mut known = CALLED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(called) = known.get(path) {
        return called.clone();
    }
    let called = description(path)
        .filter(|text| names::is_name(text))
        .unwrap_or_else(|| name(path));
    known.insert(path.to_owned(), called.clone());
    called
}

fn description(path: &Path) -> Option<String> {
    let path = HSTRING::from(path);
    let size = unsafe { GetFileVersionInfoSizeW(&path, None) };
    if size == 0 {
        return None;
    }
    let mut info = vec![0_u8; size as usize];
    unsafe { GetFileVersionInfoW(&path, None, size, info.as_mut_ptr().cast()) }.ok()?;
    let mut value: *mut c_void = std::ptr::null_mut();
    let mut length = 0;
    unsafe {
        let translation = w!("\\VarFileInfo\\Translation");
        let found = VerQueryValueW(info.as_ptr().cast(), translation, &mut value, &mut length);
        if !found.as_bool() || length < 4 {
            return None;
        }
        let [language, codepage] = value.cast::<[u16; 2]>().read_unaligned();
        let key = format!("\\StringFileInfo\\{language:04x}{codepage:04x}\\FileDescription");
        let key = HSTRING::from(key);
        let found = VerQueryValueW(info.as_ptr().cast(), &key, &mut value, &mut length);
        if !found.as_bool() || length == 0 {
            return None;
        }
        // The length may count the zero at the end.
        let text = std::slice::from_raw_parts(value.cast::<u16>(), length as usize);
        let end = text.iter().position(|&unit| unit == 0);
        let text = String::from_utf16_lossy(&text[..end.unwrap_or(text.len())]);
        Some(text.trim().to_owned())
    }
}

fn process_path(process: u32) -> Option<PathBuf> {
    let mut path = [0; 1024];
    let mut length = path.len() as u32;
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process).ok()?;
        let read = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &mut length,
        );
        let _ = CloseHandle(handle);
        read.ok()?;
    }
    Some(String::from_utf16_lossy(&path[..length as usize]).into())
}
