mod act;
mod capture;
mod cursor;
mod keyboard;
mod list;
mod paint;
mod title;
mod tree;

use std::{
    collections::{HashMap, HashSet},
    fmt::Write,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use windows::Win32::{
    Foundation::{E_ACCESSDENIED, HWND, RECT},
    System::Com::{
        CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    },
    UI::{
        Accessibility::{
            CUIAutomation8, IUIAutomation, IUIAutomation2, IUIAutomationElement,
            IUIAutomationValuePattern, UIA_E_TIMEOUT, UIA_ValuePatternId,
        },
        HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext},
        Input::KeyboardAndMouse::IsWindowEnabled,
        WindowsAndMessaging::{
            GA_ROOT, GetAncestor, GetLastActivePopup, IsIconic, SMTO_ABORTIFHUNG,
            SendMessageTimeoutW, WM_NULL,
        },
    },
};

use windows::core::HRESULT;

use crate::{
    Action, CursorStyle, Error, Report, Screenshot, Stop, Target, Title, Window,
    motion::Point,
    outline::{Outline, changes, outline, quoted},
};
use act::Outcome;
pub(crate) use cursor::Cursor;
use keyboard::Keyboard;

const PUMP_TIMEOUT_MS: u32 = 1500;
const ENABLE_LIMIT: Duration = Duration::from_millis(500);
/// How long an element gets to take the focus.
const FOCUS_LIMIT: Duration = Duration::from_millis(400);
const FOCUS_PARENTS: usize = 12;
const SETTLE_STEP: Duration = Duration::from_millis(40);
/// How long an action gets to change something before it counts as changing nothing.
const REACT_LIMIT: Duration = Duration::from_millis(300);
/// Some windows never stop: videos, clocks.
const SETTLE_LIMIT: Duration = Duration::from_millis(900);
/// Reading a window that takes this long isn't worth repeating.
const SLOW_READING: Duration = Duration::from_millis(400);
const UIA_TIMEOUT: HRESULT = HRESULT(UIA_E_TIMEOUT as i32);

pub(crate) struct Worker {
    automation: IUIAutomation,
    cursor: Cursor,
    stopped: Arc<AtomicBool>,
    pages: HashMap<u32, Page>,
    seen: HashMap<u32, Seen>,
    next_number: u32,
    // Last, so COM outlives what's above.
    _com: Com,
}

/// What an agent knows of a window.
#[derive(Default)]
struct Page {
    numbers: HashMap<tree::Key, u32>,
    told: Outline,
}

struct Seen {
    element: IUIAutomationElement,
    role: &'static str,
    /// As the agent last read it.
    name: String,
    window: u32,
    /// The window it's really in: a dialog's elements are read with those of its owner.
    host: HWND,
}

impl Worker {
    pub fn new(style: CursorStyle, stopped: Arc<AtomicBool>) -> Result<Self, Error> {
        // Everything here is in physical pixels, whatever the process is set to.
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        let com = Com::init()?;
        // `CUIAutomation8`, since the older object can't time out on an app that hangs.
        let automation: IUIAutomation2 =
            unsafe { CoCreateInstance(&CUIAutomation8, None, CLSCTX_ALL) }?;
        unsafe {
            // On by default, and then every action would bring its app to the front.
            automation.SetAutoSetFocus(false)?;
            automation.SetConnectionTimeout(2000)?;
            automation.SetTransactionTimeout(10_000)?;
        }
        Ok(Self {
            automation: automation.into(),
            cursor: Cursor::new(style)?,
            stopped,
            pages: HashMap::new(),
            seen: HashMap::new(),
            next_number: 1,
            _com: com,
        })
    }

    pub fn cursor(&self) -> Cursor {
        self.cursor.clone()
    }

    pub fn going(&self) -> Result<(), Error> {
        match self.stopped.load(Ordering::SeqCst) {
            true => Err(Error::Cancelled),
            false => Ok(()),
        }
    }

