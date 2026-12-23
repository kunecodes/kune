use std::{
    cell::{Cell, RefCell},
    ops::Range,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    App, Bounds, CursorStyle, DispatchPhase, Element, ElementId, EntityId, GlobalElementId, Hitbox,
    HitboxBehavior, Hsla, InspectorElementId, LayoutId, ListOffset, ListState, MouseButton,
    MouseDownEvent, MouseExitEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Position,
    ScrollEvent, ScrollHandle, ScrollSource, Size, Style, Task, Window, fill, point, px, size,
};
use theme::ActiveTheme;

const INSET: Pixels = px(2.);
const MIN_THUMB: Pixels = px(24.);
const MARK: Pixels = px(2.);
const MIN_MARK: Pixels = px(4.);
const HIDE_DELAY: Duration = Duration::from_millis(1000);
const FADE: Duration = Duration::from_millis(150);
const MAX_FRAME: Duration = Duration::from_millis(32);
const WHEEL_RATE: f32 = 30.;
const WHEEL_SPIN: Duration = Duration::from_millis(120);

thread_local! {
    /// The display's frame interval, as measured between eased wheel frames.
    static FRAME_INTERVAL: Cell<Duration> = const { Cell::new(Duration::from_millis(8)) };
    static LAST_FRAME: Cell<Option<Instant>> = const { Cell::new(None) };
}

