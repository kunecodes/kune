use std::{
    collections::{HashMap, HashSet},
    sync::{LazyLock, Mutex, PoisonError},
    thread,
    time::{Duration, Instant},
};

use super::{
    area::Area,
    ax::{Attributes, Element, Value},
    list::Handle,
};
use crate::{
    Error,
    outline::{Node, signs},
};

const SETTLE_STEP: Duration = Duration::from_millis(300);
const SETTLE_LEAST: Duration = Duration::from_millis(900);
const SETTLE_LIMIT: Duration = Duration::from_secs(5);
/// Each element is asked for by itself, so a window with very many would take minutes.
const READ_LIMIT: Duration = Duration::from_secs(6);
const DEEPEST: usize = 100;
/// Not every window of Chromium's has a page.
const PAGE_LIMIT: Duration = Duration::from_secs(2);
const CHROMIUM_WITHIN: usize = 4;

/// Tells elements apart for as long as they're there. Lists reuse theirs for other rows, so an
/// item's name is part of it.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct Key {
    element: Element,
    item: Option<String>,
}

pub(super) struct Found {
    pub key: Key,
    pub element: Element,
    pub role: &'static str,
    pub name: String,
    is_page: bool,
    /// To know it by if it comes back as another element.
    pub sign: Option<u64>,
}

static ATTRIBUTES: LazyLock<Attributes> = LazyLock::new(|| {
    Attributes::new(&[
        "AXRole",
        "AXSubrole",
        "AXTitle",
        "AXDescription",
        "AXValue",
        "AXPlaceholderValue",
        "AXTitleUIElement",
        "AXEnabled",
        "AXFocused",
        "AXSelected",
        "AXExpanded",
        "AXPosition",
        "AXSize",
        "AXVisibleRows",
        "AXChildren",
    ])
});

pub(super) fn read(window: &Handle, first: bool) -> Result<(Node, Vec<Found>), Error> {
    if first {
        // Electron builds the page's tree only for who asks like this, Chrome once the app itself
        // was asked for its role.
        let app = Element::app(window.pid);
        let _ = app.set_flag("AXManualAccessibility", true);
        let _ = app.get("AXRole");
    }
    let start = Instant::now();
    let mut last = read_once(window)?;
    if !first || !is_chromium(window) {
        return Ok(last);
    }
    wake(window.pid);
    // The page comes a while later, and a fraction of it at first.
    loop {
        let has_page = last.1.iter().any(|found| found.is_page);
        let limit = if has_page { SETTLE_LIMIT } else { PAGE_LIMIT };
        if start.elapsed() >= limit {
            return Ok(last);
        }
        thread::sleep(SETTLE_STEP);
        let next = read_once(window)?;
        let settled = next.1.len() == last.1.len() && start.elapsed() >= SETTLE_LEAST;
        last = next;
        if settled && has_page {
            return Ok(last);
        }
    }
}

pub(super) fn is_chromium(window: &Handle) -> bool {
    let children = window.element.get("AXChildren").map(|all| all.elements());
    (children.unwrap_or_default().iter().take(CHROMIUM_WITHIN))
        .any(|child| child.get("ChromeAXNodeId").is_ok())
}

/// Whether all of it is drawn by the app itself, like GPUI's and games', which say nothing to
/// accessibility.
pub(super) fn draws_itself(window: &Handle) -> bool {
    let children = window.element.get("AXChildren").map(|all| all.elements());
    (children.unwrap_or_default().iter())
        .all(|child| matches!(child.role().as_str(), "AXButton" | "AXStaticText"))
}

/// Since when each app built on Chromium has been told that its pages are being used.
static WOKEN: LazyLock<Mutex<HashMap<i32, Instant>>> = LazyLock::new(Mutex::default);
/// Chrome waits two seconds before it goes along.
const WAKING: Duration = Duration::from_millis(2300);

/// Without this Chrome's pages can be read, but lose every press without a word.
fn wake(pid: i32) {
    // Chrome says that it failed, but does it.
    let _ = Element::app(pid).set_flag("AXEnhancedUserInterface", true);
    let mut woken = WOKEN.lock().unwrap_or_else(PoisonError::into_inner);
    woken.entry(pid).or_insert_with(Instant::now);
}

/// Waits until the page an element is in takes presses.
pub(super) fn wait_awake(element: &Element) {
    let Some(pid) = element.pid().filter(|_| is_web(element)) else {
        return;
    };
    let since = {
        let woken = WOKEN.lock().unwrap_or_else(PoisonError::into_inner);
        woken.get(&pid).copied()
    };
    if let Some(left) = since.and_then(|since| WAKING.checked_sub(since.elapsed())) {
        thread::sleep(left);
    }
}

