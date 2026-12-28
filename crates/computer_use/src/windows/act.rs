use std::{sync::mpsc, thread, time::Duration};

use windows::{
    Win32::{
        Foundation::{E_HANDLE, HWND, LPARAM, WPARAM},
        UI::{
            Accessibility::*,
            WindowsAndMessaging::{BN_CLICKED, GetDlgCtrlID, GetParent, PostMessageW, WM_COMMAND},
        },
    },
    core::{BSTR, Error as WinError, Interface, Result as WinResult},
};

use super::{Com, list};
use crate::{Direction, Error};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Outcome {
    Done,
    /// Sent, but the app hasn't returned from it.
    Busy,
}

const ANSWER_LIMIT: Duration = Duration::from_secs(2);
const SCROLL_PARENTS: usize = 12;

type Action = fn(&IUIAutomationElement) -> WinResult<()>;

/// How to click it through its app, which takes neither the mouse nor the focus.
#[expect(non_upper_case_globals)]
pub(super) fn click_action(element: &IUIAutomationElement) -> Option<Action> {
    // First, since an item's other actions are what a double click does.
    if let Some(item) =
        pattern::<IUIAutomationSelectionItemPattern>(element, UIA_SelectionItemPatternId)
    {
        let selected = unsafe { item.CurrentIsSelected() }.is_ok_and(|on| on.as_bool());
        if !selected {
            return Some(|element| unsafe {
                element
                    .GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(
                        UIA_SelectionItemPatternId,
                    )?
                    .Select()
            });
        }
    }
    // Before invoking, which classic checkboxes offer too without changing.
    if pattern::<IUIAutomationTogglePattern>(element, UIA_TogglePatternId).is_some() {
        return Some(|element| unsafe {
            element
                .GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)?
                .Toggle()
        });
    }
    if pattern::<IUIAutomationInvokePattern>(element, UIA_InvokePatternId).is_some() {
        if native_button(element).is_some() {
            return Some(press_native_button);
        }
        return Some(|element| unsafe {
            element
                .GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)?
                .Invoke()
        });
    }
    if let Some(menu) =
        pattern::<IUIAutomationExpandCollapsePattern>(element, UIA_ExpandCollapsePatternId)
    {
        match unsafe { menu.CurrentExpandCollapseState() } {
            Ok(ExpandCollapseState_LeafNode) | Err(_) => {}
            Ok(ExpandCollapseState_Expanded) => {
                return Some(|element| unsafe {
                    element
                        .GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(
                            UIA_ExpandCollapsePatternId,
                        )?
                        .Collapse()
                });
            }
            Ok(_) => {
                return Some(|element| unsafe {
                    element
                        .GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(
                            UIA_ExpandCollapsePatternId,
                        )?
                        .Expand()
                });
            }
        }
    }
    let legacy =
        pattern::<IUIAutomationLegacyIAccessiblePattern>(element, UIA_LegacyIAccessiblePatternId)?;
    let default = unsafe { legacy.CurrentDefaultAction() }.ok()?;
    if is_press(&default.to_string()) {
        return Some(|element| unsafe {
            element
                .GetCurrentPatternAs::<IUIAutomationLegacyIAccessiblePattern>(
                    UIA_LegacyIAccessiblePatternId,
                )?
                .DoDefaultAction()
        });
    }
    // An item that's already selected has nothing left to click.
    pattern::<IUIAutomationSelectionItemPattern>(element, UIA_SelectionItemPatternId)
        .map(|_| (|_| Ok(())) as Action)
}

/// Classic buttons are windows of their own.
fn native_button(element: &IUIAutomationElement) -> Option<HWND> {
    let hwnd = unsafe { element.CurrentNativeWindowHandle() }.ok()?;
    let button = !hwnd.is_invalid() && list::class(hwnd).to_ascii_lowercase().contains("button");
    button.then_some(hwnd)
}

/// Tells the button's parent that it was clicked, as the button would. `Invoke` returns only
/// when the click has been handled, so one that opens a dialog would keep us from reading the app
/// until the dialog closes.
fn press_native_button(element: &IUIAutomationElement) -> WinResult<()> {
    let button = native_button(element).ok_or_else(|| WinError::from_hresult(E_HANDLE))?;
    unsafe {
        let id = GetDlgCtrlID(button) as u16 as u32 | BN_CLICKED << 16;
        PostMessageW(
            Some(GetParent(button)?),
            WM_COMMAND,
            WPARAM(id as usize),
            LPARAM(button.0 as isize),
        )
    }
}

/// Chromium gives everything inside a link or button a default action that only points at it.
pub(super) fn is_press(default_action: &str) -> bool {
    !matches!(
        default_action
            .to_ascii_lowercase()
            .replace(' ', "")
            .as_str(),
        "" | "clickancestor"
    )
}

