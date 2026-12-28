use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    rc::Rc,
    time::Duration,
};

use gpui::{
    AnyElement, App, ContentMask, Hsla, IntoElement, PathBuilder, Pixels, Point, SharedString,
    Styled, Window, canvas, point, px,
};
use protocol::{ItemId, TurnId};
use theme::ActiveTheme;
use ui::{Color, FrameClock, MarkFrame, MarkLine, MarkSpinnerMode, ease_out_cubic};

pub(crate) const MARK: Pixels = px(14.);

const CLOSE: f32 = 0.12;
const BREAK: f32 = 0.35;
const GLOW: f32 = 0.18;
const GLOWING: f32 = 0.85;
const GROW: Duration = Duration::from_millis(240);
const POP: Duration = Duration::from_millis(280);
// The mark is off the row's glyph by then.
const POP_AFTER: Duration = Duration::from_millis(110);
const SWAP: Duration = Duration::from_millis(260);
const SHIFT: Duration = Duration::from_millis(240);

// The end that leads is quicker than the one that follows, which stretches the line on its way.
const LEAD: f32 = 19.;
const FOLLOW: f32 = 11.;
const SPRING_STEP: f32 = 1. / 240.;
const SETTLED: f32 = 0.02;
// A line going into a mark is gone at this length.
const JOINED: f32 = 0.06;
// Rows further apart than this have an answer between them.
const FAR: Pixels = px(240.);
// Rows are this close when nothing is between them.
const NEXT_ROW: Pixels = px(40.);
// How far left of the marks' middle a line runs past the rows in between: beside their icons
// and text.
const LANE: Pixels = px(12.);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Stop {
    Status,
    // By its first item.
    Row(ItemId),
    // Under the answer of a turn that ended, where its status row was.
    Footer(TurnId),
    // A status row that was there; the next turn has one of its own.
    Gone,
}

type Places = Rc<RefCell<HashMap<Stop, Point<Pixels>>>>;

#[derive(Default)]
pub(crate) struct Trail {
    clock: FrameClock,
    now: Duration,
    resting: Vec<Resting>,
    flights: Vec<Flight>,
    turn: Option<TurnId>,
    // The rows as of the last `go`, to tell new ones.
    rows: HashSet<ItemId>,
    left: HashMap<Stop, Duration>,
    grown: HashMap<Stop, Duration>,
    // The status row's words, on the row that took its place.
    swapped: Option<(Stop, SharedString, Duration)>,
    // Where the rows' glyphs are in the frame being drawn.
    places: Places,
}

#[derive(Clone, Copy, Debug)]
struct Node {
    stop: Stop,
    at: Option<Point<Pixels>>,
}

struct Resting {
    node: Node,
    since: Duration,
    // Where in its round it was then.
    phase: f32,
    landed: bool,
    asked: Option<Duration>,
    // When, and how far it had broken.
    answered: Option<(Duration, f32)>,
    // Where the mark was when its row became another one.
    from: Option<(Point<Pixels>, Duration)>,
}

#[derive(Clone)]
pub(crate) struct Look {
    frame: MarkFrame,
    glow: f32,
    warm: f32,
    // Where it still comes from, and how much of the way is left.
    from: Option<(Point<Pixels>, f32)>,
}

#[derive(Default)]
pub(crate) struct Spot {
    pub mark: Option<Look>,
    // The mark is there or on its way, so the row's own icon isn't.
    pub taken: bool,
    pub icon: Option<f32>,
    pub grown: Option<f32>,
    pub swapped: Option<(SharedString, f32)>,
}

#[derive(Clone, Copy, Debug)]
struct Spring {
    at: f32,
    speed: f32,
}

impl Spring {
    fn new(at: f32) -> Self {
        Self { at, speed: 0. }
    }

    // Critically damped.
    fn step(&mut self, to: f32, stiffness: f32, dt: f32) {
        self.speed += (stiffness * stiffness * (to - self.at) - 2. * stiffness * self.speed) * dt;
        self.at += self.speed * dt;
    }
}