/// Whether a press reaches it right now. Chrome doesn't know yet that its pages are used if the
/// agent has only seen them.
pub(super) fn is_awake(element: &Element) -> bool {
    if element.get("ChromeAXNodeId").is_err() || !is_web(element) {
        return true;
    }
    let woken = WOKEN.lock().unwrap_or_else(PoisonError::into_inner);
    (element.pid().and_then(|pid| woken.get(&pid))).is_some_and(|since| since.elapsed() >= WAKING)
}

pub(super) fn is_web(element: &Element) -> bool {
    element.up().any(|element| element.role() == "AXWebArea")
}

fn read_once(window: &Handle) -> Result<(Node, Vec<Found>), Error> {
    let mut reading = Reading {
        found: Vec::new(),
        seen: HashSet::new(),
        until: Instant::now() + READ_LIMIT,
    };
    let node = reading.node(window.element.clone(), window.area, 0)?;
    let signs = signs(&node, reading.found.len());
    for (found, sign) in reading.found.iter_mut().zip(signs) {
        found.sign = sign;
    }
    Ok((node, reading.found))
}

struct Reading {
    found: Vec<Found>,
    seen: HashSet<Element>,
    until: Instant,
}

impl Reading {
    /// `view` is the part of the screen that what's around it shows in.
    fn node(&mut self, element: Element, view: Area, depth: usize) -> Result<Node, Error> {
        let values = element.all(&ATTRIBUTES)?;
        let mut values = values.into_iter();
        let mut next = || values.next().flatten();
        let text = |value: Option<Value>| value.and_then(|value| value.text()).unwrap_or_default();
        let flag = |value: Option<Value>| value.and_then(|value| value.flag());

        let (own_role, subrole) = (text(next()), text(next()));
        let (title, description) = (text(next()), text(next()));
        let own_value = next();
        let placeholder = text(next());
        let label = next().and_then(|label| label.element());
        let enabled = flag(next()) != Some(false);
        let focused = flag(next()) == Some(true);
        let selected = flag(next()) == Some(true);
        let expanded = flag(next());
        let at = next().and_then(|at| at.point());
        let size = next().and_then(|size| size.size());
        let rows = next();
        let children = next();

        let role = role(&own_role, &subrole);
        let actions = element.actions();
        let can = |action: &str| actions.iter().any(|own| own == action);
        let password = subrole == "AXSecureTextField";
        let shown = own_value.as_ref().and_then(|value| match value.text() {
            Some(text) => Some(text),
            None if matches!(role, "slider" | "progress" | "spinner") => {
                Some(value.number()?.to_string())
            }
            None => None,
        });
        let name = pick_name(
            role,
            &subrole,
            title,
            description,
            label.as_ref(),
            shown.as_deref(),
            placeholder,
        );

        let toggles = matches!(role, "checkbox" | "radio");
        let on = own_value.as_ref().and_then(Value::flag);
        let mut states = Vec::new();
        for (is, state) in [
            (!enabled, "disabled"),
            (password, "password"),
            (toggles && on == Some(true), "on"),
            (toggles && on == Some(false), "off"),
            (selected || role == "tab" && on == Some(true), "selected"),
            (expanded == Some(true), "expanded"),
            // Chrome says so of everything, also of what can't expand.
            (
                expanded == Some(false) && element.has("AXExpanded"),
                "collapsed",
            ),
        ] {
            if is {
                states.push(state);
            }
        }

        let area = match (at, size) {
            (Some(at), Some(size)) => Area::new(at, size),
            _ => Area::default(),
        };
        // It may reach out of its window.
        let part = match role {
            "menu" => area,
            _ => area.within(&view),
        };
        let writable = matches!(role, "field" | "document" | "combobox")
            && own_role != "AXWebArea"
            && element.settable("AXValue");
        let is_item = matches!(role, "item" | "treeitem");
        let mut node = Node {
            role,
            value: shown.filter(|value| !password && !value.trim().is_empty() && *value != name),
            states,
            clickable: can("AXPress")
                || can("AXPick")
                || is_item && element.settable("AXSelected")
                // Electron doesn't say what can be pressed.
                || matches!(role, "button" | "checkbox" | "radio" | "link" | "tab" | "menuitem"),
            editable: writable,
            scrollable: own_role == "AXWebArea",
            typable: writable,
            focused,
            offscreen: part.is_empty(),
            element: self.found.len(),
            name: name.clone(),
            children: Vec::new(),
        };
        self.found.push(Found {
            key: Key {
                element: element.clone(),
                item: (is_item || role == "tab").then(|| name.clone()),
            },
            element,
            role,
            name,
            is_page: own_role == "AXWebArea",
            sign: None,
        });

        if depth >= DEEPEST || Instant::now() >= self.until {
            return Ok(node);
        }
        // Only the rows that show, as tables can have thousands.
        let children = match rows.map(|rows| rows.elements()) {
            Some(rows) if !rows.is_empty() => rows,
            _ => children
                .map(|children| children.elements())
                .unwrap_or_default(),
        };
        let scrolls = own_role == "AXScrollArea";
        let clips = matches!(
            own_role.as_str(),
            "AXScrollArea" | "AXWebArea" | "AXWindow" | "AXMenu"
        );
        // Menus and popovers of something inside may reach out of it.
        let view = if clips && !part.is_empty() {
            part
        } else {
            view
        };
        for child in children {
            // Some apps have elements in more than one place.
            if !self.seen.insert(child.clone()) {
                continue;
            }
            // One may be gone by now.
            match self.node(child, view, depth + 1) {
                // It has one only while there's more than fits.
                // Of a menu item that isn't open.
                Ok(child) if child.role == "menu" && child.offscreen => {}
                // A line between menu items.
                Ok(child) if child.role == "menuitem" && child.name.is_empty() => {}
                Ok(child) if scrolls && child.role == "scrollbar" => node.scrollable = true,
                Ok(child) => node.children.push(child),
                Err(error @ Error::NotResponding) => return Err(error),
                Err(_) => {}
            }
        }
        Ok(node)
    }
}

