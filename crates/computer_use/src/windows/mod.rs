mod act;
mod apps;
mod capture;
mod escape;
mod keyboard;
mod list;
mod mouse;
mod open;
mod order;
mod screen;
mod text;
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
    Foundation::{E_ACCESSDENIED, HWND, POINT, RECT},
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
    Access, Action, CursorStyle, Element, Error, Picture, Place, Report, Screenshot, Spot, Stop,
    Tap, Target, Title, Window,
    cursor::Cursor,
    motion::{self, Pace, Path, Point},
    outline::{CLICK, Line, Outline, SCROLL, SET_TEXT, TYPE, changes, outline, quoted, several},
};
use act::Outcome;
pub(crate) use apps::{block, known_apps};
use capture::Frame;
use keyboard::{Busy, Keyboard};
use mouse::{Hears, Hit};
use order::Stand;
pub(crate) use order::shows_at;
pub(crate) use screen::{Layer, Screen, Waker, animations, density};
pub(crate) use text::draw_text;

const PUMP_TIMEOUT_MS: u32 = 1500;
const ENABLE_LIMIT: Duration = Duration::from_millis(500);
/// How long an element gets to take the focus.
const FOCUS_LIMIT: Duration = Duration::from_millis(400);
const FOCUS_PARENTS: usize = 12;
const SETTLE_STEP: Duration = Duration::from_millis(40);
/// How long an action gets to change something before it counts as changing nothing.
const REACT_LIMIT: Duration = Duration::from_millis(300);
/// How long an element that's told by name gets to show after the action before it.
const APPEAR_LIMIT: Duration = Duration::from_secs(2);
const WAIT_LIMIT: Duration = Duration::from_secs(5);
/// Some windows never stop: videos, clocks.
const SETTLE_LIMIT: Duration = Duration::from_millis(900);
/// How many elements of a window to remember.
const KNOWN: usize = 3000;
/// Reading a window that takes this long isn't worth repeating.
const SLOW_READING: Duration = Duration::from_millis(400);
const UIA_TIMEOUT: HRESULT = HRESULT(UIA_E_TIMEOUT as i32);

pub(crate) fn has(_: Access) -> bool {
    true
}

pub(crate) fn access_name(_: Access) -> &'static str {
    ""
}

pub(crate) fn open_settings(_: Access) {}

pub(crate) fn pooled(job: impl FnOnce()) {
    job();
}

pub(crate) struct Worker {
    automation: IUIAutomation,
    cursor: Cursor,
    stopped: Arc<AtomicBool>,
    pages: HashMap<u32, Page>,
    seen: HashMap<u32, Seen>,
    /// The latest picture the agent has of each window.
    pictures: HashMap<u32, capture::Seen>,
    /// Where the windows of the actions it's doing were among the others.
    stands: Vec<(u32, Option<Stand>)>,
    next_number: u32,
    // Last, so COM outlives what's above.
    _com: Com,
}

/// What an agent knows of a window.
#[derive(Default)]
struct Page {
    numbers: HashMap<tree::Key, u32>,
    told: Outline,
    /// What it was told of elements, also of those that are gone.
    known: HashMap<u32, Known>,
}