// A line between `tail` and `head` along its nodes. At `n` it's at the start of node `n`'s mark,
// at `n + 0.5` at its end, and from there on its way to the next node.
#[derive(Clone)]
struct Flight {
    nodes: Vec<Node>,
    head: Spring,
    tail: Spring,
    to: (f32, f32),
    lands: Option<Stop>,
    // What the mark looked like when it left.
    start: MarkFrame,
    warm: f32,
    age: f32,
    // The end of a turn: it runs off, on a row that isn't about it.
    ends: bool,
    // Frames it waited for its rows to be drawn.
    waited: u8,
}

impl Flight {
    fn new(nodes: Vec<Node>, (head, tail): (f32, f32), to: (f32, f32), start: MarkFrame) -> Self {
        Self {
            nodes,
            head: Spring::new(head),
            tail: Spring::new(tail),
            to,
            lands: None,
            start,
            warm: 0.,
            age: 0.,
            ends: false,
            waited: 0,
        }
    }

    fn arrived(&self) -> bool {
        if self.to.0 == self.to.1 && self.head.at - self.tail.at < JOINED {
            return true;
        }
        let left = (self.head.at - self.to.0).abs() + (self.tail.at - self.to.1).abs();
        left < SETTLED
    }

    // The nodes the rest of the way goes past.
    fn ahead(&self) -> &[Node] {
        let last = self.nodes.len() - 1;
        let from = (self.tail.at.min(self.to.1).max(0.) as usize).min(last);
        let to = (self.head.at.max(self.to.0) as usize).min(last);
        &self.nodes[from..=to]
    }

    fn step(&mut self, dt: f32) {
        self.age += dt;
        // Back up, the tail leads.
        let (head, tail) = match self.ends || self.to.1 < self.tail.at - 0.01 {
            true => (FOLLOW, LEAD),
            false => (LEAD, FOLLOW),
        };
        self.head.step(self.to.0, head, dt);
        self.tail.step(self.to.1, tail, dt);
    }

    fn point(&self, at: f32) -> Option<Point<Pixels>> {
        let last = self.nodes.len() - 1;
        let node = (at.max(0.) as usize).min(last);
        let along = at - node as f32;
        let mark = |ix: usize| {
            let node: &Node = self.nodes.get(ix)?;
            Some(MarkLine::sized(node.at?, MARK))
        };
        let from = mark(node)?;
        if along <= 0.5 || node == last {
            return Some(from.at((along * 2.).clamp(0., 1.)));
        }
        Some(link(&from, &mark(node + 1)?, along * 2. - 1.))
    }

    fn paint(&self, color: Hsla, window: &mut Window) {
        let frame = self.start.closing((self.age / CLOSE).min(1.));
        let (tail, length) = (self.tail.at, self.head.at - self.tail.at);
        for (from, to) in frame.spans {
            let (from, to) = (tail + length * from, tail + length * to);
            if to - from < 0.004 {
                continue;
            }
            let steps = ((to - from) / 0.0125).ceil().max(2.);
            let points = (0..=steps as usize)
                .map(|step| self.point(from + (to - from) * step as f32 / steps))
                .collect::<Option<Vec<_>>>();
            let Some(points) = points else {
                return;
            };
            let mut path = PathBuilder::stroke(MarkLine::sized(points[0], MARK).stroke());
            path.move_to(points[0]);
            for point in &points[1..] {
                path.line_to(*point);
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, color.opacity(frame.opacity));
            }
        }
    }
}

// The way from the end of one mark, which points down, to the start of a lower one, which comes
// from above.
fn link(from: &MarkLine, to: &MarkLine, t: f32) -> Point<Pixels> {
    let (start, end) = (from.at(1.), to.at(0.));
    let down = |by: Pixels| point(px(0.), by);
    if to.center.y - from.center.y < NEXT_ROW {
        let bend = down((end.y - start.y) * 0.6);
        return curve([start, start + bend, end - bend, end], t);
    }
    let lane = from.center.x - LANE;
    let (top, bottom) = (point(lane, start.y + px(13.)), point(lane, end.y - px(12.)));
    // Each about as long as its curve, for an even speed.
    let (out, back) = (px(24.), px(14.));
    let along = (out + (bottom.y - top.y) + back) * t;
    if along < out {
        let bends = [start, start + down(px(9.)), top - down(px(8.)), top];
        curve(bends, along / out)
    } else if along < out + (bottom.y - top.y) {
        top + down(along - out)
    } else {
        let bends = [bottom, bottom + down(px(7.)), end - down(px(7.)), end];
        curve(bends, (along - out - (bottom.y - top.y)) / back)
    }
}