/// Runs an action on a thread of its own: an app that answers a click by opening a dialog may
/// not return until the dialog closes.
pub(super) fn bounded(element: &IUIAutomationElement, action: Action) -> Result<Outcome, Error> {
    // UI Automation's objects may be used from any thread of the multithreaded apartment.
    struct Shared(IUIAutomationElement);
    unsafe impl Send for Shared {}
    impl Shared {
        fn act(&self, action: Action) -> WinResult<()> {
            action(&self.0)
        }
    }

    let element = Shared(element.clone());
    let (answer, answered) = mpsc::channel();
    thread::Builder::new()
        .name("computer-use-action".into())
        .spawn(move || {
            let result = Com::init().and_then(|_com| {
                let element = element;
                Ok(element.act(action)?)
            });
            let _ = answer.send(result);
        })
        .map_err(|error| Error::Os(error.to_string()))?;
    match answered.recv_timeout(ANSWER_LIMIT) {
        Ok(result) => result.map(|()| Outcome::Done),
        Err(mpsc::RecvTimeoutError::Timeout) => Ok(Outcome::Busy),
        Err(mpsc::RecvTimeoutError::Disconnected) => Err(Error::Stopped),
    }
}

pub(super) fn editable(element: &IUIAutomationElement) -> bool {
    pattern::<IUIAutomationValuePattern>(element, UIA_ValuePatternId)
        .is_some_and(|value| unsafe { value.CurrentIsReadOnly() }.is_ok_and(|only| !only.as_bool()))
}

/// Whether the field took it.
pub(super) fn set_text(element: &IUIAutomationElement, text: &str) -> Result<bool, Error> {
    let value: IUIAutomationValuePattern =
        unsafe { element.GetCurrentPatternAs(UIA_ValuePatternId) }?;
    unsafe { value.SetValue(&BSTR::from(text)) }?;
    // Some fields take the call and ignore it. Passwords don't read back.
    let password = unsafe { element.CurrentIsPassword() }.is_ok_and(|yes| yes.as_bool());
    let plain = |text: &str| text.replace("\r\n", "\n").replace('\r', "\n");
    for _ in 0..10 {
        let now = unsafe { value.CurrentValue() }.map(|now| now.to_string());
        if password || now.is_ok_and(|now| plain(now.trim_end()) == plain(text.trim_end())) {
            return Ok(true);
        }
        thread::sleep(Duration::from_millis(50));
    }
    Ok(false)
}

/// The element itself or the closest one around it that scrolls.
pub(super) fn scroll_area(
    automation: &IUIAutomation,
    element: &IUIAutomationElement,
) -> Option<IUIAutomationScrollPattern> {
    let walker = unsafe { automation.ControlViewWalker() }.ok()?;
    let mut element = element.clone();
    for _ in 0..SCROLL_PARENTS {
        if let Some(area) = scrolls(&element) {
            return Some(area);
        }
        element = unsafe { walker.GetParentElement(&element) }.ok()?;
    }
    None
}

pub(super) fn scrolls(element: &IUIAutomationElement) -> Option<IUIAutomationScrollPattern> {
    let area = pattern::<IUIAutomationScrollPattern>(element, UIA_ScrollPatternId)?;
    let can = unsafe {
        let vertically = area.CurrentVerticallyScrollable();
        let horizontally = area.CurrentHorizontallyScrollable();
        [vertically, horizontally].map(|can| can.is_ok_and(|yes| yes.as_bool()))
    };
    can.contains(&true).then_some(area)
}

pub(super) fn scroll(area: &IUIAutomationScrollPattern, direction: Direction) -> Result<(), Error> {
    let position = || unsafe {
        (
            area.CurrentHorizontalScrollPercent().unwrap_or_default(),
            area.CurrentVerticalScrollPercent().unwrap_or_default(),
        )
    };
    let (none, back, on) = (
        ScrollAmount_NoAmount,
        ScrollAmount_LargeDecrement,
        ScrollAmount_LargeIncrement,
    );
    let (horizontal, vertical) = match direction {
        Direction::Up => (none, back),
        Direction::Down => (none, on),
        Direction::Left => (back, none),
        Direction::Right => (on, none),
    };
    let before = position();
    unsafe { area.Scroll(horizontal, vertical) }?;
    for _ in 0..10 {
        if position() != before {
            break;
        }
        thread::sleep(Duration::from_millis(30));
    }
    Ok(())
}

fn pattern<T: Interface>(element: &IUIAutomationElement, id: UIA_PATTERN_ID) -> Option<T> {
    unsafe { element.GetCurrentPatternAs(id) }.ok()
}