    pub fn windows(&self) -> Result<Vec<Window>, Error> {
        list::windows()
    }

    pub fn read(&mut self, window: u32) -> Result<String, Error> {
        self.cursor.show();
        let closed: Vec<_> = (self.pages.keys().copied())
            .filter(|window| !list::is_open(hwnd(*window)))
            .collect();
        for window in closed {
            self.forget(window);
        }
        let (outline, found) = self.look(window)?;
        if outline.lines.is_empty() {
            return Err(Error::Empty);
        }
        let text = outline.to_string();
        self.tell(window, outline, found);
        Ok(text)
    }

    pub fn screenshot(&self, window: u32) -> Result<Screenshot, Error> {
        self.cursor.show();
        capture::window(ready(window)?)
    }

    /// Elements that are gone are left out: acting on them says so. A window that can't be told
    /// about is an error instead, since whether to type in it is decided by this.
    pub fn targeted(&self, targets: &[Target]) -> Result<Vec<Window>, Error> {
        let ids: Vec<u32> = (targets.iter())
            .filter_map(|target| match target {
                Target::Element(reference) => Some(self.seen(reference).ok()?.window),
                Target::Window(window) => Some(*window),
            })
            .collect();
        let mut windows = list::windows()?;
        if let Some(gone) = (ids.iter()).find(|id| !windows.iter().any(|w| w.id == **id)) {
            return Err(Error::NoWindow(*gone));
        }
        windows.retain(|window| ids.contains(&window.id));
        Ok(windows)
    }

    pub fn act(&mut self, actions: Vec<Action>) -> Result<Report, Error> {
        let before = list::windows()?;
        let mut done = 0;
        let mut stopped = None;
        let mut windows = Vec::new();
        let mut keyboard = None;
        for action in &actions {
            match self.step(action, done > 0, &mut keyboard) {
                Ok((window, outcome)) => {
                    done += 1;
                    if !windows.contains(&window) {
                        windows.push(window);
                    }
                    if outcome == Outcome::Busy {
                        stopped = Some(Stop::Busy);
                        break;
                    }
                }
                Err(error) => {
                    stopped = Some(Stop::Failed(error));
                    break;
                }
            }
        }

        drop(keyboard);

        let mut changes = String::new();
        // An app that's busy with a click can't be read.
        if !matches!(stopped, Some(Stop::Busy | Stop::Failed(Error::Cancelled))) {
            for &window in &windows {
                match self.settle(window) {
                    Ok(changed) => changes.push_str(&changed),
                    Err(Error::NoWindow(_)) => {
                        self.forget(window);
                        let _ = writeln!(changes, "Window {window} closed.");
                    }
                    Err(error) => {
                        let _ = writeln!(changes, "Couldn't read the window after that: {error}.");
                    }
                }
            }
        }
        let mut apps: Vec<String> = Vec::new();
        for window in before.iter().filter(|window| windows.contains(&window.id)) {
            if !apps.contains(&window.app) {
                apps.push(window.app.clone());
            }
        }
        let mut new_windows = if done > 0 {
            list::windows()?
        } else {
            Vec::new()
        };
        new_windows.retain(|new| !before.iter().any(|window| window.id == new.id));
        Ok(Report {
            done,
            stopped,
            apps,
            changes,
            new_windows,
        })
    }