fn curve(points: [Point<Pixels>; 4], t: f32) -> Point<Pixels> {
    let left = 1. - t;
    let [a, b, c, d] = points;
    a * (left * left * left)
        + b * (3. * left * left * t)
        + c * (3. * left * t * t)
        + d * (t * t * t)
}

impl Resting {
    fn new(node: Node, now: Duration, landed: bool) -> Self {
        Self {
            node,
            since: now,
            phase: if landed { MarkSpinnerMode::WHOLE } else { 0. },
            landed,
            asked: None,
            answered: None,
            from: None,
        }
    }

    fn round(&self, now: Duration) -> MarkFrame {
        let rounds = (now - self.since).as_secs_f32() / MarkSpinnerMode::PERIOD;
        MarkSpinnerMode::Working.frame((self.phase + rounds).fract())
    }

    // How far it has broken in two.
    fn broken(&self, now: Duration) -> f32 {
        let since = |at: Duration| (now - at).as_secs_f32();
        match (self.asked, self.answered) {
            (Some(asked), _) => ((since(asked) - CLOSE) / BREAK).clamp(0., 1.),
            (None, Some((answered, broken))) => (broken - since(answered) / BREAK).max(0.),
            (None, None) => 0.,
        }
    }

    fn ask(&mut self, asks: bool, now: Duration) {
        match (asks, self.asked) {
            (true, None) => {
                self.answered = None;
                self.asked = Some(now);
            }
            (false, Some(_)) => {
                self.answered = Some((now, self.broken(now)));
                self.asked = None;
            }
            _ => {}
        }
    }

    // Joined again, it goes on from the whole mark.
    fn settle(&mut self, now: Duration) {
        if self.answered.is_some() && self.broken(now) <= 0. {
            self.answered = None;
            self.since = now;
            self.phase = MarkSpinnerMode::WHOLE;
            self.landed = false;
        }
        if (self.from).is_some_and(|(_, since)| now - since >= SHIFT) {
            self.from = None;
        }
    }

    // Whether it changes faster than its rounds do.
    fn hurries(&self, now: Duration) -> bool {
        let broken = self.broken(now);
        self.from.is_some()
            || self.answered.is_some()
            || (self.asked.is_some() && broken < 1.)
            || self.glow(now) > 0.
    }

    fn glow(&self, now: Duration) -> f32 {
        match self.landed {
            true => (1. - (now - self.since).as_secs_f32() / GLOW).max(0.),
            false => 0.,
        }
    }

    fn look(&self, now: Duration) -> Look {
        let broken = self.broken(now);
        let frame = match (self.asked, self.answered) {
            (Some(asked), _) => {
                let since = (now - asked).as_secs_f32();
                if since < CLOSE {
                    self.round(asked).closing(since / CLOSE)
                } else if broken < 1. {
                    MarkFrame::breaking(broken)
                } else {
                    // From its brightest, where the break leaves it.
                    let rounds = (since - CLOSE - BREAK) / MarkSpinnerMode::PERIOD;
                    MarkSpinnerMode::Waiting.frame((0.5 + rounds).fract())
                }
            }
            (None, Some(_)) => MarkFrame::breaking(broken),
            (None, None) => self.round(now),
        };
        Look {
            frame,
            glow: self.glow(now),
            warm: broken,
            from: (self.from).map(|(from, since)| {
                let t = ((now - since).as_secs_f32() / SHIFT.as_secs_f32()).min(1.);
                (from, 1. - ease_out_cubic(t))
            }),
        }
    }
}

impl Look {
    fn still(asks: bool) -> Self {
        let mode = match asks {
            true => MarkSpinnerMode::Waiting,
            false => MarkSpinnerMode::Working,
        };
        Self {
            frame: mode.still(),
            glow: 0.,
            warm: if asks { 1. } else { 0. },
            from: None,
        }
    }

    pub fn paint(&self, center: Point<Pixels>, window: &mut Window, cx: &App) {
        let center = match self.from {
            Some((from, left)) => center + point(px(0.), (from.y - center.y) * left),
            None => center,
        };
        let color = color(self.glow, self.warm, cx);
        MarkLine::sized(center, MARK).paint_frame(self.frame, color, window);
    }
}