fn measure_frame(now: Instant) {
    let last = LAST_FRAME.with(|last| last.replace(Some(now)));
    if let Some(gap) = last.map(|last| now - last)
        && gap > Duration::from_millis(2)
        && gap < Duration::from_millis(40)
    {
        FRAME_INTERVAL
            .with(|interval| interval.set(interval.get().mul_f32(0.8) + gap.mul_f32(0.2)));
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScrollbarSize {
    Small,
    #[default]
    Medium,
}

impl ScrollbarSize {
    fn thickness(self) -> Pixels {
        match self {
            ScrollbarSize::Small => px(4.),
            ScrollbarSize::Medium => px(6.),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Axis {
    Vertical,
    Horizontal,
}

impl Axis {
    fn of_point(self, point: Point<Pixels>) -> Pixels {
        match self {
            Axis::Vertical => point.y,
            Axis::Horizontal => point.x,
        }
    }

    fn of_size(self, size: Size<Pixels>) -> Pixels {
        match self {
            Axis::Vertical => size.height,
            Axis::Horizontal => size.width,
        }
    }

    fn set_offset(self, target: &ScrollTarget, along: Pixels) {
        let mut offset = target.offset();
        match self {
            Axis::Vertical => offset.y = along,
            Axis::Horizontal => offset.x = along,
        }
        target.set_offset(offset);
    }

    fn clamp_offset(self, target: &ScrollTarget, along: Pixels) -> Pixels {
        along.max(-self.of_point(target.max_offset())).min(px(0.))
    }
}

/// What a [`Scrollbar`] scrolls: a div's `ScrollHandle` (`.track_scroll`) or a `list`'s
/// `ListState`.
#[derive(Clone)]
pub enum ScrollTarget {
    Handle(ScrollHandle),
    List(ListState),
    Area(ScrollArea),
    Other(Rc<dyn Scrolled>),
}

// Something else that scrolls, with offsets as a `ScrollHandle` has them.
pub trait Scrolled {
    fn bounds(&self) -> Bounds<Pixels>;
    fn max_offset(&self) -> Point<Pixels>;
    fn offset(&self) -> Point<Pixels>;
    fn set_offset(&self, offset: Point<Pixels>);
}

// Something to find in the content, from where to where in it: 0 is its start and 1 its end.
#[derive(Clone, Debug, PartialEq)]
pub struct ScrollMark {
    pub range: Range<f32>,
    pub color: Hsla,
}

// For an element that scrolls and draws its content itself, with its end as the fixed point:
// content added while at the end isn't scrolling. It publishes where it stands with `set` each
// frame, and reads `from_end` to follow the scrollbar.
#[derive(Clone, Default)]
pub struct ScrollArea(Rc<Cell<Area>>);

#[derive(Clone, Copy, Default)]
struct Area {
    bounds: Bounds<Pixels>,
    max: Pixels,
    from_end: Pixels,
}

impl ScrollArea {
    pub fn set(&self, bounds: Bounds<Pixels>, max: Pixels, from_end: Pixels) {
        self.0.set(Area {
            bounds,
            max,
            from_end,
        });
    }

    pub fn from_end(&self) -> Pixels {
        self.0.get().from_end
    }
}

impl From<&ScrollArea> for ScrollTarget {
    fn from(area: &ScrollArea) -> Self {
        ScrollTarget::Area(area.clone())
    }
}

impl From<&ScrollHandle> for ScrollTarget {
    fn from(handle: &ScrollHandle) -> Self {
        ScrollTarget::Handle(handle.clone())
    }
}

impl From<&ListState> for ScrollTarget {
    fn from(list: &ListState) -> Self {
        ScrollTarget::List(list.clone())
    }
}

/// Where a scroll area stands, to tell whether something else moved it.
#[derive(Clone, Copy, PartialEq)]
enum Mark {
    Offset(Pixels),
    /// A list's item anchor: its pixel offset shifts as rows above get measured, though
    /// nothing on screen moves.
    List(ListOffset),
}

impl ScrollTarget {
    fn bounds(&self) -> Bounds<Pixels> {
        match self {
            ScrollTarget::Handle(handle) => handle.bounds(),
            ScrollTarget::List(list) => list.viewport_bounds(),
            ScrollTarget::Area(area) => area.0.get().bounds,
            ScrollTarget::Other(other) => other.bounds(),
        }
    }

    fn max_offset(&self) -> Point<Pixels> {
        match self {
            ScrollTarget::Handle(handle) => handle.max_offset(),
            ScrollTarget::List(list) => list.max_offset_for_scrollbar(),
            ScrollTarget::Area(area) => point(px(0.), area.0.get().max),
            ScrollTarget::Other(other) => other.max_offset(),
        }
    }

    fn offset(&self) -> Point<Pixels> {
        match self {
            ScrollTarget::Handle(handle) => handle.offset(),
            // Anchored past the last row while following the tail, it reports the whole
            // content height.
            ScrollTarget::List(list) => {
                let offset = list.scroll_px_offset_for_scrollbar();
                point(offset.x, offset.y.max(-list.max_offset_for_scrollbar().y))
            }
            ScrollTarget::Area(area) => {
                let area = area.0.get();
                point(px(0.), area.from_end - area.max)
            }
            ScrollTarget::Other(other) => other.offset(),
        }
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        match self {
            ScrollTarget::Handle(handle) => handle.set_offset(offset),
            ScrollTarget::List(list) => list.set_offset_from_scrollbar(offset),
            ScrollTarget::Area(area) => {
                let mut state = area.0.get();
                state.from_end = state.max + offset.y;
                area.0.set(state);
            }
            ScrollTarget::Other(other) => other.set_offset(offset),
        }
    }

    // What changes when it scrolls, and only then.
    fn position(&self) -> Point<Pixels> {
        match self {
            ScrollTarget::Area(area) => point(px(0.), area.from_end()),
            _ => self.offset(),
        }
    }

    fn mark(&self, axis: Axis) -> Mark {
        match self {
            ScrollTarget::Handle(handle) => Mark::Offset(axis.of_point(handle.offset())),
            ScrollTarget::List(list) => Mark::List(list.logical_scroll_top()),
            ScrollTarget::Area(area) => Mark::Offset(area.from_end()),
            ScrollTarget::Other(other) => Mark::Offset(axis.of_point(other.offset())),
        }
    }

    fn drag(&self, started: bool) {
        if let ScrollTarget::List(list) = self {
            match started {
                true => list.scrollbar_drag_started(),
                false => list.scrollbar_drag_ended(),
            }
        }
    }

    /// How far a wheel event moves the offset, if it can't be read off the jump: a list adds
    /// up every event since the last frame from where it stood then, so a second event in a
    /// frame jumps by both. Its lines are 20px, as in GPUI's `List`.
    fn notch(&self, event: &ScrollEvent, axis: Axis) -> Option<Pixels> {
        match (self, axis) {
            (ScrollTarget::List(_), Axis::Vertical) => Some(event.delta.pixel_delta(px(20.)).y),
            _ => None,
        }
    }
}

/// Draws over the scrolled element's edge wherever it sits in the tree, so put it after
/// that element.
pub struct Scrollbar {
    key: u64,
    target: ScrollTarget,
    axis: Axis,
    auto_hide: bool,
    size: ScrollbarSize,
    marks: Vec<ScrollMark>,
}

impl Scrollbar {
    pub fn vertical(target: impl Into<ScrollTarget>) -> Self {
        Self::new(target.into(), Axis::Vertical)
    }

    pub fn horizontal(target: impl Into<ScrollTarget>) -> Self {
        Self::new(target.into(), Axis::Horizontal)
    }

    fn new(target: ScrollTarget, axis: Axis) -> Self {
        // Scroll handles have no identity to key state on, and a fixed id would be shared by
        // sibling scrollbars. Where the scrolled element sat last frame tells scroll areas
        // apart. GPUI needs the id fixed from layout to paint, so it's taken here, not in `id`.
        let origin = target.bounds().origin;
        let key = (u64::from(f32::from(origin.x).to_bits()) << 32)
            | u64::from(f32::from(origin.y).to_bits());
        Self {
            key,
            target,
            axis,
            auto_hide: true,
            size: ScrollbarSize::default(),
            marks: Vec::new(),
        }
    }

    /// Shows the scrollbar only while the pointer is over the scrolled element, while it
    /// scrolls, and for a second after. On by default; off keeps it showing whenever there's
    /// something to scroll.
    pub fn auto_hide(mut self, auto_hide: bool) -> Self {
        self.auto_hide = auto_hide;
        self
    }

    pub fn size(mut self, size: ScrollbarSize) -> Self {
        self.size = size;
        self
    }

    // In the content's order. They come and go with the scrollbar.
    pub fn marks(mut self, marks: Vec<ScrollMark>) -> Self {
        self.marks = marks;
        self
    }

    fn geometry(&self) -> Option<Geometry> {
        let axis = self.axis;
        let viewport = self.target.bounds();
        let max = self.target.max_offset();
        let (max_along, other_overflows) = match axis {
            Axis::Vertical => (max.y, max.x > px(0.)),
            Axis::Horizontal => (max.x, max.y > px(0.)),
        };
        if max_along <= px(0.) {
            return None;
        }

        let thickness = self.size.thickness();
        let bar = thickness + INSET * 2.;
        // Leave the corner to the other scrollbar when both axes scroll.
        let corner = if other_overflows { bar } else { px(0.) };
        let track = match axis {
            Axis::Vertical => Bounds::new(
                point(viewport.right() - bar, viewport.top()),
                size(bar, viewport.size.height - corner),
            ),
            Axis::Horizontal => Bounds::new(
                point(viewport.left(), viewport.bottom() - bar),
                size(viewport.size.width - corner, bar),
            ),
        };

        let track_len = axis.of_size(track.size) - INSET * 2.;
        let viewport_len = axis.of_size(viewport.size);
        let thumb_len = (track_len * (viewport_len / (viewport_len + max_along)))
            .max(MIN_THUMB)
            .min(track_len);
        let travel = track_len - thumb_len;
        let scrolled = (-axis.of_point(self.target.offset()) / max_along).clamp(0., 1.);
        let start = INSET + travel * scrolled;
        let thumb = match axis {
            Axis::Vertical => Bounds::new(
                point(track.left() + INSET, track.top() + start),
                size(thickness, thumb_len),
            ),
            Axis::Horizontal => Bounds::new(
                point(track.left() + start, track.top() + INSET),
                size(thumb_len, thickness),
            ),
        };
        Some(Geometry {
            axis,
            viewport,
            track,
            thumb,
            travel,
            max: max_along,
        })
    }
}

#[derive(Clone, Copy)]
struct Geometry {
    axis: Axis,
    viewport: Bounds<Pixels>,
    track: Bounds<Pixels>,
    thumb: Bounds<Pixels>,
    /// How far the thumb can move.
    travel: Pixels,
    /// The scroll offset at the end, along the axis.
    max: Pixels,
}

impl Geometry {
    /// Scrolls so the thumb starts `thumb_start` along the track (pointer coordinates).
    fn scroll_to(&self, target: &ScrollTarget, thumb_start: Pixels) {
        let track_start = self.axis.of_point(self.track.origin) + INSET;
        let fraction = if self.travel > px(0.) {
            ((thumb_start - track_start) / self.travel).clamp(0., 1.)
        } else {
            0.
        };
        self.axis.set_offset(target, -self.max * fraction);
    }

    // In the middle of the track. Ones of a color that would touch become one.
    fn marks(&self, marks: &[ScrollMark]) -> Vec<(Bounds<Pixels>, Hsla)> {
        let track_len = self.axis.of_size(self.track.size) - INSET * 2.;
        let mut placed: Vec<(Range<Pixels>, Hsla)> = Vec::new();
        for mark in marks {
            let length = (track_len * (mark.range.end - mark.range.start)).max(MIN_MARK);
            let start = (track_len * mark.range.start)
                .min(track_len - length)
                .max(px(0.));
            let end = start + length;
            match placed.last_mut() {
                Some((last, color)) if *color == mark.color && start <= last.end + px(1.) => {
                    last.end = last.end.max(end);
                }
                _ => placed.push((start..end, mark.color)),
            }
        }
        let bounds = |range: Range<Pixels>| {
            let (start, length) = (INSET + range.start, range.end - range.start);
            match self.axis {
                Axis::Vertical => Bounds::new(
                    point(self.track.center().x - MARK / 2., self.track.top() + start),
                    size(MARK, length),
                ),
                Axis::Horizontal => Bounds::new(
                    point(self.track.left() + start, self.track.center().y - MARK / 2.),
                    size(length, MARK),
                ),
            }
        };
        (placed.into_iter())
            .map(|(range, color)| (bounds(range), color))
            .collect()
    }
}

/// Wheel notches still to apply along one axis, after zgx's `ScrollResampler`: a lone notch
/// closes `WHEEL_RATE` of what's left per second (exponentially); a spinning wheel's notches
/// are held and handed over at a steady rate until the next is due, so speed doesn't pulse.
#[derive(Clone, Copy)]
struct Smooth {
    remaining: f32,
    held: f32,
    rate: f32,
    at: Instant,
    notch: Instant,
    gap: Option<Duration>,
    /// Where the ease last left it; anywhere else means something else moved it.
    mark: Mark,
}

impl Smooth {
    fn push(previous: Option<Smooth>, delta: f32, now: Instant, mark: Mark) -> Self {
        let mut this = previous.unwrap_or(Smooth {
            remaining: 0.,
            held: 0.,
            rate: 0.,
            // Sampled at the next frame, which shows a frame later: count that frame in.
            at: now - FRAME_INTERVAL.with(Cell::get),
            notch: now,
            gap: None,
            mark,
        });
        let gap = Some(now - this.notch).filter(|gap| *gap < WHEEL_SPIN && !gap.is_zero());
        this.notch = now;
        this.gap = gap.map(|gap| match this.gap {
            Some(smooth) => smooth.mul_f32(0.7) + gap.mul_f32(0.3),
            None => gap,
        });
        this.remaining += delta;
        let direction = if this.held != 0. {
            this.held.signum()
        } else {
            delta.signum()
        };
        match this.gap {
            // Turning back ends a spin: what was held goes on as a step.
            Some(gap) if delta != 0. && delta.signum() == direction => {
                this.held += delta;
                this.rate = this.held.abs() / gap.as_secs_f32();
            }
            _ => {
                this.held = 0.;
                this.rate = 0.;
            }
        }
        this
    }

    /// The step to apply at `now`, in whole device pixels of `unit`.
    fn step(&mut self, now: Instant, unit: f32) -> f32 {
        let elapsed = now.saturating_duration_since(self.at).as_secs_f32();
        self.at = now;
        let share = 1. - (-WHEEL_RATE * elapsed).exp();
        let release = (self.rate * elapsed)
            .min(self.held.abs())
            .copysign(self.held);
        self.held -= release;
        let remaining = self.remaining;
        let step = if remaining.abs() <= unit {
            remaining
        } else {
            let pixels = ((remaining - self.held) * share / unit).round();
            let step = if pixels == 0. {
                unit.copysign(remaining)
            } else {
                pixels * unit
            };
            step.clamp(-remaining.abs(), remaining.abs())
        };
        self.remaining -= step;
        if self.remaining == 0. {
            self.held = 0.;
        }
        step
    }
}

#[derive(Default)]
struct State {
    /// While dragging: where the pointer grabbed the thumb, from the thumb's start.
    grab: Option<Pixels>,
    /// The pointer left the window, so its last known position is stale.
    pointer_gone: bool,
    last_position: Option<Point<Pixels>>,
    active_until: Option<Instant>,
    hide: Option<Task<()>>,
    /// 0 hidden, 1 shown; eases toward `visible` over [`FADE`].
    fade: f32,
    faded_at: Option<Instant>,
    smooth: Option<Smooth>,
    ticking: bool,
}

impl State {
    /// Moves `fade` toward shown or hidden by the time since the last frame. Steps are capped at
    /// a frame's worth, so a fade that starts after an idle stretch doesn't jump.
    fn step_fade(&mut self, visible: bool, now: Instant, reduce_motion: bool) -> f32 {
        let target = if visible { 1. } else { 0. };
        let elapsed = self.faded_at.map_or(Duration::ZERO, |at| now - at);
        self.faded_at = Some(now);
        let step = match reduce_motion {
            true => 1.,
            false => elapsed.min(MAX_FRAME).as_secs_f32() / FADE.as_secs_f32(),
        };
        self.fade = if self.fade < target {
            (self.fade + step).min(target)
        } else {
            (self.fade - step).max(target)
        };
        self.fade
    }
}

fn tick_smooth(
    state: Rc<RefCell<State>>,
    target: ScrollTarget,
    axis: Axis,
    view: EntityId,
    window: &Window,
) {
    window.on_next_frame(move |window, cx| {
        let mut s = state.borrow_mut();
        let Some(mut smooth) = s.smooth else {
            s.ticking = false;
            return;
        };
        if target.mark(axis) != smooth.mark {
            s.smooth = None;
            s.ticking = false;
            return;
        }
        let now = Instant::now();
        measure_frame(now);
        let current = axis.of_point(target.offset());
        let step = smooth.step(now, 1. / window.scale_factor());
        let next = axis.clamp_offset(&target, current + px(step));
        axis.set_offset(&target, next);
        // Hitting either end drops whatever is left.
        if smooth.remaining == 0. || next != current + px(step) {
            s.smooth = None;
            s.ticking = false;
        } else {
            smooth.mark = target.mark(axis);
            s.smooth = Some(smooth);
        }
        cx.notify(view);
        let ticking = s.ticking;
        drop(s);
        if ticking {
            tick_smooth(state, target, axis, view, window);
        }
    });
}

pub struct ScrollbarPrepaint {
    geometry: Geometry,
    hitbox: Hitbox,
    state: Rc<RefCell<State>>,
    fade: f32,
    pointer_inside: bool,
}

impl Element for Scrollbar {
    type RequestLayoutState = ();
    type PrepaintState = Option<ScrollbarPrepaint>;

    fn id(&self) -> Option<ElementId> {
        let name = match self.axis {
            Axis::Vertical => "vertical-scrollbar",
            Axis::Horizontal => "horizontal-scrollbar",
        };
        Some(ElementId::NamedInteger(name.into(), self.key))
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        // Takes no space: it draws at the scrolled element's bounds.
        let style = Style {
            position: Position::Absolute,
            ..Style::default()
        };
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Option<ScrollbarPrepaint> {
        let geometry = self.geometry()?;
        let view = window.current_view();
        let state = window.with_element_state(id?, |state: Option<Rc<RefCell<State>>>, _| {
            let state = state.unwrap_or_default();
            (state.clone(), state)
        });

        let now = Instant::now();
        let mut s = state.borrow_mut();
        let position = self.target.position();
        if self.auto_hide && s.last_position.is_some_and(|last| last != position) {
            s.active_until = Some(now + HIDE_DELAY);
            s.hide = Some(window.spawn(cx, async move |cx| {
                cx.background_executor().timer(HIDE_DELAY).await;
                cx.update(|_, cx| cx.notify(view)).ok();
            }));
        }
        s.last_position = Some(position);

        // GPUI keeps the last position after the pointer leaves the window. Windows and Linux
        // report leaving as hover status, macOS as a `MouseExitEvent`.
        let pointer_inside = window.is_window_hovered()
            && !s.pointer_gone
            && geometry.viewport.contains(&window.mouse_position());
        let visible = !self.auto_hide
            || pointer_inside
            || s.grab.is_some()
            || s.active_until.is_some_and(|until| now < until);
        let fade = s.step_fade(visible, now, cx.reduce_motion());
        if fade != f32::from(u8::from(visible)) {
            window.request_animation_frame();
        }
        drop(s);

        let hitbox = window.insert_hitbox(geometry.track, HitboxBehavior::BlockMouseExceptScroll);
        Some(ScrollbarPrepaint {
            geometry,
            hitbox,
            state,
            fade,
            pointer_inside,
        })
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        prepaint: &mut Option<ScrollbarPrepaint>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(prepaint) = prepaint.take() else {
            return;
        };
        let ScrollbarPrepaint {
            geometry,
            hitbox,
            state,
            fade,
            pointer_inside,
        } = prepaint;
        let dragging = state.borrow().grab.is_some();
        let track_hovered = hitbox.is_hovered(window);

        if fade > 0. {
            let colors = &cx.theme().colors;
            let radius = self.size.thickness() / 2.;
            if track_hovered || dragging {
                window.paint_quad(fill(geometry.track, colors.muted.opacity(0.08 * fade)));
            }
            let opacity = if dragging {
                0.7
            } else if track_hovered {
                0.55
            } else {
                0.35
            };
            window.paint_quad(
                fill(geometry.thumb, colors.muted.opacity(opacity * fade)).corner_radii(radius),
            );
            for (bounds, color) in geometry.marks(&self.marks) {
                window.paint_quad(fill(bounds, color.opacity(fade)).corner_radii(MARK / 2.));
            }
        }
        window.set_cursor_style(CursorStyle::Arrow, &hitbox);

        let view = window.current_view();
        let axis = geometry.axis;

        // The scrolled element jumps a wheel notch's lines at once, after this capture. Once the
        // event is done, take that jump back and ease toward it instead. Watching the offset
        // leaves which element scrolls, and on which axis, to GPUI.
        window.on_mouse_event({
            let state = state.clone();
            let target = self.target.clone();
            move |event: &ScrollEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture || !geometry.viewport.contains(&event.position) {
                    return;
                }
                if matches!(target, ScrollTarget::Area(_))
                    || event.source != ScrollSource::Pointer
                    || event.delta.precise()
                    || cx.reduce_motion()
                {
                    state.borrow_mut().smooth = None;
                    return;
                }
                let before = axis.of_point(target.offset());
                let mark = target.mark(axis);
                let notch = target.notch(event, axis);
                let state = state.clone();
                let target = target.clone();
                window.defer(cx, move |window, _| {
                    let jumped = axis.of_point(target.offset()) - before;
                    if jumped == px(0.) {
                        return;
                    }
                    axis.set_offset(&target, before);
                    let mut s = state.borrow_mut();
                    let previous = s.smooth.filter(|smooth| smooth.mark == mark);
                    let destination = before + px(previous.map_or(0., |p| p.remaining));
                    let jumped = notch.unwrap_or(jumped);
                    let delta = axis.clamp_offset(&target, destination + jumped) - destination;
                    let mark = target.mark(axis);
                    let smooth = Smooth::push(previous, f32::from(delta), Instant::now(), mark);
                    if smooth.remaining == 0. {
                        s.smooth = None;
                        return;
                    }
                    s.smooth = Some(smooth);
                    if !s.ticking {
                        s.ticking = true;
                        drop(s);
                        tick_smooth(state, target, axis, view, window);
                    }
                });
            }
        });

        window.on_mouse_event({
            let state = state.clone();
            let target = self.target.clone();
            let hitbox = hitbox.clone();
            move |event: &MouseDownEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble
                    || event.button != MouseButton::Left
                    || !hitbox.is_hovered(window)
                {
                    return;
                }
                let pointer = axis.of_point(event.position);
                let thumb_start = axis.of_point(geometry.thumb.origin);
                target.drag(true);
                let grab = if geometry.thumb.contains(&event.position) {
                    pointer - thumb_start
                } else {
                    // Jump so the thumb centres on the click, then keep dragging from there.
                    let grab = axis.of_size(geometry.thumb.size) / 2.;
                    geometry.scroll_to(&target, pointer - grab);
                    grab
                };
                let mut s = state.borrow_mut();
                s.grab = Some(grab);
                s.smooth = None;
                drop(s);
                cx.stop_propagation();
                cx.notify(view);
            }
        });

        window.on_mouse_event({
            let state = state.clone();
            let target = self.target.clone();
            move |event: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble {
                    return;
                }
                state.borrow_mut().pointer_gone = false;
                let grab = state.borrow().grab;
                if let Some(grab) = grab {
                    if event.pressed_button == Some(MouseButton::Left) {
                        geometry.scroll_to(&target, axis.of_point(event.position) - grab);
                        cx.stop_propagation();
                    } else {
                        state.borrow_mut().grab = None;
                        target.drag(false);
                    }
                    cx.notify(view);
                    return;
                }
                let inside = geometry.viewport.contains(&event.position);
                if inside != pointer_inside || hitbox.is_hovered(window) != track_hovered {
                    cx.notify(view);
                }
            }
        });

        window.on_mouse_event({
            let state = state.clone();
            move |_: &MouseExitEvent, phase, _, cx| {
                if phase == DispatchPhase::Bubble {
                    state.borrow_mut().pointer_gone = true;
                    if pointer_inside {
                        cx.notify(view);
                    }
                }
            }
        });

        let target = self.target.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Bubble
                && event.button == MouseButton::Left
                && state.borrow_mut().grab.take().is_some()
            {
                target.drag(false);
                cx.notify(view);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use gpui::{blue, red};

    use super::*;

    #[test]
    fn marks_stay_visible_and_in_the_track() {
        let track = Bounds::new(point(px(90.), px(0.)), size(px(10.), px(104.)));
        let geometry = Geometry {
            axis: Axis::Vertical,
            viewport: Bounds::new(point(px(0.), px(0.)), size(px(100.), px(104.))),
            track,
            thumb: track,
            travel: px(0.),
            max: px(1000.),
        };
        let placed = |marks: &[(Range<f32>, Hsla)]| -> Vec<(f32, f32)> {
            let marks: Vec<_> = (marks.iter().cloned())
                .map(|(range, color)| ScrollMark { range, color })
                .collect();
            (geometry.marks(&marks).iter())
                .map(|(bounds, _)| {
                    assert_eq!(bounds.center().x, px(95.));
                    let round = |length: Pixels| f32::from(length).round();
                    (round(bounds.top()), round(bounds.size.height))
                })
                .collect()
        };
        assert_eq!(placed(&[(0.1..0.3, red())]), [(12., 20.)]);
        assert_eq!(
            placed(&[(0.5..0.5, red())]),
            [(52., 4.)],
            "nothing is a dot"
        );
        assert_eq!(
            placed(&[(1.0..1.0, red())]),
            [(98., 4.)],
            "not past the end"
        );
        let near = [(0.1..0.2, red()), (0.2..0.3, red())];
        assert_eq!(placed(&near), [(12., 20.)]);
        let other = [(0.1..0.2, red()), (0.2..0.3, blue())];
        assert_eq!(placed(&other).len(), 2);
    }
}