    fn step(
        &self,
        action: &Action,
        quick: bool,
        keyboard: &mut Option<Keyboard>,
    ) -> Result<(u32, Outcome), Error> {
        let reference = match action {
            Action::Click { element }
            | Action::SetText { element, .. }
            | Action::Scroll { element, .. } => element,
            Action::Type { into, .. } | Action::Press { into, .. } => {
                let window = self.send_keys(action, into, quick, keyboard)?;
                return Ok((window, Outcome::Done));
            }
        };
        *keyboard = None;
        // What the last action does can take a moment to enable the next one's element.
        self.going()?;
        let patience = Instant::now() + if quick { ENABLE_LIMIT } else { Duration::ZERO };
        let seen = loop {
            match self.find(reference) {
                Err(Error::Disabled(_)) if Instant::now() < patience => {
                    thread::sleep(SETTLE_STEP);
                    self.going()?;
                }
                found => break found?,
            }
        };
        let element = &seen.element;
        let outcome = match action {
            Action::Click { .. } => {
                let press =
                    act::click_action(element).ok_or_else(|| unable(reference, seen, "clicked"))?;
                self.go_to(seen, quick)?;
                self.unblocked(reference, seen)?;
                let outcome = act::bounded(element, press);
                self.cursor.press();
                outcome?
            }
            Action::SetText { text, .. } => {
                if !act::editable(element) {
                    return Err(unable(reference, seen, "written in"));
                }
                self.go_to(seen, quick)?;
                self.unblocked(reference, seen)?;
                self.cursor.press();
                if !act::set_text(element, text)? {
                    return Err(Error::Ignored(describe(reference, seen)));
                }
                Outcome::Done
            }
            Action::Scroll { direction, .. } => {
                let area = act::scroll_area(&self.automation, element)
                    .ok_or_else(|| unable(reference, seen, "scrolled"))?;
                self.go_to(seen, quick)?;
                act::scroll(&area, *direction)?;
                Outcome::Done
            }
            Action::Type { .. } | Action::Press { .. } => unreachable!("sent above"),
        };
        Ok((seen.window, outcome))
    }

    /// Taking the keyboard only for the first of several in a row.
    fn send_keys(
        &self,
        action: &Action,
        into: &Target,
        quick: bool,
        keyboard: &mut Option<Keyboard>,
    ) -> Result<u32, Error> {
        self.going()?;
        let (window, target) = match into {
            Target::Element(reference) => {
                let seen = self.find(reference)?;
                if !unsafe { seen.element.CurrentIsKeyboardFocusable() }?.as_bool() {
                    return Err(Error::NoKeys(describe(reference, seen)));
                }
                self.go_to(seen, quick)?;
                self.unblocked(reference, seen)?;
                (seen.window, unsafe { GetAncestor(seen.host, GA_ROOT) })
            }
            // Its dialog, if one is open.
            Target::Window(window) => (*window, unsafe { GetLastActivePopup(ready(*window)?) }),
        };
        let going = || self.going();
        let keyboard = match keyboard {
            Some(taken) if taken.is_for(target) => {
                taken.bring(target)?;
                taken
            }
            _ => {
                // The focus goes back first, or this would count as where to return to.
                *keyboard = None;
                let taken = Keyboard::take(target, &going, &|| {
                    self.cursor.set_title(Some(Title {
                        text: "Waiting to type".into(),
                        waiting: true,
                    }));
                });
                self.cursor.set_title(None);
                keyboard.insert(taken?)
            }
        };
        if let Target::Element(reference) = into {
            self.focus(reference, self.seen(reference)?)?;
            self.cursor.press();
        }
        match action {
            Action::Type { text, .. } => keyboard.write(text, &|| self.focused_text(), &going)?,
            Action::Press { keys, .. } => keyboard.press(&keys.0, &going)?,
            _ => {}
        }
        Ok(window)
    }

    /// Fails unless the element, or something in it, really has the focus.
    fn focus(&self, reference: &str, seen: &Seen) -> Result<(), Error> {
        let start = Instant::now();
        unsafe { seen.element.SetFocus() }?;
        while !self.has_focus(&seen.element) {
            if start.elapsed() >= FOCUS_LIMIT {
                return Err(Error::NoKeys(describe(reference, seen)));
            }
            thread::sleep(SETTLE_STEP);
        }
        Ok(())
    }