fn color(glow: f32, warm: f32, cx: &App) -> Hsla {
    let colors = &cx.theme().colors;
    let lit = colors.muted.blend(colors.text.opacity(glow * GLOWING));
    lit.blend(Color::Warning.hsla(cx).opacity(warm))
}

impl Trail {
    pub fn clear(&mut self) {
        self.resting.clear();
        self.flights.clear();
        self.rows.clear();
        self.left.clear();
        self.grown.clear();
        self.swapped = None;
    }

    pub fn stops(&self) -> impl Iterator<Item = Stop> {
        let resting = self.resting.iter().map(|resting| resting.node.stop);
        resting.chain(self.flights.iter().filter_map(|flight| flight.lands))
    }

    pub fn is_on(&self, stop: Stop) -> bool {
        self.stops().any(|on| on == stop)
    }

    // `stops` from the top down. `rows` are all of the turn's that could be one, and `row_of` the
    // one that has an item now, as calls fold into a row with others. `words` are the status
    // row's until now.
    pub fn go(
        &mut self,
        turn: Option<TurnId>,
        stops: &[Stop],
        rows: HashSet<ItemId>,
        row_of: impl Fn(ItemId) -> Option<ItemId>,
        words: Option<SharedString>,
        animate: bool,
    ) {
        let now = self.now;
        let before = std::mem::replace(&mut self.turn, turn);
        if !animate {
            let rests = stops.iter().map(|&stop| Node { stop, at: None });
            let resting = std::mem::take(&mut self.resting);
            let (kept, _): (Vec<_>, Vec<_>) =
                (resting.into_iter()).partition(|resting| stops.contains(&resting.node.stop));
            self.clear();
            self.rows = rows;
            for node in rests {
                if !kept.iter().any(|resting| resting.node.stop == node.stop) {
                    self.resting.push(Resting::new(node, now, false));
                }
            }
            self.resting.extend(kept);
            return;
        }
        let known = std::mem::replace(&mut self.rows, rows);
        self.follow(&row_of);
        // Nothing runs off a row's glyph at the end of a turn, so its icon is back at once.
        let left = match stops.is_empty() {
            true => now.saturating_sub(POP_AFTER),
            false => now,
        };
        if stops.is_empty() {
            // The rows they're between fold away.
            for stop in self.flights.iter().filter_map(|flight| flight.lands) {
                self.left.insert(stop, left);
            }
            self.flights.retain(|flight| flight.ends);
        }
        let on: Vec<Stop> = self.stops().collect();
        let mut gone: Vec<Stop> = (on.iter().copied())
            .filter(|stop| !stops.contains(stop))
            .collect();
        let stayed: Vec<Stop> = (stops.iter().copied())
            .filter(|stop| on.contains(stop))
            .collect();
        let mut fresh: Vec<Stop> = (stops.iter().copied())
            .filter(|stop| !on.contains(stop))
            .collect();
        let is_new = |stop: Stop| match stop {
            Stop::Status | Stop::Footer(_) | Stop::Gone => true,
            Stop::Row(id) => !known.contains(&id),
        };
        // The next row is where the status row was.
        if let Some(ix) = gone.iter().position(|stop| *stop == Stop::Status)
            && !fresh.is_empty()
        {
            gone.remove(ix);
            let row = fresh.remove(0);
            self.rename(Stop::Status, row);
            if let Some(words) = words.filter(|_| is_new(row)) {
                self.swapped = Some((row, words, now));
            }
        }
        for stop in gone {
            self.left.insert(stop, left);
            if !fresh.is_empty() {
                let next = fresh.remove(0);
                self.run(stop, next);
                if is_new(next) {
                    self.grown.insert(next, now);
                }
            } else if let Some(near) = stayed.last() {
                self.join(stop, *near);
            } else {
                self.run_off(stop, before);
            }
            if stop == Stop::Status {
                self.rename(stop, Stop::Gone);
            }
        }
        for stop in fresh {
            match stayed.last() {
                Some(from) if self.split(*from, stop) => {
                    if is_new(stop) {
                        self.grown.insert(stop, now);
                    }
                }
                _ => {
                    let node = Node { stop, at: None };
                    self.resting.push(Resting::new(node, now, false));
                }
            }
        }
    }