fn pick_name(
    role: &str,
    subrole: &str,
    title: String,
    description: String,
    label: Option<&Element>,
    value: Option<&str>,
    placeholder: String,
) -> String {
    let label = || label.map(named).unwrap_or_default();
    // It repeats what the menu was opened on, even all of a text.
    if role == "menu" {
        return String::new();
    }
    let last = || match role {
        "text" => value.unwrap_or_default().to_owned(),
        "button" => match subrole {
            "AXCloseButton" => "Close",
            "AXMinimizeButton" => "Minimize",
            "AXZoomButton" | "AXFullScreenButton" => "Zoom",
            _ => "",
        }
        .to_owned(),
        _ => placeholder.clone(),
    };
    let is_name = |name: &String| !name.trim().is_empty();
    (Some(title).filter(is_name))
        .or_else(|| Some(description).filter(is_name))
        .or_else(|| Some(label()).filter(is_name))
        .or_else(|| Some(last()).filter(is_name))
        .unwrap_or_default()
}

/// What an element is called now, by the same rules as when it's read.
pub(super) fn name(element: &Element) -> Result<String, Error> {
    let own_role = element.get("AXRole")?.text().unwrap_or_default();
    let text = |attribute| element.text(attribute).unwrap_or_default();
    let subrole = text("AXSubrole");
    let role = role(&own_role, &subrole);
    let label = element
        .get("AXTitleUIElement")
        .ok()
        .and_then(|label| label.element());
    Ok(pick_name(
        role,
        &subrole,
        text("AXTitle"),
        text("AXDescription"),
        label.as_ref(),
        element.text("AXValue").as_deref(),
        text("AXPlaceholderValue"),
    ))
}

/// The text of what labels something.
fn named(label: &Element) -> String {
    (label.text("AXValue"))
        .or_else(|| label.text("AXTitle"))
        .unwrap_or_default()
}

pub(super) fn role(role: &str, subrole: &str) -> &'static str {
    match (role, subrole) {
        (_, "AXTabButton") => "tab",
        (_, "AXSwitch" | "AXToggle") | ("AXCheckBox", _) => "checkbox",
        ("AXButton" | "AXPopUpButton" | "AXMenuButton" | "AXDisclosureTriangle", _) => "button",
        ("AXRadioButton", _) => "radio",
        ("AXComboBox", _) => "combobox",
        ("AXTextField", _) => "field",
        ("AXTextArea" | "AXWebArea", _) => "document",
        ("AXLink", _) => "link",
        ("AXImage", _) => "image",
        ("AXRow", "AXOutlineRow") => "treeitem",
        ("AXRow", _) => "item",
        ("AXList", _) => "list",
        ("AXTable" | "AXGrid", _) => "table",
        ("AXOutline" | "AXBrowser", _) => "tree",
        ("AXMenu" | "AXMenuBar", _) => "menu",
        ("AXMenuItem" | "AXMenuBarItem", _) => "menuitem",
        ("AXProgressIndicator" | "AXBusyIndicator" | "AXLevelIndicator", _) => "progress",
        ("AXScrollBar", _) => "scrollbar",
        ("AXSlider", _) => "slider",
        ("AXIncrementor", _) => "spinner",
        ("AXTabGroup", _) => "tabs",
        ("AXStaticText", _) => "text",
        ("AXHeading", _) => "header",
        ("AXToolbar", _) => "toolbar",
        ("AXWindow" | "AXSheet" | "AXDrawer" | "AXPopover", _) => "window",
        _ => "group",
    }
}
