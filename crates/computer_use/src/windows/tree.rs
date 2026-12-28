use std::{
    collections::HashSet,
    thread,
    time::{Duration, Instant},
};

use windows::{
    Win32::{
        Foundation::{HWND, POINT, RECT},
        System::{
            Ole::{
                SafeArrayAccessData, SafeArrayDestroy, SafeArrayGetLBound, SafeArrayGetUBound,
                SafeArrayUnaccessData,
            },
            Variant::VARIANT,
        },
        UI::Accessibility::*,
    },
    core::BSTR,
};

use super::{capture, list};
use crate::{
    Error,
    outline::{Node, signs},
};

const SETTLE_STEP: Duration = Duration::from_millis(300);
const SETTLE_LEAST: Duration = Duration::from_millis(1200);
const SETTLE_LIMIT: Duration = Duration::from_secs(5);

/// Read in one go with the whole tree: a call per property would take seconds.
const PROPERTIES: &[UIA_PROPERTY_ID] = &[
    UIA_ControlTypePropertyId,
    UIA_NamePropertyId,
    UIA_NativeWindowHandlePropertyId,
    UIA_IsEnabledPropertyId,
    UIA_BoundingRectanglePropertyId,
    UIA_IsOffscreenPropertyId,
    UIA_IsPasswordPropertyId,
    UIA_HasKeyboardFocusPropertyId,
    UIA_IsKeyboardFocusablePropertyId,
    UIA_IsInvokePatternAvailablePropertyId,
    UIA_IsTogglePatternAvailablePropertyId,
    UIA_IsExpandCollapsePatternAvailablePropertyId,
    UIA_IsSelectionItemPatternAvailablePropertyId,
    UIA_IsValuePatternAvailablePropertyId,
    UIA_IsScrollPatternAvailablePropertyId,
    UIA_ToggleToggleStatePropertyId,
    UIA_ExpandCollapseExpandCollapseStatePropertyId,
    UIA_SelectionItemIsSelectedPropertyId,
    UIA_ValueValuePropertyId,
    UIA_ValueIsReadOnlyPropertyId,
    UIA_ScrollHorizontallyScrollablePropertyId,
    UIA_ScrollVerticallyScrollablePropertyId,
    UIA_LegacyIAccessibleDefaultActionPropertyId,
];

/// Tells elements apart for as long as they're there. Lists reuse theirs for other rows, so an
/// item's name is part of it.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct Key {
    id: Vec<i32>,
    item: Option<String>,
}

pub(super) struct Found {
    pub key: Key,
    pub host: HWND,
    pub element: IUIAutomationElement,
    pub role: &'static str,
    pub name: String,
    pub area: RECT,
    /// To know it by if it comes back as another element.
    pub sign: Option<u64>,
}

/// The elements at a point, innermost first.
pub(super) fn at(
    automation: &IUIAutomation,
    hwnd: HWND,
    first: bool,
    at: POINT,
) -> Result<impl Iterator<Item = IUIAutomationElement>, Error> {
    let (_, found) = read(automation, hwnd, first)?;
    Ok((found.into_iter().rev())
        .filter(move |found| capture::contains(&found.area, at.x, at.y))
        .map(|found| found.element))
}

pub(super) fn read(
    automation: &IUIAutomation,
    hwnd: HWND,
    first: bool,
) -> Result<(Node, Vec<Found>), Error> {
    // Chromium builds its tree only once someone asks, and first shows a fraction of it.
    let settles = first && list::class(hwnd).starts_with(list::CHROMIUM);
    let start = Instant::now();
    let mut last = read_once(automation, hwnd)?;
    while settles && start.elapsed() < SETTLE_LIMIT {
        thread::sleep(SETTLE_STEP);
        let next = read_once(automation, hwnd)?;
        let settled = next.1.len() == last.1.len() && start.elapsed() >= SETTLE_LEAST;
        last = next;
        if settled {
            break;
        }
    }
    Ok(last)
}