struct Known {
    sign: u64,
    text: String,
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

impl Seen {
    fn of(found: tree::Found, window: u32) -> Self {
        Self {
            element: found.element,
            role: found.role,
            name: found.name,
            window,
            host: found.host,
        }
    }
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
        apps::list_early();
        Ok(Self {
            automation: automation.into(),
            cursor: Cursor::new(style)?,
            stopped,
            pages: HashMap::new(),
            seen: HashMap::new(),
            pictures: HashMap::new(),
            stands: Vec::new(),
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
        self.forget_closed();
        let (outline, found) = self.look(window)?;
        if outline.lines.is_empty() {
            return Err(Error::Empty);
        }
        let text = outline.to_string();
        self.tell(window, outline, found);
        Ok(text)
    }

    pub fn screenshot(&mut self, window: u32) -> Result<Screenshot, Error> {
        self.cursor.show();
        self.forget_closed();
        let frame = capture::window(ready(window)?)?;
        self.show(window, frame, false)
    }

    /// The picture for the agent, whose positions are in it from now on.
    /// `refused` is for one it gets because the last wasn't of the same page.
    fn show(&mut self, window: u32, frame: Frame, refused: bool) -> Result<Screenshot, Error> {
        let (shot, mut seen) = frame.into_picture()?;
        if let Some(last) = self.pictures.get(&window) {
            last.hand_over(&mut seen, refused);
        }
        self.pictures.insert(window, seen);
        Ok(shot)
    }

    pub fn act(&mut self, actions: Vec<Action>) -> Result<Report, Error> {
        let before = list::windows()?;
        let mut done = 0;
        let mut stopped = None;
        let mut windows = Vec::new();
        let mut keyboard = None;
        let mut pictured: Vec<(u32, Frame)> = Vec::new();
        self.stands.clear();
        // Before the first action, to see what all of them did.
        for window in actions.iter().filter_map(|action| self.pictured(action)) {
            if !pictured.iter().any(|(known, _)| *known == window)
                && let Ok(frame) = ready(window).and_then(capture::window)
            {
                pictured.push((window, frame));
            }
        }
        for action in &actions {
            if let Some(window) = self.window(action)
                && !self.stands.iter().any(|(known, _)| *known == window)
            {
                self.stands.push((window, Stand::of(hwnd(window))));
            }
            let step = self.step(action, done > 0, &mut keyboard);
            if keyboard.is_none() {
                self.put_back(true);
            }
            match step {
                Ok((window, outcome)) => {
                    done += 1;
                    if done < actions.len()
                        && let Action::Click { .. } | Action::Drag { .. } = action
                        && let Some(picture) = self.pictures.get_mut(&window)
                        && let Ok(look) = ready(window).and_then(capture::look)
                    {
                        picture.follow(look);
                    }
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
        self.put_back(false);

        let mut changes = String::new();
        // An app that's busy with a click can't be read.
        if !matches!(stopped, Some(Stop::Busy | Stop::Failed(Error::Cancelled))) {
            // One it never read has nothing to compare with, unless it has nothing else.
            let unread = |window: &u32| {
                !self.has_read(*window) && pictured.iter().any(|(known, _)| known == window)
            };
            let read: Vec<u32> = (windows.iter().copied())
                .filter(|window| !unread(window))
                .collect();
            for window in read {
                match self.settle(window) {
                    Ok(changed) => changes.push_str(&changed),
                    Err(Error::NoWindow(_)) => {
                        self.forget(window);
                        changes.push_str(&closed(window));
                    }
                    Err(error) => {
                        let _ = writeln!(changes, "Couldn't read the window after that: {error}.");
                    }
                }
            }
        }
        let outdated = match &stopped {
            Some(Stop::Failed(
                error @ (Error::NoPicture | Error::Resized | Error::Changed | Error::OtherPage),
            )) => (self.window(&actions[done]))
                .map(|window| (window, matches!(error, Error::OtherPage))),
            _ => None,
        };
        let mut picture = None;
        if let Some((window, refused)) = outdated {
            let shot = (ready(window).and_then(capture::window))
                .and_then(|frame| self.show(window, frame, refused));
            picture = shot.ok().map(|shot| Picture {
                window,
                shot,
                changed: true,
            });
        } else if !matches!(stopped, Some(Stop::Busy | Stop::Failed(Error::Cancelled))) {
            let last = (windows.iter().rev())
                .find_map(|window| pictured.iter().position(|(known, _)| known == window));
            if let Some(last) = last {
                let (window, before) = pictured.swap_remove(last);
                match self.picture_after(window, &before) {
                    Ok(after) => picture = Some(after),
                    Err(Error::NoWindow(_)) => {
                        self.forget(window);
                        if !changes.contains(&closed(window)) {
                            changes.push_str(&closed(window));
                        }
                    }
                    Err(error) => {
                        let _ = writeln!(changes, "Couldn't take a picture after that: {error}.");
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
            picture,
        })
    }

    fn put_back(&self, at_once: bool) {
        for stand in self.stands.iter().filter_map(|(_, stand)| stand.as_ref()) {
            stand.put_back(at_once);
        }
    }

    fn window(&self, action: &Action) -> Option<u32> {
        match action {
            Action::Click {
                on: Place::Spot(at),
                ..
            }
            | Action::Scroll {
                at: Place::Spot(at),
                ..
            }
            | Action::Drag { from: at, .. } => Some(at.window),
            Action::Type {
                into: Target::Window(window),
                ..
            }
            | Action::Press {
                into: Target::Window(window),
                ..
            } => Some(*window),
            Action::Wait { window, .. } => Some(*window),
            Action::Click {
                on: Place::Element(element),
                ..
            }
            | Action::Scroll {
                at: Place::Element(element),
                ..
            }
            | Action::Type {
                into: Target::Element(element),
                ..
            }
            | Action::Press {
                into: Target::Element(element),
                ..
            }
            | Action::SetText { element, .. } => match element {
                Element::Ref(reference) => Some(self.seen(reference).ok()?.window),
                Element::Named { window, .. } => Some(*window),
            },
        }
    }

    /// The window an action is in, if the agent needs a picture to tell what it did.
    fn pictured(&self, action: &Action) -> Option<u32> {
        let window = self.window(action)?;
        let by_mouse = match action {
            Action::Click { on, tap } => matches!(on, Place::Spot(_)) || *tap != Tap::Single,
            Action::Scroll { at, .. } => matches!(at, Place::Spot(_)),
            Action::Drag { .. } => true,
            _ => false,
        };
        let only_seen = !self.has_read(window) && self.pictures.contains_key(&window);
        (by_mouse || only_seen).then_some(window)
    }

    fn has_read(&self, window: u32) -> bool {
        (self.pages.get(&window)).is_some_and(|page| !page.told.lines.is_empty())
    }

    /// Waits until the window looks still.
    fn picture_after(&mut self, window: u32, before: &Frame) -> Result<Picture, Error> {
        let start = Instant::now();
        let mut last = capture::window(ready(window)?)?;
        loop {
            self.going()?;
            thread::sleep(SETTLE_STEP);
            self.put_back(false);
            let next = capture::window(ready(window)?)?;
            let still = next == last;
            last = next;
            let reacted = start.elapsed() >= REACT_LIMIT || last != *before;
            if still && reacted || start.elapsed() >= SETTLE_LIMIT {
                break;
            }
        }
        let changed = last != *before;
        Ok(Picture {
            window,
            shot: self.show(window, last, false)?,
            changed,
        })
    }

    fn step(
        &mut self,
        action: &Action,
        quick: bool,
        keyboard: &mut Option<Keyboard>,
    ) -> Result<(u32, Outcome), Error> {
        let (element, what) = match action {
            Action::Click {
                on: Place::Element(element),
                ..
            } => (element, CLICK),
            Action::SetText { element, .. } => (element, SET_TEXT),
            Action::Scroll {
                at: Place::Element(element),
                ..
            } => (element, SCROLL),
            Action::Wait { window, text, gone } => {
                *keyboard = None;
                self.wait_for(*window, text, *gone)?;
                return Ok((*window, Outcome::Done));
            }
            Action::Click {
                on: Place::Spot(at),
                ..
            }
            | Action::Scroll {
                at: Place::Spot(at),
                ..
            }
            | Action::Drag { from: at, .. } => {
                *keyboard = None;
                return Ok((at.window, self.use_spot(action, *at, quick)?));
            }
            Action::Type { into, .. } | Action::Press { into, .. } => {
                let into = match into {
                    Target::Element(element) => Target::Element(self.refer(element, TYPE, quick)?),
                    Target::Window(window) => {
                        // The focus may be in something the agent has never seen.
                        if !self.has_read(*window) {
                            self.check_page(*window)?;
                        }
                        Target::Window(*window)
                    }
                };
                let window = self.send_keys(action, &into, quick, keyboard)?;
                return Ok((window, Outcome::Done));
            }
        };
        *keyboard = None;
        let reference = &self.refer(element, what, quick)?;
        // What the last action does can take a moment to enable the next one's element.
        self.going()?;
        let patience = Instant::now() + if quick { ENABLE_LIMIT } else { Duration::ZERO };
        loop {
            match self.find(reference) {
                Err(Error::Disabled(_)) if Instant::now() < patience => {}
                Err(Error::Stale(_) | Error::UnknownElement(_)) => {
                    if self.find_again(reference)? {
                        continue;
                    }
                    if Instant::now() >= patience {
                        break;
                    }
                }
                _ => break,
            }
            thread::sleep(SETTLE_STEP);
            self.going()?;
        }
        let seen = self.find(reference)?;
        let element = &seen.element;
        let outcome = match action {
            Action::Click { tap, .. } if *tap != Tap::Single => {
                let action = match tap {
                    Tap::Double => "double-clicked",
                    _ => "right-clicked",
                };
                let middle = middle(seen).ok_or_else(|| unable(reference, seen, action))?;
                let root = unsafe { GetAncestor(seen.host, GA_ROOT) };
                if mouse::hit(root, middle)?.hears() == Hears::Nothing {
                    return Err(unable(reference, seen, action));
                }
                self.go_to(seen, quick)?;
                self.unblocked(reference, seen)?;
                self.cursor.press();
                mouse::hit(root, middle)?.tap(*tap)?;
                Outcome::Done
            }
            Action::Click { .. } => {
                let press =
                    act::click_action(element).ok_or_else(|| unable(reference, seen, "clicked"))?;
                self.go_to(seen, quick)?;
                self.unblocked(reference, seen)?;
                self.cursor.press();
                act::bounded(element, press)?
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
            Action::Drag { .. }
            | Action::Type { .. }
            | Action::Press { .. }
            | Action::Wait { .. } => {
                unreachable!("done above")
            }
        };
        Ok((seen.window, outcome))
    }

    /// The ref of an element that's to be used for `what`. What the last action does can take a
    /// moment to show one that's told by name.
    fn refer(&mut self, element: &Element, what: &str, quick: bool) -> Result<String, Error> {
        let (window, name) = match element {
            Element::Ref(reference) => return Ok(reference.clone()),
            Element::Named { window, name } => (*window, name),
        };
        let patience = Instant::now() + if quick { APPEAR_LIMIT } else { Duration::ZERO };
        loop {
            self.going()?;
            let (outline, found) = self.look(window)?;
            let mut lines = outline.named(name, what);
            if lines.is_empty() {
                if Instant::now() >= patience {
                    return Err(outline.nothing_called(name));
                }
                thread::sleep(SETTLE_STEP);
                continue;
            }
            for (index, found) in found.into_iter().enumerate() {
                if let Some(line) = lines.iter().find(|line| line.element == index) {
                    self.seen.insert(line.number, Seen::of(found, window));
                }
            }
            // An open dialog can have a button that's called like one behind it.
            let open = |line: &&Line| {
                (self.seen.get(&line.number)).is_some_and(|seen| self.unblocked(name, seen).is_ok())
            };
            if lines.iter().any(open) {
                lines.retain(open);
            }
            return match lines[..] {
                [line] => Ok(format!("e{}", line.number)),
                _ => Err(several(name, &lines)),
            };
        }
    }

    fn wait_for(&mut self, window: u32, text: &str, gone: bool) -> Result<(), Error> {
        let start = Instant::now();
        loop {
            self.going()?;
            let shows = match self.look(window) {
                Ok((outline, _)) => outline.shows(text),
                Err(Error::NoWindow(_)) if gone => false,
                Err(error) => return Err(error),
            };
            if shows != gone {
                return Ok(());
            }
            if start.elapsed() >= WAIT_LIMIT {
                let (text, seconds) = (quoted(text), WAIT_LIMIT.as_secs());
                return Err(match gone {
                    true => Error::StillShown { text, seconds },
                    false => Error::NotShown { text, seconds },
                });
            }
            thread::sleep(SETTLE_STEP);
            self.put_back(false);
        }
    }

    fn check_page(&mut self, window: u32) -> Result<(), Error> {
        let Some(picture) = self.pictures.get_mut(&window) else {
            return Ok(());
        };
        picture.check(capture::look(ready(window)?)?)
    }

    fn use_spot(&mut self, action: &Action, spot: Spot, quick: bool) -> Result<Outcome, Error> {
        self.going()?;
        let first = self.hit(spot)?;
        if matches!(action, Action::Drag { .. }) && first.hears() != Hears::Messages {
            return Err(Error::OnlyRealMouse);
        }
        // Before moving, so that a drag that can't be finished isn't started.
        self.stroke(action, spot)?;
        let (_, at) = self.locate(spot)?;
        (self.cursor).travel(spot.window, place(at), pace(quick));
        self.going()?;
        let first = !self.pages.contains_key(&spot.window);
        // It may have changed while the cursor moved. Scrolling does no harm on another page, and
        // several in a row leave nothing where it was.
        if !matches!(action, Action::Scroll { .. }) {
            self.check_page(spot.window)?;
        }
        let hit = self.hit(spot)?;
        match action {
            Action::Click { tap, .. } => {
                if *tap == Tap::Single && hit.prefers_elements() {
                    let press = tree::at(&self.automation, hit.over, first, at)?
                        .find_map(|element| Some((act::click_action(&element)?, element)));
                    if let Some((press, element)) = press {
                        self.cursor.press();
                        return act::bounded(&element, press);
                    }
                }
                if hit.hears() == Hears::Nothing {
                    return Err(Error::OnlyRealMouse);
                }
                self.cursor.press();
                hit.tap(*tap)?;
            }
            Action::Scroll { direction, .. } => {
                if hit.hears() == Hears::Messages && !hit.loses_wheel() {
                    hit.scroll(*direction)?;
                    return Ok(Outcome::Done);
                }
                let area = tree::at(&self.automation, hit.over, first, at)?
                    .find_map(|element| act::scrolls(&element));
                match area {
                    Some(area) => act::scroll(&area, *direction)?,
                    None if hit.loses_wheel() => return Err(Error::Covered),
                    None => return Err(Error::OnlyRealMouse),
                }
            }
            _ => {
                let path = Path::stroke(place(at), &self.stroke(action, spot)?, motion::FRAME);
                self.cursor.press();
                self.cursor.follow(path.clone());
                hit.drag(&path, &|| self.going())?;
            }
        }
        Ok(Outcome::Done)
    }

    /// Where a drag goes from its first spot.
    fn stroke(&self, action: &Action, from: Spot) -> Result<Vec<Point>, Error> {
        let Action::Drag { through, .. } = action else {
            return Ok(Vec::new());
        };
        let picture = self.pictures.get(&from.window).ok_or(Error::NoPicture)?;
        (through.iter())
            .map(|&spot| Ok(place(picture.place(hwnd(from.window), spot)?)))
            .collect()
    }

    fn locate(&self, spot: Spot) -> Result<(HWND, POINT), Error> {
        let window = ready(spot.window)?;
        let picture = self.pictures.get(&spot.window).ok_or(Error::NoPicture)?;
        picture.find(window, spot.x, spot.y)
    }

    fn hit(&self, spot: Spot) -> Result<Hit, Error> {
        let (over, at) = self.locate(spot)?;
        mouse::hit(over, at)
    }

    /// Taking the keyboard only for the first of several in a row.
    fn send_keys(
        &self,
        action: &Action,
        into: &Target<String>,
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
                let taken = Keyboard::take(target, &going, &|busy| {
                    let text = match busy {
                        Busy::Person => "Pause mouse and keyboard so I can type",
                        Busy::Agent => "Waiting for another agent to type",
                    };
                    self.cursor.set_title(Some(Title {
                        text: text.into(),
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
        let page = self.pages.entry(window).or_default();
        let there: HashSet<u32> = (found.iter())
            .filter_map(|found| page.numbers.get(&found.key).copied())
            .collect();
        // Apps often take elements away and make them again, which are others then.
        let mut away: HashMap<u64, u32> = HashMap::new();
        for (&number, known) in page
            .known
            .iter()
            .filter(|(number, _)| !there.contains(number))
        {
            let latest = away.entry(known.sign).or_insert(number);
            *latest = number.max(*latest);
        }
        let numbers = &mut page.numbers;
        let next = &mut self.next_number;
        let outline = outline(&root, &mut |element| {
            *numbers
                .entry(found[element].key.clone())
                .or_insert_with(|| {
                    let back = found[element].sign.and_then(|sign| away.remove(&sign));
                    back.unwrap_or_else(|| {
                        *next += 1;
                        *next - 1
                    })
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
        for line in &outline.lines {
            match found[line.element].sign {
                Some(sign) => {
                    let text = line.text();
                    page.known.insert(line.number, Known { sign, text });
                }
                None => {
                    page.known.remove(&line.number);
                }
            }
        }
        if page.known.len() > 2 * KNOWN {
            let mut numbers: Vec<u32> = page.known.keys().copied().collect();
            numbers.sort_unstable();
            let oldest = numbers[numbers.len() - KNOWN];
            page.known.retain(|number, _| *number >= oldest);
        }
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

    fn forget_closed(&mut self) {
        let closed: Vec<_> = (self.pages.keys().chain(self.pictures.keys()).copied())
            .filter(|window| !list::is_open(hwnd(*window)))
            .collect();
        for window in closed {
            self.forget(window);
        }
    }

    fn forget(&mut self, window: u32) {
        self.pages.remove(&window);
        self.pictures.remove(&window);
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
            self.put_back(false);
            let next = self.look(window)?;
            let still = changes(&last.0, &next.0, &|_| false).is_empty();
            last = next;
            let told = &self.pages[&window].told;
            let quiet =
                start.elapsed() >= REACT_LIMIT || !changes(told, &last.0, &|_| false).is_empty();
            if still && quiet
                || start.elapsed() >= SETTLE_LIMIT
                || reading.elapsed() >= SLOW_READING
            {
                break;
            }
        }
        let (outline, found) = last;
        let page = &self.pages[&window];
        let changed = changes(&page.told, &outline, &|line| {
            (page.known.get(&line.number)).is_some_and(|known| known.text == line.text())
        });
        self.tell(window, outline, found);
        Ok(changed)
    }

    fn seen(&self, reference: &str) -> Result<&Seen, Error> {
        (reference.trim_start_matches('e').parse().ok())
            .and_then(|number| self.seen.get(&number))
            .ok_or_else(|| Error::UnknownElement(reference.into()))
    }

    /// Whether the app has put an element back that was gone, which it's found by from now on.
    fn find_again(&mut self, reference: &str) -> Result<bool, Error> {
        let Ok(number) = reference.trim_start_matches('e').parse::<u32>() else {
            return Ok(false);
        };
        let known = (self.pages.iter())
            .find_map(|(window, page)| Some((*window, page.known.get(&number)?.sign)));
        let Some((window, sign)) = known else {
            return Ok(false);
        };
        let (_, found) = self.look(window)?;
        let numbers = &self.pages[&window].numbers;
        let back = (found.into_iter())
            .find(|found| found.sign == Some(sign) && numbers.get(&found.key) == Some(&number));
        let Some(found) = back else {
            return Ok(false);
        };
        self.seen.insert(number, Seen::of(found, window));
        Ok(true)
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
    /// stop it. Later actions of a list don't wait for it, as that adds up.
    fn go_to(&self, seen: &Seen, quick: bool) -> Result<(), Error> {
        if let Some(middle) = middle(seen) {
            match quick {
                true => self.cursor.glide(seen.window, place(middle)),
                false => (self.cursor).travel(seen.window, place(middle), Pace::Calm),
            }
        }
        self.going()
    }
}

/// Of the part of an element that's in its window.
fn middle(seen: &Seen) -> Option<POINT> {
    let at = unsafe { seen.element.CurrentBoundingRectangle() }.ok()?;
    let frame = list::frame(unsafe { GetAncestor(seen.host, GA_ROOT) })?;
    let visible = RECT {
        left: at.left.max(frame.left),
        top: at.top.max(frame.top),
        right: at.right.min(frame.right),
        bottom: at.bottom.min(frame.bottom),
    };
    (visible.left < visible.right && visible.top < visible.bottom).then(|| POINT {
        x: (visible.left + visible.right) / 2,
        y: (visible.top + visible.bottom) / 2,
    })
}

fn place(at: POINT) -> Point {
    Point {
        x: at.x as f32,
        y: at.y as f32,
    }
}

fn pace(quick: bool) -> Pace {
    if quick { Pace::Quick } else { Pace::Calm }
}

fn closed(window: u32) -> String {
    format!("Window {window} closed.\n")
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