    pub fn ask(&mut self, asks: impl Fn(Stop) -> bool) {
        let now = self.now;
        for resting in &mut self.resting {
            resting.ask(asks(resting.node.stop), now);
        }
    }

    // Rows that became part of another take their marks there.
    fn follow(&mut self, row_of: &impl Fn(ItemId) -> Option<ItemId>) {
        let stops: Vec<Stop> = self.stops().collect();
        for stop in stops {
            if let Stop::Row(id) = stop
                && let Some(row) = row_of(id)
                && row != id
            {
                self.rename(stop, Stop::Row(row));
            }
        }
        for flight in &mut self.flights {
            for node in &mut flight.nodes {
                if let Stop::Row(id) = node.stop
                    && let Some(row) = row_of(id)
                {
                    node.stop = Stop::Row(row);
                }
            }
        }
    }

    fn rename(&mut self, stop: Stop, to: Stop) {
        let now = self.now;
        if self.is_on(to) {
            self.resting.retain(|resting| resting.node.stop != stop);
            self.flights.retain(|flight| flight.lands != Some(stop));
            return;
        }
        for resting in &mut self.resting {
            if resting.node.stop == stop {
                resting.node.stop = to;
                resting.from = (resting.node.at).map(|at| (at, now));
            }
        }
        for flight in &mut self.flights {
            if flight.lands == Some(stop) {
                flight.lands = Some(to);
            }
            for node in &mut flight.nodes {
                if node.stop == stop {
                    node.stop = to;
                }
            }
        }
        if let Some(since) = self.grown.remove(&stop) {
            self.grown.insert(to, since);
        }
    }

    fn take(&mut self, stop: Stop) -> Option<Resting> {
        let ix = (self.resting.iter()).position(|resting| resting.node.stop == stop)?;
        Some(self.resting.remove(ix))
    }

    fn place(&self, stop: Stop) -> Option<Point<Pixels>> {
        let resting = self.resting.iter().map(|resting| resting.node);
        let flying = self.flights.iter().flat_map(|f| f.nodes.iter().copied());
        (resting.chain(flying))
            .find(|node| node.stop == stop && node.at.is_some())?
            .at
    }

    fn run(&mut self, from: Stop, to: Stop) {
        let next = Node { stop: to, at: None };
        if let Some(flight) = (self.flights.iter_mut()).find(|flight| flight.lands == Some(from)) {
            // Quick calls: the line runs on without stopping.
            flight.nodes.push(next);
            flight.to = (flight.to.0 + 1., flight.to.1 + 1.);
            flight.lands = Some(to);
            flight.waited = 0;
            return;
        }
        let Some(resting) = self.take(from) else {
            return;
        };
        let look = resting.look(self.now);
        self.flights.push(Flight {
            lands: Some(to),
            warm: look.warm,
            ..Flight::new(vec![resting.node, next], (0.5, 0.), (1.5, 1.), look.frame)
        });
    }

    // A second line grows out of a mark's end, also of one that's about to be there. `false`
    // without that mark.
    fn split(&mut self, from: Stop, to: Stop) -> bool {
        if !self.is_on(from) {
            return false;
        }
        let from = Node {
            stop: from,
            at: self.place(from),
        };
        let nodes = vec![from, Node { stop: to, at: None }];
        self.flights.push(Flight {
            lands: Some(to),
            ..Flight::new(nodes, (0.5, 0.5), (1.5, 1.), MarkFrame::WHOLE)
        });
        true
    }