    fn has_focus(&self, element: &IUIAutomationElement) -> bool {
        let within = || -> windows::core::Result<bool> {
            unsafe {
                let walker = self.automation.RawViewWalker()?;
                let mut focused = self.automation.GetFocusedElement()?;
                for _ in 0..FOCUS_PARENTS {
                    if self
                        .automation
                        .CompareElements(&focused, element)?
                        .as_bool()
                    {
                        return Ok(true);
                    }
                    focused = walker.GetParentElement(&focused)?;
                }
                Ok(false)
            }
        };
        within().unwrap_or(false)
    }

    /// The text of the field with the focus, if it can be told soon after each key. Chromium's
    /// follows late, and it needs no waiting for.
    fn focused_text(&self) -> Option<String> {
        unsafe {
            let element = self.automation.GetFocusedElement().ok()?;
            if element.CurrentFrameworkId().ok()? == "Chrome"
                || element.CurrentIsPassword().ok()?.as_bool()
            {
                return None;
            }
            let value: IUIAutomationValuePattern =
                element.GetCurrentPatternAs(UIA_ValuePatternId).ok()?;
            Some(value.CurrentValue().ok()?.to_string())
        }
    }

    /// Reads the window without telling the agent yet.
    fn look(&mut self, window: u32) -> Result<(Outline, Vec<tree::Found>), Error> {
        let hwnd = ready(window)?;
        let first = !self.pages.contains_key(&window);
        let (root, found) = tree::read(&self.automation, hwnd, first)?;
        let numbers = &mut self.pages.entry(window).or_default().numbers;
        let next = &mut self.next_number;
        let outline = outline(&root, &mut |element| {
            *numbers
                .entry(found[element].key.clone())
                .or_insert_with(|| {
                    *next += 1;
                    *next - 1
                })
        });
        Ok((outline, found))
    }

    /// Remembers what the agent now knows, and forgets the elements that are gone.
    fn tell(&mut self, window: u32, outline: Outline, found: Vec<tree::Found>) {
        let Some(page) = self.pages.get_mut(&window) else {
            return;
        };
        let told: HashSet<_> = outline.lines.iter().map(|line| line.element).collect();
        let mut numbers = HashMap::new();
        let mut seen = HashMap::new();
        for (index, found) in found.into_iter().enumerate() {
            let Some(number) = page.numbers.remove(&found.key) else {
                continue;
            };
            // Out of view, the agent only knows its old name.
            let name = if told.contains(&index) {
                Some(found.name)
            } else {
                self.seen.remove(&number).map(|seen| seen.name)
            };
            if let Some(name) = name {
                seen.insert(
                    number,
                    Seen {
                        element: found.element,
                        role: found.role,
                        name,
                        window,
                        host: found.host,
                    },
                );
            }
            numbers.insert(found.key, number);
        }
        page.numbers = numbers;
        page.told = outline;
        self.seen.retain(|_, seen| seen.window != window);
        self.seen.extend(seen);
    }

    fn forget(&mut self, window: u32) {
        self.pages.remove(&window);
        self.seen.retain(|_, seen| seen.window != window);
    }

    /// Waits until the window has stopped changing, and says how it differs from what the agent
    /// knew.
    fn settle(&mut self, window: u32) -> Result<String, Error> {
        let start = Instant::now();
        thread::sleep(SETTLE_STEP);
        let mut last = self.look(window)?;
        loop {
            self.going()?;
            let reading = Instant::now();
            thread::sleep(SETTLE_STEP);
            let next = self.look(window)?;
            let still = changes(&last.0, &next.0).is_empty();
            last = next;
            let told = &self.pages[&window].told;
            let quiet = start.elapsed() >= REACT_LIMIT || !changes(told, &last.0).is_empty();
            if still && quiet
                || start.elapsed() >= SETTLE_LIMIT
                || reading.elapsed() >= SLOW_READING
            {
                break;
            }
        }
        let (outline, found) = last;
        let changed = changes(&self.pages[&window].told, &outline);
        self.tell(window, outline, found);
        Ok(changed)
    }

