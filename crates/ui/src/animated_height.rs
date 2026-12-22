use std::time::Duration;

use gpui::{
    AnyElement, App, Bounds, ContentMask, Display, Element, ElementId, FlexDirection,
    GlobalElementId, InspectorElementId, IntoElement, LayoutId, ParentElement, Pixels, Size, Style,
    Styled, Window, div, px, relative,
};

use crate::{FrameClock, animation::ease_out_cubic, shelf::SHELF_MOTION};

// Rounding to the screen's pixels moves a height by up to this much.
const ROUNDING: Pixels = px(1.5);

enum Height {
    Shown(f32),
    Following,
}

// Cuts its child to an animated height, from the top down. The child is always laid out whole,
// and what it measured is known from the next frame on.
pub struct AnimatedHeight {
    id: ElementId,
    child: AnyElement,
    height: Height,
}

impl AnimatedHeight {
    // This much of the child's height, from 0 to 1. The caller animates it.
    pub fn shown(id: impl Into<ElementId>, shown: f32, child: impl IntoElement) -> Self {
        Self::new(id, child, Height::Shown(shown))
    }

    // The child's height, moving to the new one when its content changes.
    pub fn following(id: impl Into<ElementId>, child: impl IntoElement) -> Self {
        Self::new(id, child, Height::Following)
    }

    fn new(id: impl Into<ElementId>, child: impl IntoElement, height: Height) -> Self {
        Self {
            id: id.into(),
            child: div().flex_none().w_full().child(child).into_any_element(),
            height,
        }
    }
}

#[derive(Default)]
struct Measured {
    whole: Option<Size<Pixels>>,
    from: Pixels,
    since: Option<Duration>,
    clock: FrameClock,
}

impl Measured {
    fn step(&mut self) -> Option<Pixels> {
        let to = self.whole?.height;
        let now = self.clock.tick();
        let Some(since) = self.since else {
            return Some(to);
        };
        let t = (now - since).as_secs_f32() / SHELF_MOTION.as_secs_f32();
        if t >= 1. {
            self.since = None;
            return Some(to);
        }
        Some(self.from + (to - self.from) * ease_out_cubic(t))
    }

    // Whether another frame is needed.
    fn follow(&mut self, whole: Size<Pixels>, drawn: Pixels) -> bool {
        let last = self.whole.replace(whole);
        let Some(last) = last else {
            return false;
        };
        let near = |a: Pixels, b: Pixels| (a - b).abs() < ROUNDING;
        if last.width != whole.width {
            // Its text wraps anew, as the window is resized.
            self.since = None;
            return !near(drawn, whole.height);
        }
        if !near(last.height, whole.height) {
            self.from = drawn;
            self.since = Some(self.clock.now());
        }
        self.since.is_some()
    }
}

impl Element for AnimatedHeight {
    type RequestLayoutState = LayoutId;
    // Whether it cuts anything off.
    type PrepaintState = bool;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        global_id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, LayoutId) {
        let still = cx.reduce_motion();
        let height = window.with_element_state(global_id.unwrap(), |state: Option<Measured>, _| {
            let mut state = state.unwrap_or_default();
            let height = match self.height {
                Height::Shown(shown) if shown < 1. => {
                    let whole = state.whole.map_or(px(0.), |whole| whole.height);
                    Some(whole * shown)
                }
                Height::Following if !still => state.step(),
                _ => None,
            };
            (height, state)
        });
        let child = self.child.request_layout(window, cx);
        let mut style = Style {
            display: Display::Flex,
            flex_direction: FlexDirection::Column,
            flex_shrink: 0.,
            ..Style::default()
        };
        style.size.width = relative(1.).into();
        if let Some(height) = height {
            style.size.height = height.into();
        }
        (window.request_layout(style, [child], cx), child)
    }

    fn prepaint(
        &mut self,
        global_id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        child: &mut LayoutId,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let whole = window.layout_bounds(*child).size;
        let follows = matches!(self.height, Height::Following) && !cx.reduce_motion();
        let moving = window.with_element_state(global_id.unwrap(), |state: Option<Measured>, _| {
            let mut state = state.unwrap_or_default();
            let moving = follows && state.follow(whole, bounds.size.height);
            state.whole = Some(whole);
            (moving, state)
        });
        if moving {
            window.request_animation_frame();
        }
        // A settled one leaves what's drawn past its edges, such as a focus ring, whole.
        let cut = whole.height > bounds.size.height + ROUNDING;
        let mask = cut.then_some(ContentMask { bounds });
        window.with_content_mask(mask, |window| self.child.prepaint(window, cx));
        cut
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut LayoutId,
        cut: &mut bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        let mask = cut.then_some(ContentMask { bounds });
        window.with_content_mask(mask, |window| self.child.paint(window, cx));
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Context, InteractiveElement, Render, TestAppContext, VisualTestContext};

    use super::*;

    struct Box(Pixels);

    impl Render for Box {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .flex()
                .flex_col()
                .child(AnimatedHeight::following("box", div().h(self.0)))
                .child(div().debug_selector(|| "below".into()).h(px(10.)))
        }
    }

    fn top(cx: &mut VisualTestContext) -> Pixels {
        cx.debug_bounds("below").unwrap().top()
    }

    fn frame(cx: &mut VisualTestContext) {
        std::thread::sleep(Duration::from_millis(5));
        cx.update(|window, cx| window.simulate_next_frame(cx));
        cx.run_until_parked();
    }

    #[gpui::test]
    fn it_follows_its_content(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, _| Box(px(40.)));
        assert_eq!(top(cx), px(40.), "it starts settled");

        view.update(cx, |view, cx| {
            view.0 = px(200.);
            cx.notify();
        });
        cx.run_until_parked();
        let mut last = top(cx);
        assert_eq!(last, px(40.), "the frame it changes on doesn't jump");
        let mut between = 0;
        while last < px(200.) {
            frame(cx);
            let now = top(cx);
            assert!(now >= last);
            between += usize::from(now > px(40.) && now < px(200.));
            last = now;
        }
        assert!(between > 3);
        assert_eq!(last, px(200.));
    }

    #[gpui::test]
    fn it_is_still_with_reduce_motion(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let (view, cx) = cx.add_window_view(|_, _| Box(px(40.)));
        view.update(cx, |view, cx| {
            view.0 = px(200.);
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(top(cx), px(200.));
    }
}