fn read_once(automation: &IUIAutomation, hwnd: HWND) -> Result<(Node, Vec<Found>), Error> {
    let root = unsafe {
        let cache = automation.CreateCacheRequest()?;
        for property in PROPERTIES {
            cache.AddProperty(*property)?;
        }
        cache.SetTreeScope(TreeScope_Subtree)?;
        cache.SetTreeFilter(&automation.ControlViewCondition()?)?;
        automation.ElementFromHandleBuildCache(hwnd, &cache)?
    };
    let mut reading = Reading::default();
    let node = reading.node(root, hwnd, vec![0]);
    let signs = signs(&node, reading.found.len());
    for (found, sign) in reading.found.iter_mut().zip(signs) {
        found.sign = sign;
    }
    Ok((node, reading.found))
}

#[derive(Default)]
struct Reading {
    found: Vec<Found>,
    ids: HashSet<Vec<i32>>,
}

impl Reading {
    #[expect(non_upper_case_globals)]
    /// `place` stands in for the ID of an element that has none of its own: its parent's, and
    /// where in it.
    fn node(&mut self, element: IUIAutomationElement, host: HWND, place: Vec<i32>) -> Node {
        let flag = |property| {
            get(&element, property).is_some_and(|value| bool::try_from(&value).unwrap_or(false))
        };
        let number =
            |property| get(&element, property).and_then(|value| i32::try_from(&value).ok());
        let text = |property| {
            get(&element, property)
                .and_then(|value| BSTR::try_from(&value).ok())
                .map(|text| text.to_string())
                .unwrap_or_default()
        };

        let role = role(number(UIA_ControlTypePropertyId).unwrap_or_default());
        let name = text(UIA_NamePropertyId);
        let password = flag(UIA_IsPasswordPropertyId);
        // A title bar has its window's title for a value, and says it can be set.
        let has_value = role != "titlebar" && flag(UIA_IsValuePatternAvailablePropertyId);
        let toggles = flag(UIA_IsTogglePatternAvailablePropertyId);
        let expands = flag(UIA_IsExpandCollapsePatternAvailablePropertyId);
        let selects = flag(UIA_IsSelectionItemPatternAvailablePropertyId);

        let expanded = expands
            .then(|| number(UIA_ExpandCollapseExpandCollapseStatePropertyId))
            .flatten()
            .map(ExpandCollapseState);
        let mut states = Vec::new();
        for (on, state) in [
            (!flag(UIA_IsEnabledPropertyId), "disabled"),
            (password, "password"),
            (
                toggles && number(UIA_ToggleToggleStatePropertyId) == Some(ToggleState_On.0),
                "on",
            ),
            (
                toggles && number(UIA_ToggleToggleStatePropertyId) == Some(ToggleState_Off.0),
                "off",
            ),
            (
                selects && flag(UIA_SelectionItemIsSelectedPropertyId),
                "selected",
            ),
            (expanded == Some(ExpandCollapseState_Expanded), "expanded"),
            (expanded == Some(ExpandCollapseState_Collapsed), "collapsed"),
        ] {
            if on {
                states.push(state);
            }
        }

        let value = (has_value && !password)
            .then(|| text(UIA_ValueValuePropertyId))
            .filter(|value| !value.is_empty() && *value != name);
        let opens = matches!(
            expanded,
            Some(
                ExpandCollapseState_Expanded
                    | ExpandCollapseState_Collapsed
                    | ExpandCollapseState_PartiallyExpanded
            )
        );
        let mut node = Node {
            role,
            value,
            states,
            clickable: flag(UIA_IsInvokePatternAvailablePropertyId)
                || toggles
                || selects
                || opens
                || role != "window"
                    && super::act::is_press(&text(UIA_LegacyIAccessibleDefaultActionPropertyId)),
            editable: has_value && !flag(UIA_ValueIsReadOnlyPropertyId),
            scrollable: flag(UIA_IsScrollPatternAvailablePropertyId)
                && (flag(UIA_ScrollHorizontallyScrollablePropertyId)
                    || flag(UIA_ScrollVerticallyScrollablePropertyId)),
            typable: matches!(role, "field" | "document")
                && flag(UIA_IsKeyboardFocusablePropertyId)
                && !(has_value && flag(UIA_ValueIsReadOnlyPropertyId)),
            focused: flag(UIA_HasKeyboardFocusPropertyId),
            offscreen: flag(UIA_IsOffscreenPropertyId),
            element: self.found.len(),
            name: name.clone(),
            children: Vec::new(),
        };
        // An error here means there are none.
        let children = unsafe { element.GetCachedChildren() }.ok();
        let mut id = runtime_id(&element);
        if id.is_empty() || !self.ids.insert(id.clone()) {
            id = place;
        }
        let area = unsafe { element.CachedBoundingRectangle() }.unwrap_or_default();
        let own = unsafe { element.CachedNativeWindowHandle() }.unwrap_or_default();
        let host = if own.is_invalid() { host } else { own };
        self.found.push(Found {
            key: Key {
                id: id.clone(),
                item: matches!(role, "item" | "treeitem" | "tab").then(|| name.clone()),
            },
            host,
            element,
            role,
            name,
            area,
            sign: None,
        });
        if let Some(children) = children {
            let count = unsafe { children.Length() }.unwrap_or_default();
            node.children = (0..count)
                .filter_map(|index| Some((index, unsafe { children.GetElement(index) }.ok()?)))
                .map(|(index, child)| {
                    self.node(child, host, [id.as_slice(), &[-1, index]].concat())
                })
                // The list itself scrolls.
                .filter(|child| !(node.scrollable && child.role == "scrollbar"))
                .collect();
        }
        node
    }
}