    fn seen(&self, reference: &str) -> Result<&Seen, Error> {
        (reference.trim_start_matches('e').parse().ok())
            .and_then(|number| self.seen.get(&number))
            .ok_or_else(|| Error::UnknownElement(reference.into()))
    }

    /// The element of `reference`, if it's still what the agent read about.
    fn find(&self, reference: &str) -> Result<&Seen, Error> {
        let seen = self.seen(reference)?;
        ready(seen.window)?;
        let stale = || Error::Stale(reference.into());
        let name = unsafe { seen.element.CurrentName() }.map_err(|error| match error.into() {
            Error::NotResponding => Error::NotResponding,
            _ => stale(),
        })?;
        if name != seen.name {
            return Err(stale());
        }
        self.unblocked(reference, seen)?;
        if !unsafe { seen.element.CurrentIsEnabled() }?.as_bool() {
            return Err(Error::Disabled(describe(reference, seen)));
        }
        Ok(seen)
    }

    /// A dialog disables only its owner's window, not what's in it, and a posted click would
    /// still get through.
    fn unblocked(&self, reference: &str, seen: &Seen) -> Result<(), Error> {
        if unsafe { IsWindowEnabled(GetAncestor(seen.host, GA_ROOT)) }.as_bool() {
            Ok(())
        } else {
            Err(Error::Blocked(describe(reference, seen)))
        }
    }

    /// Moves the cursor there first, so a person sees where the agent is about to act, and can
    /// stop it.
    fn go_to(&self, seen: &Seen, quick: bool) -> Result<(), Error> {
        let Ok(at) = (unsafe { seen.element.CurrentBoundingRectangle() }) else {
            return Ok(());
        };
        let Some(frame) = list::frame(unsafe { GetAncestor(seen.host, GA_ROOT) }) else {
            return Ok(());
        };
        let visible = RECT {
            left: at.left.max(frame.left),
            top: at.top.max(frame.top),
            right: at.right.min(frame.right),
            bottom: at.bottom.min(frame.bottom),
        };
        if visible.left < visible.right && visible.top < visible.bottom {
            let to = Point {
                x: (visible.left + visible.right) as f32 / 2.0,
                y: (visible.top + visible.bottom) as f32 / 2.0,
            };
            self.cursor.travel(to, quick);
        }
        self.going()
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.cursor.leave();
    }
}

fn describe(reference: &str, seen: &Seen) -> String {
    format!("{reference} ({} {})", seen.role, quoted(&seen.name))
}

fn unable(reference: &str, seen: &Seen, action: &'static str) -> Error {
    Error::Unable {
        element: describe(reference, seen),
        action,
    }
}

fn hwnd(window: u32) -> HWND {
    HWND(window as usize as *mut _)
}

/// The window's handle, once it's known to be there and answering: a call into one that hangs
/// would hang too.
fn ready(window: u32) -> Result<HWND, Error> {
    let hwnd = hwnd(window);
    if !list::is_open(hwnd) {
        return Err(Error::NoWindow(window));
    }
    if unsafe { IsIconic(hwnd) }.as_bool() {
        return Err(Error::Minimized);
    }
    let answer = unsafe {
        SendMessageTimeoutW(
            hwnd,
            WM_NULL,
            Default::default(),
            Default::default(),
            SMTO_ABORTIFHUNG,
            PUMP_TIMEOUT_MS,
            None,
        )
    };
    if answer.0 == 0 {
        return Err(Error::NotResponding);
    }
    Ok(hwnd)
}

struct Com;

impl Com {
    fn init() -> Result<Self, Error> {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok()?;
        Ok(Self)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

impl From<windows::core::Error> for Error {
    fn from(error: windows::core::Error) -> Self {
        match error.code() {
            E_ACCESSDENIED => Self::Denied,
            UIA_TIMEOUT => Self::NotResponding,
            _ => Self::Os(error.to_string()),
        }
    }
}
