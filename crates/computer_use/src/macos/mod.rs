mod access;
mod act;
mod apps;
mod area;
mod ax;
mod capture;
mod escape;
mod front;
mod keyboard;
mod list;
mod mouse;
mod open;
mod peek;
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

use objc2::rc::autoreleasepool;

use crate::{
    Action, CursorStyle, Element as Which, Error, Picture, Place, Report, Screenshot, Spot, Stop,
    Tap, Target, Title, Window,
    cursor::Cursor,
    motion::{Pace, Path, Point},
    outline::{CLICK, Line, Outline, SCROLL, SET_TEXT, TYPE, changes, outline, quoted, several},
};
pub(crate) use access::{has, name as access_name, open_settings};
use act::Outcome;
pub(crate) use apps::{block, known_apps};
use ax::Element;
use capture::{Frame, Glance};
use front::Stand;
use keyboard::{Busy, Keyboard, Waiting};
use list::Handle;
use mouse::Hit;
use peek::Peek;
pub(crate) use peek::shows_at;
pub(crate) use screen::{Layer, Screen, Waker, animations, density};
pub(crate) use text::draw_text;

const ENABLE_LIMIT: Duration = Duration::from_millis(500);
/// How long an element gets to take the focus.
const FOCUS_LIMIT: Duration = Duration::from_millis(1200);
const FOCUS_AGAIN: Duration = Duration::from_millis(200);
const SETTLE_STEP: Duration = Duration::from_millis(40);
/// How long an action gets to change something before it counts as changing nothing.
const REACT_LIMIT: Duration = Duration::from_millis(300);
/// How long an element that's told by name gets to show after the action before it.
const APPEAR_LIMIT: Duration = Duration::from_secs(2);
const WAIT_LIMIT: Duration = Duration::from_secs(5);
/// Some windows never stop: videos, clocks.
const SETTLE_LIMIT: Duration = Duration::from_millis(900);
/// Reading a window that takes this long isn't worth repeating.
const SLOW_READING: Duration = Duration::from_millis(400);
/// How many elements of a window to remember.
const KNOWN: usize = 3000;

/// Frees what the system's calls leave behind, which on a thread of our own nobody else does.
pub(crate) fn pooled(job: impl FnOnce()) {
    autoreleasepool(|_| job());
}

pub(crate) struct Worker {
    cursor: Cursor,
    stopped: Arc<AtomicBool>,
    pages: HashMap<u32, Page>,
    seen: HashMap<u32, Seen>,
    /// The latest picture the agent has of each window.
    pictures: HashMap<u32, capture::Seen>,
    /// What the last action left its window like, for that window's picture.
    glance: Option<(u32, Glance)>,
    /// Where the windows of the actions it's doing were among the others.
    stands: Vec<(u32, Stand)>,
    /// The windows that show a little for as long as it uses them.
    peeks: Vec<(u32, Peek)>,
    next_number: u32,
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
    element: Element,
    role: &'static str,
    /// As the agent last read it.
    name: String,
    window: u32,
}

impl Seen {
    fn of(found: tree::Found, window: u32) -> Self {
        Self {
            element: found.element,
            role: found.role,
            name: found.name,
            window,
        }
    }
}

