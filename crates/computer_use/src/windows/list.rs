use std::path::Path;

use windows::{
    Win32::{
        Foundation::{CloseHandle, HWND, LPARAM, RECT},
        Graphics::Dwm::{
            DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DWMWINDOWATTRIBUTE, DwmGetWindowAttribute,
        },
        System::Threading::{
            OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        },
        UI::WindowsAndMessaging::{
            EnumChildWindows, EnumWindows, GWL_EXSTYLE, GetClassNameW, GetForegroundWindow,
            GetWindowLongW, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindow,
            IsWindowVisible, WS_EX_TOOLWINDOW,
        },
    },
    core::{BOOL, PWSTR},
};

use crate::{Error, Window};

/// Hosts the windows of Store apps, whose own process only owns a child window.
const FRAME_HOST: &str = "ApplicationFrameHost";

pub(super) fn windows() -> Result<Vec<Window>, Error> {
    let mut handles: Vec<HWND> = Vec::new();
    unsafe { EnumWindows(Some(collect), LPARAM(&raw mut handles as isize)) }?;
    let focused = unsafe { GetForegroundWindow() };
    Ok(handles
        .into_iter()
        .filter(|&hwnd| is_app_window(hwnd))
        .filter_map(|hwnd| {
            let title = title(hwnd);
            (!title.is_empty()).then(|| Window {
                id: hwnd.0 as usize as u32,
                app: app(hwnd),
                title,
                focused: hwnd == focused,
                minimized: unsafe { IsIconic(hwnd) }.as_bool(),
            })
        })
        .collect())
}

unsafe extern "system" fn collect(hwnd: HWND, into: LPARAM) -> BOOL {
    unsafe { (*(into.0 as *mut Vec<HWND>)).push(hwnd) };
    true.into()
}

pub(super) fn is_open(hwnd: HWND) -> bool {
    unsafe { IsWindow(Some(hwnd)) }.as_bool() && is_app_window(hwnd)
}

fn is_app_window(hwnd: HWND) -> bool {
    let tool = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32 & WS_EX_TOOLWINDOW.0 != 0;
    // Suspended Store apps and windows on other desktops are visible but cloaked.
    let cloaked = attribute::<u32>(hwnd, DWMWA_CLOAKED).is_some_and(|cloaked| cloaked != 0);
    unsafe { IsWindowVisible(hwnd) }.as_bool() && !tool && !cloaked && class(hwnd) != "Progman"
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

fn title(hwnd: HWND) -> String {
    let mut text = [0; 512];
    let length = unsafe { GetWindowTextW(hwnd, &mut text) };
    String::from_utf16_lossy(&text[..length as usize])
}

fn app(hwnd: HWND) -> String {
    let host = process(hwnd);
    let name = process_name(host).unwrap_or_default();
    if name != FRAME_HOST {
        return name;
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
        .and_then(process_name)
        .unwrap_or(name)
}

fn process(hwnd: HWND) -> u32 {
    let mut process = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut process)) };
    process
}

fn process_name(process: u32) -> Option<String> {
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
    let path = String::from_utf16_lossy(&path[..length as usize]);
    Some(Path::new(&path).file_stem()?.to_string_lossy().into_owned())
}
