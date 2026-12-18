use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use gpui::{
    AnyElement, App, Bounds, Edges, Element, ElementId, GlobalElementId, InspectorElementId,
    IntoElement, LayoutId, Pixels, Point, Size, Style, Styled, Window, canvas, point, px,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Side {
    #[default]
    Top,
    Bottom,
    Left,
    Right,
}

impl Side {
    pub fn opposite(self) -> Self {
        match self {
            Side::Top => Side::Bottom,
            Side::Bottom => Side::Top,
            Side::Left => Side::Right,
            Side::Right => Side::Left,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    Start,
    #[default]
    Center,
    End,
}

type SharedBounds = Rc<Cell<Option<Bounds<Pixels>>>>;

/// Put [`Anchor::probe`] inside the control. Clones share the same bounds.
#[derive(Clone, Default)]
pub struct Anchor(Rc<RefCell<Option<SharedBounds>>>);

impl Anchor {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn bounds(&self) -> Option<Bounds<Pixels>> {
        self.0.borrow().as_ref().and_then(|bounds| bounds.get())
    }

    /// An empty child covering its parent that records the parent's bounds every frame. The
    /// bounds live in the parent's element state, so a handle taken from an earlier render (an
    /// open tooltip, say) keeps seeing them update.
    pub fn probe(&self) -> impl IntoElement {
        let slot = self.0.clone();
        canvas(
            move |bounds, window, _| {
                let cell = window.with_global_id(ElementId::from("ui-anchor"), |id, window| {
                    window.with_element_state(id, |cell: Option<SharedBounds>, _| {
                        let cell = cell.unwrap_or_default();
                        (cell.clone(), cell)
                    })
                });
                cell.set(Some(bounds));
                *slot.borrow_mut() = Some(cell);
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }
}

enum Target {
    Bounds(Bounds<Pixels>),
    /// The parent's bounds grown by this much on every side, taken during layout.
    Parent(Pixels),
}

const PADDING: Pixels = px(8.);

// Enough for a search field and a few rows; with less, a fitted panel takes the roomier side.
const MIN_ROOM: Pixels = px(200.);

// Goes by the room alone, so the panel stays put when its contents grow.
pub(crate) fn fit(
    target: Bounds<Pixels>,
    side: Side,
    offset: Pixels,
    viewport: Size<Pixels>,
) -> (Side, Pixels) {
    let room = |side| {
        let room = match side {
            Side::Top => target.top() - offset - PADDING,
            Side::Bottom => viewport.height - PADDING - target.bottom() - offset,
            Side::Left | Side::Right => viewport.height - PADDING * 2.,
        };
        room.max(Pixels::ZERO)
    };
    let (here, there) = (room(side), room(side.opposite()));
    if here < MIN_ROOM && there > here {
        (side.opposite(), there)
    } else {
        (side, here)
    }
}

pub struct Placement {
    child: AnyElement,
    target: Target,
    side: Side,
    align: Align,
    offset: Pixels,
    padding: Pixels,
    slide: Pixels,
    flip: bool,
}

impl Placement {
    pub fn new(target: Bounds<Pixels>, child: impl IntoElement) -> Self {
        Self {
            child: child.into_any_element(),
            target: Target::Bounds(target),
            side: Side::default(),
            align: Align::default(),
            offset: px(4.),
            padding: PADDING,
            slide: Pixels::ZERO,
            flip: true,
        }
    }

    /// Places `child` beside the parent element grown by `outset`, measured in the same frame
    /// (an `Anchor` lags one behind).
    pub(crate) fn beside_parent(outset: Pixels, child: impl IntoElement) -> Self {
        Self {
            target: Target::Parent(outset),
            ..Self::new(Bounds::default(), child)
        }
    }

    pub fn side(mut self, side: Side) -> Self {
        self.side = side;
        self
    }

    pub fn align(mut self, align: Align) -> Self {
        self.align = align;
        self
    }

    /// Gap between the control and the placed element (default 4px).
    pub fn offset(mut self, offset: Pixels) -> Self {
        self.offset = offset;
        self
    }

    /// Draws it this much closer to the control than its resting place, on whichever side
    /// it ended up (for entrance animations).
    pub(crate) fn slide(mut self, slide: Pixels) -> Self {
        self.slide = slide;
        self
    }

    pub(crate) fn flip(mut self, flip: bool) -> Self {
        self.flip = flip;
        self
    }

    /// Closest the placed element may come to the window edge (default 8px).
    pub fn padding(mut self, padding: Pixels) -> Self {
        self.padding = padding;
        self
    }

    fn origin(
        &self,
        target: Bounds<Pixels>,
        size: Size<Pixels>,
        viewport: Size<Pixels>,
    ) -> Point<Pixels> {
        let (offset, pad) = (self.offset, self.padding);
        let along = |start: Pixels, length: Pixels, size: Pixels| match self.align {
            Align::Start => start,
            Align::Center => start + (length - size) / 2.,
            Align::End => start + length - size,
        };
        let place = |side| match side {
            Side::Top => point(
                along(target.left(), target.size.width, size.width),
                target.top() - offset - size.height,
            ),
            Side::Bottom => point(
                along(target.left(), target.size.width, size.width),
                target.bottom() + offset,
            ),
            Side::Left => point(
                target.left() - offset - size.width,
                along(target.top(), target.size.height, size.height),
            ),
            Side::Right => point(
                target.right() + offset,
                along(target.top(), target.size.height, size.height),
            ),
        };
        let fits = |side, origin: Point<Pixels>| match side {
            Side::Top => origin.y >= pad,
            Side::Bottom => origin.y + size.height <= viewport.height - pad,
            Side::Left => origin.x >= pad,
            Side::Right => origin.x + size.width <= viewport.width - pad,
        };
        let clamp =
            |value: Pixels, length: Pixels, limit: Pixels| value.min(limit - pad - length).max(pad);

        let mut side = self.side;
        let mut origin = place(side);
        if self.flip && !fits(side, origin) && fits(side.opposite(), place(side.opposite())) {
            side = side.opposite();
            origin = place(side);
        }
        match side {
            Side::Top | Side::Bottom => origin.x = clamp(origin.x, size.width, viewport.width),
            Side::Left | Side::Right => origin.y = clamp(origin.y, size.height, viewport.height),
        }
        match side {
            Side::Top => origin.y += self.slide,
            Side::Bottom => origin.y -= self.slide,
            Side::Left => origin.x += self.slide,
            Side::Right => origin.x -= self.slide,
        }
        origin
    }
}

impl Element for Placement {
    type RequestLayoutState = LayoutId;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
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
    ) -> (LayoutId, LayoutId) {
        let child = self.child.request_layout(window, cx);
        let style = Style {
            position: gpui::Position::Absolute,
            display: gpui::Display::Flex,
            ..Style::default()
        };
        let layout = window.request_layout(style, [child], cx);
        let Target::Parent(outset) = self.target else {
            return (layout, child);
        };
        // An absolute box pinned to the parent's edges takes the parent's size; the child sits
        // in its own absolute box inside so it keeps its natural size.
        let inset = (-outset).into();
        let style = Style {
            position: gpui::Position::Absolute,
            inset: Edges::all(inset),
            ..Style::default()
        };
        (window.request_layout(style, [layout], cx), child)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        child: &mut LayoutId,
        window: &mut Window,
        cx: &mut App,
    ) {
        let child_bounds = window.layout_bounds(*child);
        let target = match self.target {
            Target::Bounds(target) => target,
            Target::Parent(_) => bounds,
        };
        let origin = self.origin(target, child_bounds.size, window.viewport_size());
        window.with_element_offset(origin - child_bounds.origin, |window| {
            self.child.prepaint(window, cx)
        });
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut LayoutId,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use gpui::{div, size};

    use super::*;

    const VIEWPORT: Size<Pixels> = size(px(1000.), px(800.));

    fn origin(target: Bounds<Pixels>, side: Side, align: Align, w: f32, h: f32) -> Point<Pixels> {
        Placement::new(target, div())
            .side(side)
            .align(align)
            .origin(target, size(px(w), px(h)), VIEWPORT)
    }

    fn bounds(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    #[test]
    fn centred_above_by_default() {
        let target = bounds(100., 100., 28., 28.);
        assert_eq!(
            origin(target, Side::Top, Align::Center, 60., 24.),
            point(px(84.), px(72.))
        );
    }

    #[test]
    fn aligns_to_the_start_or_end_of_the_control() {
        let target = bounds(100., 100., 80., 28.);
        assert_eq!(
            origin(target, Side::Bottom, Align::Start, 200., 100.),
            point(px(100.), px(132.))
        );
        assert_eq!(
            origin(target, Side::Bottom, Align::End, 50., 100.),
            point(px(130.), px(132.))
        );
    }

    #[test]
    fn flips_below_at_the_top_edge_and_shifts_inside() {
        let target = bounds(0., 4., 28., 28.);
        assert_eq!(
            origin(target, Side::Top, Align::Center, 60., 24.),
            point(px(8.), px(36.))
        );
    }

    #[test]
    fn a_fitted_panel_keeps_its_side_until_the_room_runs_out() {
        let fit = |y| fit(bounds(0., y, 100., 40.), Side::Top, px(8.), VIEWPORT);
        assert_eq!(fit(300.), (Side::Top, px(284.)));
        assert_eq!(fit(100.), (Side::Bottom, px(644.)));
        let short = size(px(1000.), px(200.));
        let target = bounds(0., 120., 100., 40.);
        assert_eq!(
            super::fit(target, Side::Top, px(8.), short),
            (Side::Top, px(104.))
        );
    }

    #[test]
    fn flips_left_at_the_right_edge() {
        let target = bounds(980., 100., 20., 20.);
        assert_eq!(
            origin(target, Side::Right, Align::Center, 60., 20.),
            point(px(916.), px(100.))
        );
    }
}