    // The line goes into the mark of a call that still runs.
    fn join(&mut self, stop: Stop, near: Stop) {
        let above = match (self.place(stop), self.place(near)) {
            (Some(from), Some(to)) => to.y < from.y,
            _ => {
                self.take(stop);
                self.flights.retain(|flight| flight.lands != Some(stop));
                return;
            }
        };
        if let Some(ix) = (self.flights.iter()).position(|flight| flight.lands == Some(stop)) {
            let flight = &mut self.flights[ix];
            flight.lands = None;
            if above && flight.nodes[0].stop == near {
                flight.to = (0.5, 0.5);
            } else {
                self.flights.remove(ix);
            }
            return;
        }
        let near = Node {
            stop: near,
            at: self.place(near),
        };
        let Some(resting) = self.take(stop) else {
            return;
        };
        let look = resting.look(self.now);
        let flight = match above {
            true => Flight::new(vec![near, resting.node], (1.5, 1.), (0.5, 0.5), look.frame),
            false => Flight::new(vec![resting.node, near], (0.5, 0.), (1., 1.), look.frame),
        };
        self.flights.push(Flight {
            warm: look.warm,
            ..flight
        });
    }

    // Only from the status row: any other folds away with the turn's work, and what's then in its
    // place is the answer.
    fn run_off(&mut self, stop: Stop, turn: Option<TurnId>) {
        let Some(resting) = self.take(stop) else {
            return;
        };
        if let (Stop::Status, Some(turn)) = (stop, turn) {
            let look = resting.look(self.now);
            let node = Node {
                stop: Stop::Footer(turn),
                ..resting.node
            };
            self.flights.push(Flight {
                warm: look.warm,
                ends: true,
                ..Flight::new(vec![node], (0.5, 0.), (0.5, 0.5), look.frame)
            });
        }
    }

    // Once per frame, before the rows; whether something still moves.
    pub fn tick(&mut self) -> bool {
        let now = self.clock.tick();
        self.step(now)
    }

    fn step(&mut self, now: Duration) -> bool {
        let before = std::mem::replace(&mut self.now, now);
        let mut dt = (now - before).as_secs_f32();
        let places = self.places.take();
        for node in (self.resting.iter_mut().map(|resting| &mut resting.node))
            .chain(self.flights.iter_mut().flat_map(|f| f.nodes.iter_mut()))
        {
            if let Some(at) = places.get(&node.stop) {
                node.at = Some(*at);
            }
        }
        let mut landed = Vec::new();
        self.flights.retain_mut(|flight| {
            if flight.nodes.iter().any(|node| node.at.is_none()) {
                // It was made after the last frame; the rows are in the next one.
                flight.waited += 1;
                if flight.waited > 2 {
                    landed.extend(flight.lands.map(|stop| (stop, None, false)));
                    return false;
                }
                return true;
            }
            let apart = |pair: &[Node]| {
                let (from, to) = (
                    pair[0].at.unwrap_or_default(),
                    pair[1].at.unwrap_or_default(),
                );
                to.y - from.y < MARK || to.y - from.y > FAR
            };
            if flight.ahead().windows(2).any(apart) {
                let at = flight.nodes.last().and_then(|node| node.at);
                landed.extend(flight.lands.map(|stop| (stop, at, false)));
                return false;
            }
            while dt > 0. {
                flight.step(dt.min(SPRING_STEP));
                dt -= SPRING_STEP;
            }
            dt = (now - before).as_secs_f32();
            if !flight.arrived() {
                return true;
            }
            let at = flight.nodes.last().and_then(|node| node.at);
            landed.extend(flight.lands.map(|stop| (stop, at, true)));
            false
        });
        for (stop, at, landed) in landed {
            (self.resting).push(Resting::new(Node { stop, at }, now, landed));
        }
        for resting in &mut self.resting {
            resting.settle(now);
        }
        self.left.retain(|_, since| now - *since < POP_AFTER + POP);
        self.grown.retain(|_, since| now - *since < GROW);
        if (self.swapped.as_ref()).is_some_and(|(_, _, since)| now - *since >= SWAP) {
            self.swapped = None;
        }
        !self.flights.is_empty()
            || !self.left.is_empty()
            || !self.grown.is_empty()
            || self.swapped.is_some()
            || self.resting.iter().any(|resting| resting.hurries(now))
    }

    pub fn spot(&self, stop: Stop, cx: &App) -> Spot {
        let now = self.now;
        let part = |since: Duration, of: Duration| {
            (now.saturating_sub(since).as_secs_f32() / of.as_secs_f32()).min(1.)
        };
        let resting = (self.resting.iter()).find(|resting| resting.node.stop == stop);
        Spot {
            mark: resting.map(|resting| match cx.reduce_motion() {
                true => Look::still(resting.asked.is_some()),
                false => resting.look(now),
            }),
            taken: self.is_on(stop),
            icon: (self.left.get(&stop)).map(|since| part(*since + POP_AFTER, POP)),
            grown: (self.grown.get(&stop)).map(|since| ease_out_cubic(part(*since, GROW))),
            swapped: (self.swapped.as_ref())
                .filter(|(row, ..)| *row == stop)
                .map(|(_, words, since)| (words.clone(), ease_out_cubic(part(*since, SWAP)))),
        }
    }