fn runtime_id(element: &IUIAutomationElement) -> Vec<i32> {
    let read = || -> windows::core::Result<Vec<i32>> {
        unsafe {
            let array = element.GetRuntimeId()?;
            if array.is_null() {
                return Ok(Vec::new());
            }
            let count = SafeArrayGetUBound(array, 1)? - SafeArrayGetLBound(array, 1)? + 1;
            let mut data = std::ptr::null_mut();
            SafeArrayAccessData(array, &mut data)?;
            let id = std::slice::from_raw_parts(data.cast(), count.max(0) as usize).to_vec();
            SafeArrayUnaccessData(array)?;
            SafeArrayDestroy(array)?;
            Ok(id)
        }
    };
    read().unwrap_or_default()
}

fn get(element: &IUIAutomationElement, property: UIA_PROPERTY_ID) -> Option<VARIANT> {
    unsafe { element.GetCachedPropertyValue(property) }.ok()
}

#[expect(non_upper_case_globals)]
fn role(control_type: i32) -> &'static str {
    match UIA_CONTROLTYPE_ID(control_type) {
        UIA_ButtonControlTypeId | UIA_SplitButtonControlTypeId => "button",
        UIA_CheckBoxControlTypeId => "checkbox",
        UIA_ComboBoxControlTypeId => "combobox",
        UIA_EditControlTypeId => "field",
        UIA_HyperlinkControlTypeId => "link",
        UIA_ImageControlTypeId => "image",
        UIA_ListItemControlTypeId | UIA_DataItemControlTypeId => "item",
        UIA_ListControlTypeId | UIA_DataGridControlTypeId => "list",
        UIA_MenuControlTypeId | UIA_MenuBarControlTypeId => "menu",
        UIA_MenuItemControlTypeId => "menuitem",
        UIA_ProgressBarControlTypeId => "progress",
        UIA_RadioButtonControlTypeId => "radio",
        UIA_ScrollBarControlTypeId => "scrollbar",
        UIA_SliderControlTypeId => "slider",
        UIA_SpinnerControlTypeId => "spinner",
        UIA_StatusBarControlTypeId => "status",
        UIA_TabControlTypeId => "tabs",
        UIA_TabItemControlTypeId => "tab",
        UIA_TextControlTypeId => "text",
        UIA_TitleBarControlTypeId => "titlebar",
        UIA_ToolBarControlTypeId => "toolbar",
        UIA_TreeControlTypeId => "tree",
        UIA_TreeItemControlTypeId => "treeitem",
        UIA_DocumentControlTypeId => "document",
        UIA_WindowControlTypeId => "window",
        UIA_TableControlTypeId => "table",
        UIA_HeaderControlTypeId | UIA_HeaderItemControlTypeId => "header",
        _ => "group",
    }
}