impl Worker {
    pub fn new(style: CursorStyle, stopped: Arc<AtomicBool>) -> Result<Self, Error> {
        Ok(Self {
            cursor: Cursor::new(style)?,
            stopped,
            pages: HashMap::new(),
            seen: HashMap::new(),
            pictures: HashMap::new(),
            glance: None,
            stands: Vec::new(),
            peeks: Vec::new(),
            next_number: 1,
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
        let read = self.read_awake(window);
        self.peeks.clear();
        read
    }

    fn read_awake(&mut self, window: u32) -> Result<String, Error> {
        self.cursor.show();
        self.forget_closed();
        self.keep_awake(window);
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
        self.keep_awake(window);
        let shot = (ready(window).and_then(|window| capture::window(&window)))
            .and_then(|frame| self.show(window, frame, false));
        self.peeks.clear();
        shot
    }

    /// The picture for the agent, whose positions are in it from now on.
    /// `refused` is for one it gets because the last wasn't of the same page.
    fn show(&mut self, window: u32, frame: Frame, refused: bool) -> Result<Screenshot, Error> {
        let (mut shot, mut seen) = frame.into_picture()?;
        shot.stale = (self.peeks.iter())
            .any(|(known, peek)| *known == window && matches!(peek, Peek::Asleep));
        if let Some(last) = self.pictures.get(&window) {
            last.hand_over(&mut seen, refused);
        }
        self.pictures.insert(window, seen);
        Ok(shot)
    }

    /// Before using a window, until the end of a call.
    fn keep_awake(&mut self, window: u32) {
        if !self.peeks.iter().any(|(known, _)| *known == window)
            && let Ok(handle) = ready(window)
        {
            self.peeks.push((window, Peek::of(&handle)));
        }
    }

    pub fn act(&mut self, actions: Vec<Action>) -> Result<Report, Error> {
        let report = self.act_awake(actions);
        self.peeks.clear();
        report
    }

    fn act_awake(&mut self, actions: Vec<Action>) -> Result<Report, Error> {
        let before = list::windows()?;
        let mut done = 0;
        let mut stopped = None;
        let mut windows = Vec::new();
        let mut keyboard = None;
        let mut pictured: Vec<(u32, Frame)> = Vec::new();
        self.stands.clear();
        for action in &actions {
            if let Some(window) = self.window(action) {
                self.keep_awake(window);
            }
        }
        // Before the first action, to see what all of them did.
        for window in actions.iter().filter_map(|action| self.pictured(action)) {
            if !pictured.iter().any(|(known, _)| *known == window)
                && let Ok(frame) = ready(window).and_then(|window| capture::window(&window))
            {
                pictured.push((window, frame));
            }
        }
        for action in &actions {
            if let Some(window) = self.window(action)
                && !self.stands.iter().any(|(known, _)| *known == window)
                && let Ok(handle) = list::find(window)
            {
                self.stands.push((window, Stand::of(&handle)));
            }
            let step = self.step(action, done > 0, &mut keyboard);
            if keyboard.is_none() {
                self.put_back();
            }
            match step {
                Ok((window, outcome)) => {
                    done += 1;
                    if done < actions.len()
                        && let Action::Click { .. } | Action::Drag { .. } = action
                        && self.pictures.contains_key(&window)
                        && let Ok(handle) = ready(window)
                    {
                        self.follow();
                        self.glance = Some((window, Glance::at(handle)));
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

        self.follow();
        drop(keyboard);
        self.put_back();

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
            let shot = (ready(window).and_then(|window| capture::window(&window)))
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

    fn put_back(&self) {
        for (_, stand) in &self.stands {
            stand.put_back();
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
                Which::Ref(reference) => Some(self.seen(reference).ok()?.window),
                Which::Named { window, .. } => Some(*window),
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
        let mut last = capture::window(&ready(window)?)?;
        loop {
            self.going()?;
            thread::sleep(SETTLE_STEP);
            self.put_back();
            let next = capture::window(&ready(window)?)?;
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
        let (window, seen) = self.find(reference)?;
        let element = &seen.element;
        let outcome = match action {
            Action::Click { tap, .. } => {
                // It may be out of view, where a press still reaches it but the mouse doesn't.
                self.go_to(&window, seen, quick)?;
                self.unblocked(reference, &window, seen)?;
                self.cursor.press();
                let pressed = (*tap == Tap::Single).then(|| act::click(element, seen.role));
                match pressed.flatten() {
                    Some(outcome) => outcome?,
                    None => {
                        let action = match tap {
                            Tap::Single => "clicked",
                            Tap::Double => "double-clicked",
                            Tap::Right => "right-clicked",
                        };
                        let middle = middle(&window, element)
                            .ok_or_else(|| unable(reference, seen, action))?;
                        hit(&window, middle, Some(element)).tap(*tap)?;
                        Outcome::Done
                    }
                }
            }
            Action::SetText { text, .. } => {
                if !element.settable("AXValue") {
                    return Err(unable(reference, seen, "written in"));
                }
                self.go_to(&window, seen, quick)?;
                self.unblocked(reference, &window, seen)?;
                self.cursor.press();
                if !act::set_text(element, text)? {
                    return Err(Error::Ignored(describe(reference, seen)));
                }
                Outcome::Done
            }
            Action::Scroll { direction, .. } => {
                let at =
                    visible(&window, element).ok_or_else(|| unable(reference, seen, "scrolled"))?;
                self.go_to(&window, seen, quick)?;
                hit(&window, at.middle(), Some(element)).scroll(*direction, at.size().1)?;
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
    fn refer(&mut self, element: &Which, what: &str, quick: bool) -> Result<String, Error> {
        let (window, name) = match element {
            Which::Ref(reference) => return Ok(reference.clone()),
            Which::Named { window, name } => (*window, name),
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
            // An open sheet can have a button that's called like one behind it.
            let handle = ready(window)?;
            let open = |line: &&Line| {
                (self.seen.get(&line.number))
                    .is_some_and(|seen| self.unblocked(name, &handle, seen).is_ok())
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
            self.put_back();
        }
    }

    /// Keeps the picture up with what the agent's own action changed.
    fn follow(&mut self) {
        if let Some((window, glance)) = self.glance.take()
            && let Some(picture) = self.pictures.get_mut(&window)
            && let Ok(look) = glance.look()
        {
            picture.follow(look);
        }
    }

    fn check_page(&mut self, window: u32) -> Result<(), Error> {
        self.follow();
        let Some(picture) = self.pictures.get_mut(&window) else {
            return Ok(());
        };
        picture.check(capture::look(&ready(window)?)?)
    }

    fn use_spot(&mut self, action: &Action, spot: Spot, quick: bool) -> Result<Outcome, Error> {
        self.going()?;
        // Before moving, so that a drag that can't be finished isn't started.
        self.stroke(action, spot)?;
        let at = self.locate(spot)?;
        (self.cursor).travel(spot.window, place((at.x, at.y)), pace(quick));
        self.going()?;
        // It may have changed while the cursor moved. Scrolling does no harm on another page, and
        // several in a row leave nothing where it was.
        if !matches!(action, Action::Scroll { .. }) {
            self.check_page(spot.window)?;
        }
        let hit = self.locate(spot)?;
        match action {
            Action::Click { tap, .. } => {
                self.cursor.press();
                if *tap == Tap::Single
                    && let Some((element, role)) = pressable(&hit)
                    && tree::is_awake(&element)
                    && let Some(outcome) = act::click(&element, role)
                {
                    return outcome;
                }
                hit.tap(*tap)?;
            }
            Action::Scroll { direction, .. } => hit.scroll(*direction, hit.area.size().1)?,
            _ => {
                let from = place((hit.x, hit.y));
                let frame = screen::stroke_frame(from);
                let path = Path::stroke(from, &self.stroke(action, spot)?, frame);
                self.cursor.press();
                self.cursor.follow(path.clone());
                hit.drag(&path, frame, &|| self.going())?;
            }
        }
        Ok(Outcome::Done)
    }

    /// Where a drag goes from its first spot.
    fn stroke(&self, action: &Action, from: Spot) -> Result<Vec<Point>, Error> {
        let Action::Drag { through, .. } = action else {
            return Ok(Vec::new());
        };
        let window = ready(from.window)?;
        let picture = self.pictures.get(&from.window).ok_or(Error::NoPicture)?;
        (through.iter())
            .map(|&spot| Ok(place(picture.place(&window, spot)?)))
            .collect()
    }

    fn locate(&self, spot: Spot) -> Result<Hit, Error> {
        let window = ready(spot.window)?;
        let picture = self.pictures.get(&spot.window).ok_or(Error::NoPicture)?;
        let at = picture.find(&window, spot.x, spot.y)?;
        let element = Element::app(window.pid).at(at.x.into(), at.y.into());
        Ok(Hit {
            pid: window.pid,
            window: at.over,
            area: at.over_area,
            x: at.x,
            y: at.y,
            web: element.as_ref().is_some_and(makes_clicks),
        })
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
        let window = match into {
            Target::Element(reference) => {
                let (window, seen) = self.find(reference)?;
                if !seen.element.settable("AXFocused") {
                    return Err(Error::NoKeys(describe(reference, seen)));
                }
                self.go_to(&window, seen, quick)?;
                self.unblocked(reference, &window, seen)?;
                window
            }
            Target::Window(window) => ready(*window)?,
        };
        let going = || self.going();
        let tell = |busy: Option<Busy>| {
            let text = busy.map(|busy| match busy {
                Busy::Person => "Pause mouse and keyboard so I can type",
                Busy::Agent => "Waiting for another agent to type",
            });
            self.cursor.set_title(text.map(|text| Title {
                text: text.into(),
                waiting: true,
            }));
        };
        let waiting = Waiting {
            going: &going,
            tell: &tell,
        };
        if keyboard.as_ref().is_none_or(|taken| !taken.is_for(&window)) {
            // What's in front goes back first, or this would count as where to return to.
            *keyboard = None;
            *keyboard = Some(Keyboard::take(&window, &waiting)?);
        }
        let Some(keyboard) = keyboard else {
            return Err(Error::NotFocused);
        };
        if let Target::Element(reference) = into {
            self.focus(reference, &window, self.seen(reference)?)?;
            self.cursor.press();
        }
        match action {
            Action::Type { text, .. } => {
                let target = match into {
                    Target::Element(reference) => Some(&self.seen(reference)?.element),
                    Target::Window(_) => None,
                };
                let read = || match target {
                    Some(element) => field_text(element),
                    None => field_text(&focused(window.pid)?),
                };
                keyboard.write(text, &read, &going)?;
            }
            Action::Press { keys, .. } => {
                let in_text = || {
                    // Electron doesn't tell what has the focus.
                    let element = focused(window.pid).or_else(|| match into {
                        Target::Element(reference) => {
                            Some(self.seen(reference).ok()?.element.clone())
                        }
                        Target::Window(_) => None,
                    });
                    element.is_some_and(|element| {
                        matches!(
                            element.role().as_str(),
                            "AXTextField" | "AXTextArea" | "AXComboBox"
                        )
                    })
                };
                keyboard.press(&keys.0, &in_text, &waiting)?;
            }
            _ => {}
        }
        Ok(window.id)
    }

    /// Fails unless the element, or something in it, really has the focus.
    fn focus(&self, reference: &str, window: &Handle, seen: &Seen) -> Result<(), Error> {
        let start = Instant::now();
        while start.elapsed() < FOCUS_LIMIT {
            // Electron can lose the first one without a word.
            seen.element.set_flag("AXFocused", true)?;
            let asked = Instant::now();
            while asked.elapsed() < FOCUS_AGAIN {
                if has_focus(window.pid, &seen.element) {
                    return Ok(());
                }
                thread::sleep(SETTLE_STEP);
            }
        }
        Err(Error::NoKeys(describe(reference, seen)))
    }

    /// Reads the window without telling the agent yet.
    fn look(&mut self, window: u32) -> Result<(Outline, Vec<tree::Found>), Error> {
        let handle = ready(window)?;
        let first = !self.pages.contains_key(&window);
        let (root, found) = tree::read(&handle, first)?;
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
            .filter(|window| list::is_gone(*window))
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
            self.put_back();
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
    fn find(&self, reference: &str) -> Result<(Handle, &Seen), Error> {
        let seen = self.seen(reference)?;
        let window = ready(seen.window)?;
        let name = tree::name(&seen.element).map_err(|error| match error {
            Error::NotResponding => Error::NotResponding,
            _ => Error::Stale(reference.into()),
        })?;
        if name != seen.name {
            return Err(Error::Stale(reference.into()));
        }
        self.unblocked(reference, &window, seen)?;
        let enabled = seen.element.get("AXEnabled").ok().and_then(|on| on.flag());
        match enabled {
            Some(false) => Err(Error::Disabled(describe(reference, seen))),
            _ => Ok((window, seen)),
        }
    }

    /// A sheet over a window keeps the person from it, but not what's sent to its elements.
    fn unblocked(&self, reference: &str, window: &Handle, seen: &Seen) -> Result<(), Error> {
        let children = window.element.get("AXChildren").map(|all| all.elements());
        let sheet =
            (children.unwrap_or_default().into_iter()).find(|child| child.role() == "AXSheet");
        match sheet {
            Some(sheet) if !seen.element.up().any(|element| element == sheet) => {
                Err(Error::Blocked(describe(reference, seen)))
            }
            _ => Ok(()),
        }
    }

    /// Moves the cursor there first, so a person sees where the agent is about to act, and can
    /// stop it.
    fn go_to(&self, window: &Handle, seen: &Seen, quick: bool) -> Result<(), Error> {
        if let Some(middle) = middle(window, &seen.element) {
            (self.cursor).travel(window.id, place(middle), pace(quick));
        }
        self.going()
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.cursor.leave();
    }
}

/// What a click at a spot in a window goes to.
fn hit(window: &Handle, (x, y): (i32, i32), element: Option<&Element>) -> Hit {
    let over = (list::popups(window).into_iter()).find(|popup| popup.area.contains(x, y));
    let (id, area) = over.map_or((window.id, window.area), |popup| (popup.id, popup.area));
    Hit {
        pid: window.pid,
        window: id,
        area,
        x,
        y,
        web: element.is_some_and(makes_clicks),
    }
}

/// Whether it's of a web page, but not a text in one, where several clicks would select.
fn makes_clicks(element: &Element) -> bool {
    !matches!(
        element.role().as_str(),
        "AXTextField" | "AXTextArea" | "AXComboBox"
    ) && tree::is_web(element)
}

/// The button, link or the like that's at a spot, with its role. Larger things that can be
/// pressed too get a click right there instead.
fn pressable(hit: &Hit) -> Option<(Element, &'static str)> {
    const INSIDE: usize = 6;
    let innermost = Element::app(hit.pid).at(hit.x.into(), hit.y.into())?;
    (innermost.up().take(INSIDE)).find_map(|element| {
        let subrole = element.text("AXSubrole").unwrap_or_default();
        let role = tree::role(&element.role(), &subrole);
        let fits = matches!(
            role,
            "button" | "link" | "checkbox" | "radio" | "tab" | "menuitem"
        );
        (fits && element.can("AXPress")).then_some((element, role))
    })
}

fn focused(pid: i32) -> Option<Element> {
    (Element::app(pid).get("AXFocusedUIElement").ok()?).element()
}

fn has_focus(pid: i32, element: &Element) -> bool {
    focused(pid).is_some_and(|focused| focused.up().any(|focused| focused == *element))
        || element.flag("AXFocused")
}

/// If it's a field whose text can be told soon after each key.
fn field_text(element: &Element) -> Option<String> {
    let is_field = matches!(element.role().as_str(), "AXTextField" | "AXTextArea");
    let password = element.text("AXSubrole").as_deref() == Some("AXSecureTextField");
    (is_field && !password)
        .then(|| element.text("AXValue"))
        .flatten()
}

/// The part of an element that's in its window.
fn visible(window: &Handle, element: &Element) -> Option<area::Area> {
    let part = element.area()?.within(&window.area);
    (!part.is_empty()).then_some(part)
}

fn middle(window: &Handle, element: &Element) -> Option<(i32, i32)> {
    visible(window, element).map(|part| part.middle())
}

fn place((x, y): (i32, i32)) -> Point {
    Point {
        x: x as f32,
        y: y as f32,
    }
}

fn pace(quick: bool) -> Pace {
    if quick { Pace::Quick } else { Pace::Calm }
}

fn closed(window: u32) -> String {
    format!("Window {window} closed.\n")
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

fn ready(window: u32) -> Result<Handle, Error> {
    let handle = list::find(window)?;
    match handle.minimized {
        true => Err(Error::Minimized),
        false => Ok(handle),
    }
}