    pub fn brings(&self, stop: Stop) -> bool {
        self.is_on(stop) || self.left.contains_key(&stop)
    }

    pub fn placed(&self, stop: Stop) -> impl Fn(Point<Pixels>) + 'static {
        let places = self.places.clone();
        move |at| {
            places.borrow_mut().insert(stop, at);
        }
    }

    // Goes after the rows, as they say where they are first.
    pub fn overlay(&self) -> Option<AnyElement> {
        if self.flights.is_empty() {
            return None;
        }
        let (mut flights, places) = (self.flights.clone(), self.places.clone());
        let paint = canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                let places = places.borrow();
                // Without its row there's no telling what's in its place.
                flights.retain(|flight| !flight.ends || places.contains_key(&flight.nodes[0].stop));
                for flight in &mut flights {
                    for node in &mut flight.nodes {
                        node.at = places.get(&node.stop).copied().or(node.at);
                    }
                }
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    for flight in &flights {
                        let gone = (flight.age / GLOW).min(1.);
                        let lit = if flight.ends { 0. } else { gone };
                        let warm = flight.warm * (1. - gone);
                        flight.paint(color(lit, warm, cx), window);
                    }
                });
            },
        );
        Some(paint.absolute().inset_0().size_full().into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROW: f32 = 26.;

    struct Rows {
        trail: Trail,
        rows: Vec<Stop>,
        turn: TurnId,
    }

    impl Rows {
        fn new() -> Self {
            let mut this = Self {
                trail: Trail::default(),
                rows: Vec::new(),
                turn: TurnId::generate(),
            };
            this.go(&[Stop::Status], &[Stop::Status]);
            this.wait(1.);
            this
        }

        fn go(&mut self, rows: &[Stop], on: &[Stop]) {
            self.rows = rows.to_vec();
            let ids = (rows.iter())
                .filter_map(|stop| match stop {
                    Stop::Row(id) => Some(*id),
                    _ => None,
                })
                .collect();
            let words = Some("Thinking".into());
            let turn = (!on.is_empty()).then_some(self.turn);
            self.trail.go(turn, on, ids, Some, words, true);
        }

        // As drawing frames does.
        fn frame(&mut self, dt: f32) {
            let now = self.trail.now + Duration::from_secs_f32(dt);
            self.trail.step(now);
            for (ix, stop) in self.rows.iter().enumerate() {
                self.trail.placed(*stop)(point(px(7.), px(ROW * ix as f32)));
            }
        }

        fn wait(&mut self, seconds: f32) {
            for _ in 0..(seconds * 60.) as usize {
                self.frame(1. / 60.);
            }
        }

        fn resting(&self) -> Vec<Stop> {
            self.trail.resting.iter().map(|r| r.node.stop).collect()
        }
    }

    fn row() -> Stop {
        Stop::Row(ItemId::generate())
    }

    #[test]
    fn the_next_call_takes_the_status_rows_place_without_a_flight() {
        let (mut rows, a) = (Rows::new(), row());
        rows.go(&[a], &[a]);
        assert_eq!(rows.resting(), [a]);
        assert!(rows.trail.flights.is_empty());
        assert!(rows.trail.swapped.is_some());
    }

    #[test]
    fn it_runs_on_through_quick_calls_as_one_line() {
        let (mut rows, a, b, c) = (Rows::new(), row(), row(), row());
        rows.go(&[a], &[a]);
        rows.wait(0.5);
        rows.go(&[a, b], &[b]);
        rows.wait(0.1);
        rows.go(&[a, b, c], &[c]);
        assert_eq!(rows.trail.flights.len(), 1);
        assert!(rows.trail.is_on(c) && !rows.trail.is_on(b));
        rows.wait(1.5);
        assert_eq!(rows.resting(), [c]);
        assert!(rows.trail.flights.is_empty());
    }

    #[test]
    fn a_second_call_splits_it_and_joins_again() {
        let (mut rows, a, b) = (Rows::new(), row(), row());
        rows.go(&[a], &[a]);
        rows.wait(0.5);
        rows.go(&[a, b], &[a, b]);
        assert_eq!(rows.resting(), [a]);
        rows.wait(1.5);
        assert_eq!(rows.resting(), [a, b]);
        rows.go(&[a, b], &[a]);
        assert_eq!(rows.trail.flights.len(), 1);
        rows.wait(1.5);
        assert_eq!(rows.resting(), [a]);
        assert!(rows.trail.flights.is_empty());
    }

    #[test]
    fn it_breaks_while_a_row_asks_and_joins_once_answered() {
        let (mut rows, a) = (Rows::new(), row());
        rows.go(&[a], &[a]);
        rows.trail.ask(|_| true);
        rows.wait(1.);
        assert_eq!(rows.trail.resting[0].broken(rows.trail.now), 1.);
        rows.trail.ask(|_| false);
        rows.wait(1.);
        assert!(rows.trail.resting[0].answered.is_none());
        assert!(!rows.trail.resting[0].hurries(rows.trail.now));
    }

    #[test]
    fn it_runs_off_under_the_answer_when_the_turn_ends() {
        let mut rows = Rows::new();
        let footer = Stop::Footer(rows.turn);
        rows.go(&[footer], &[]);
        assert_eq!(rows.trail.flights[0].nodes[0].stop, footer);
        rows.wait(0.05);
        // The work above folds, which moves it.
        rows.rows = vec![Stop::Gone, footer];
        rows.wait(0.05);
        let at = rows.trail.flights[0].nodes[0].at.unwrap();
        assert_eq!(at.y, px(ROW));
        rows.wait(0.5);
        assert!(rows.trail.flights.is_empty() && rows.resting().is_empty());
    }

    #[test]
    fn it_goes_with_a_call_the_turn_ends_on() {
        let (mut rows, a, b) = (Rows::new(), row(), row());
        rows.go(&[a], &[a]);
        rows.wait(0.5);
        rows.go(&[a], &[]);
        assert!(rows.trail.flights.is_empty() && rows.resting().is_empty());
        assert!(rows.trail.left.contains_key(&a));

        rows.go(&[a], &[a]);
        rows.wait(0.5);
        rows.go(&[a, b], &[b]);
        rows.wait(0.05);
        assert_eq!(rows.trail.flights.len(), 1);
        rows.go(&[a, b], &[]);
        assert!(rows.trail.flights.is_empty() && rows.resting().is_empty());
        assert!(rows.trail.left.contains_key(&b));
    }

    #[test]
    fn a_call_folding_into_a_row_with_others_keeps_the_mark() {
        let (mut rows, a, b) = (Rows::new(), ItemId::generate(), ItemId::generate());
        let (first, second) = (Stop::Row(a), Stop::Row(b));
        rows.go(&[first], &[first]);
        rows.wait(0.5);
        rows.go(&[first, second], &[second]);
        rows.wait(1.5);
        rows.rows = vec![first];
        let folded = |_| Some(a);
        (rows.trail).go(
            Some(rows.turn),
            &[first],
            HashSet::from([a]),
            folded,
            None,
            true,
        );
        assert_eq!(rows.resting(), [first]);
        assert!(rows.trail.flights.is_empty());
    }

    #[test]
    fn a_line_keeps_within_its_rows() {
        let at = |y: f32| MarkLine::sized(point(px(7.), px(y)), MARK);
        for apart in [ROW, ROW * 3.] {
            let (from, to) = (at(0.), at(apart));
            assert_eq!(link(&from, &to, 0.), from.at(1.));
            let end = link(&from, &to, 1.) - to.at(0.);
            assert!(end.x.abs() < px(0.01) && end.y.abs() < px(0.01));
            let mut above = px(0.);
            for step in 0..=100 {
                let at = link(&from, &to, step as f32 / 100.);
                assert!(at.y >= above, "it only goes down");
                assert!(at.x >= px(-6.) && at.x <= px(14.));
                above = at.y;
            }
        }
    }
}
