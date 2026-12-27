use std::{
    collections::HashMap,
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use crate::{
    CursorStyle, Error, Look, Title,
    motion::{Pace, Path, Point},
    os::{Layer, Screen, Waker, animations, density, shows_at},
    paint::{PRESS, Sprite},
    title::Card,
};

/// An action never waits longer than this for its cursor.
const ARRIVAL_LIMIT: Duration = Duration::from_millis(1200);
/// Short, so it's there to see by its first click.
const FADE_IN: Duration = Duration::from_millis(100);
const FADE_OUT: Duration = Duration::from_millis(250);
/// How long it stays after the agent last used an app. It comes back where it was.
const REST: Duration = Duration::from_secs(60);
/// How much of the pointer shows while something covers the window it works in.
const FAINT: f32 = 0.35;
const FAINT_TIME: Duration = Duration::from_millis(150);
/// The person may cover or uncover that window at any time.
const LOOK_AGAIN: Duration = Duration::from_millis(200);

static NEXT: AtomicU64 = AtomicU64::new(0);
static STAGE: OnceLock<Option<Stage>> = OnceLock::new();

/// An agent's own cursor: a picture above everything that no click can hit.
#[derive(Clone)]
pub(crate) struct Cursor {
    id: u64,
    stage: &'static Stage,
}

/// The one thread that draws every agent's cursor.
struct Stage {
    waker: Waker,
    cues: mpsc::Sender<(u64, Cue)>,
}

enum Cue {
    Enter(CursorStyle),
    Travel(u32, Point, Pace, mpsc::Sender<()>),
    Follow(Path),
    Press,
    Title(Option<Title>),
    Look(Look),
    OnEscape(Box<dyn Fn() + Send>),
    Show,
    Hide,
    Leave,
}

impl Cursor {
    pub fn new(style: CursorStyle) -> Result<Self, Error> {
        let stage = (STAGE.get_or_init(Stage::open).as_ref())
            .ok_or_else(|| Error::Os("the agent's cursor couldn't be shown".into()))?;
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        stage.cue(id, Cue::Enter(style));
        Ok(Self { id, stage })
    }

    /// To a point in a window. Returns once it's there.
    pub fn travel(&self, window: u32, to: Point, pace: Pace) {
        let (arrived, arrival) = mpsc::channel();
        (self.stage).cue(self.id, Cue::Travel(window, to, pace, arrived));
        let _ = arrival.recv_timeout(ARRIVAL_LIMIT);
    }

    /// Without waiting for it.
    pub fn follow(&self, path: Path) {
        self.stage.cue(self.id, Cue::Follow(path));
    }

    pub fn press(&self) {
        self.stage.cue(self.id, Cue::Press);
    }

    pub fn set_title(&self, title: Option<Title>) {
        self.stage.cue(self.id, Cue::Title(title));
    }

    pub fn set_look(&self, look: Look) {
        self.stage.cue(self.id, Cue::Look(look));
    }

    /// Runs on the thread that draws, so it may not wait for anything.
    pub fn on_escape(&self, stop: Box<dyn Fn() + Send>) {
        self.stage.cue(self.id, Cue::OnEscape(stop));
    }

    /// Where it was, if it has been anywhere yet.
    pub fn show(&self) {
        self.stage.cue(self.id, Cue::Show);
    }

    pub fn hide(&self) {
        self.stage.cue(self.id, Cue::Hide);
    }

    pub fn leave(&self) {
        self.stage.cue(self.id, Cue::Leave);
    }
}

impl Stage {
    fn open() -> Option<Self> {
        let (cues, queue) = mpsc::channel();
        let (ready, waker) = mpsc::channel();
        thread::Builder::new()
            .name("agent-cursors".into())
            .spawn(move || {
                let (screen, waker) = Screen::open();
                let _ = ready.send(waker);
                perform(&queue, screen);
            })
            .ok()?;
        Some(Self {
            waker: waker.recv().ok()?,
            cues,
        })
    }

    fn cue(&self, id: u64, cue: Cue) {
        let _ = self.cues.send((id, cue));
        self.waker.wake();
    }
}

fn perform(queue: &mpsc::Receiver<(u64, Cue)>, mut screen: Screen) {
    let mut actors: HashMap<u64, Actor> = HashMap::new();
    loop {
        let now = Instant::now();
        while let Ok((id, cue)) = queue.try_recv() {
            match cue {
                Cue::Enter(style) => match Actor::new(style) {
                    Ok(actor) => {
                        actors.insert(id, actor);
                    }
                    Err(error) => tracing::warn!(%error, "couldn't make an agent's cursor"),
                },
                Cue::Leave => {
                    actors.remove(&id);
                }
                cue => {
                    if let Some(actor) = actors.get_mut(&id) {
                        actor.take(cue, now);
                    }
                }
            }
        }

        // Never what the person types while no agent uses their apps.
        screen.listen(actors.values().any(Actor::can_stop));

        let next = (actors.values_mut().filter_map(|actor| actor.draw(now))).min();
        if screen.wait(next) {
            let now = Instant::now();
            for actor in actors.values_mut().filter(|actor| actor.can_stop()) {
                actor.stop(now);
            }
        }
    }
}

struct Actor {
    window: Layer,
    style: CursorStyle,
    on_escape: Option<Box<dyn Fn() + Send>>,
    sprite: Option<(f32, Sprite)>,
    at: Option<Point>,
    travel: Option<(Path, Instant, mpsc::Sender<()>)>,
    pressed: Option<Instant>,
    /// The window it works in, and where it's headed there.
    goal: Option<(u32, Option<Point>)>,
    covered: bool,
    next_look: Instant,
    /// How much of the pointer shows, from 0 to 1.
    strength: Option<f32>,
    shown: Option<Instant>,
    card: Card,
    hide_at: Instant,
    last_frame: Instant,
    next_frame: Instant,
}

impl Actor {
    fn new(style: CursorStyle) -> Result<Self, Error> {
        let now = Instant::now();
        Ok(Self {
            window: Layer::new()?,
            style,
            on_escape: None,
            sprite: None,
            at: None,
            travel: None,
            pressed: None,
            goal: None,
            covered: false,
            next_look: now,
            strength: None,
            shown: None,
            card: Card::new(now),
            hide_at: now,
            last_frame: now,
            next_frame: now,
        })
    }

    fn take(&mut self, cue: Cue, now: Instant) {
        match cue {
            Cue::Travel(window, to, pace, arrived) => {
                self.goal = Some((window, Some(to)));
                self.travel(to, pace, arrived, now);
            }
            Cue::Follow(path) => self.follow(path, now),
            Cue::Press => self.press(now),
            Cue::Title(title) => self.set_title(title, now),
            Cue::Look(look) if look == self.style.look => {}
            Cue::Look(look) => {
                self.style.look = look;
                self.sprite = None;
                self.next_frame = now;
            }
            Cue::OnEscape(stop) => self.on_escape = Some(stop),
            Cue::Show => self.show(now),
            Cue::Hide => self.hide(now),
            Cue::Enter(_) | Cue::Leave => {}
        }
    }

    fn can_stop(&self) -> bool {
        self.shown.is_some() && self.on_escape.is_some()
    }

    fn stop(&mut self, now: Instant) {
        if let Some(stop) = &self.on_escape {
            stop();
        }
        self.hide(now);
    }

    fn show(&mut self, now: Instant) {
        if self.at.is_some() {
            self.hide_at = now + REST;
            self.next_frame = now;
            self.next_look = now;
            self.shown.get_or_insert(now);
            self.window.raise();
        }
    }

    fn hide(&mut self, now: Instant) {
        // Dropping how it tells of its arrival lets an action that waits for that go on.
        self.travel = None;
        self.set_title(None, now);
        self.hide_at = self.hide_at.min(now);
    }

    fn travel(&mut self, to: Point, pace: Pace, arrived: mpsc::Sender<()>, now: Instant) {
        // The first time it comes in from close by.
        let from = self.at.unwrap_or(Point {
            x: to.x + 140.0,
            y: to.y + 100.0,
        });
        self.at = Some(from);
        self.show(now);
        if from.distance(to) < 1.0 || !animations() {
            self.at = Some(to);
            self.travel = None;
            let _ = arrived.send(());
        } else {
            self.travel = Some((Path::new(from, to, pace), now, arrived));
        }
    }

    fn follow(&mut self, path: Path, now: Instant) {
        // It acts all along the way, not only at its end.
        if let Some((_, spot)) = &mut self.goal {
            *spot = None;
        }
        self.show(now);
        if animations() {
            // Nobody waits for it to arrive.
            self.travel = Some((path, now, mpsc::channel().0));
        } else {
            self.at = Some(path.end());
        }
    }

    fn press(&mut self, now: Instant) {
        self.show(now);
        if self.at.is_some() && animations() {
            self.pressed = Some(now);
        }
    }

    fn set_title(&mut self, title: Option<Title>, now: Instant) {
        self.card.set(title, now);
        self.last_frame = now;
        self.next_frame = now;
        if self.card.has_title() {
            self.show(now);
        }
    }

    /// Whether the window it works in still shows where it is.
    fn look(&mut self, at: Point, now: Instant) {
        if now < self.next_look {
            return;
        }
        self.next_look = now + LOOK_AGAIN;
        if let Some((window, spot)) = self.goal
            && let Some(shows) = shows_at(window, spot.unwrap_or(at))
            && self.covered == shows
        {
            self.covered = !shows;
            self.last_frame = now;
            self.next_frame = now;
        }
    }

    /// Draws the frame for `now` and says how long until it's needed again: zero while something
    /// moves.
    fn draw(&mut self, now: Instant) -> Option<Duration> {
        let (shown, mut at) = (self.shown?, self.at?);
        self.look(at, now);
        if now < self.next_frame {
            return Some(self.next_frame.min(self.next_look) - now);
        }
        if let Some((path, started, arrived)) = &self.travel {
            match path.at(now - *started) {
                Some(point) => at = point,
                None => {
                    at = path.end();
                    let _ = arrived.send(());
                    self.travel = None;
                    self.hide_at = now + REST;
                }
            }
            self.at = Some(at);
        }
        self.pressed = self.pressed.filter(|pressed| now - *pressed < PRESS);

        if self.card.has_title() {
            self.hide_at = now + REST;
        }
        let hiding = now.checked_duration_since(self.hide_at);
        let part = |time: Duration, of: Duration| (time.as_secs_f32() / of.as_secs_f32()).min(1.0);
        let mut opacity = part(now - shown, FADE_IN);
        if let Some(hiding) = hiding.filter(|_| self.travel.is_none()) {
            opacity = opacity.min(1.0 - part(hiding, FADE_OUT));
        }
        if opacity <= 0.0 && hiding.is_some() {
            self.window.hide();
            self.shown = None;
            self.strength = None;
            return None;
        }

        let wanted = if self.covered { FAINT } else { 1.0 };
        let strength = self.strength.map_or(wanted, |strength| {
            let step = part(now - self.last_frame, FAINT_TIME) * (1.0 - FAINT);
            strength + (wanted - strength).clamp(-step, step)
        });
        self.strength = Some(strength);

        self.paint(at, opacity, strength, now);
        let moving = self.travel.is_some()
            || strength != wanted
            || self.pressed.is_some()
            || now - shown < FADE_IN
            || hiding.is_some();
        let wait = if moving {
            Duration::ZERO
        } else {
            let left = self.hide_at - now;
            (self.card.wait()).map_or(left, |wait| wait.min(left))
        };
        self.last_frame = now;
        self.next_frame = now + wait;
        Some(self.next_frame.min(self.next_look) - now)
    }

    fn paint(&mut self, at: Point, opacity: f32, strength: f32, now: Instant) {
        let (scale, pixels) = density(at);
        if self
            .sprite
            .as_ref()
            .is_none_or(|(drawn, _)| *drawn != scale)
        {
            self.sprite = Some((scale, Sprite::new(&self.style, scale)));
        }
        // It slept if it's been longer than that.
        let elapsed = (now - self.last_frame).min(Duration::from_millis(50));
        let in_pixels = Point {
            x: at.x * pixels,
            y: at.y * pixels,
        };
        let card = (self.card).pose(in_pixels, scale, elapsed, animations(), now);
        let pressed = self.pressed.map(|pressed| now - pressed);
        if let Some((_, sprite)) = &self.sprite
            && let Some(picture) = sprite.frame(pressed, strength, card.as_ref())
        {
            self.window.show(at, sprite.tip(), picture, opacity);
        }
    }
}
