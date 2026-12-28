use std::collections::HashMap;

use gpui::{
    AnyElement, AppContext, Context, InteractiveElement, IntoElement, ParentElement, Pixels,
    SharedString, StatefulInteractiveElement, Styled, StyledImage, Task, div, img,
    prelude::FluentBuilder, px,
};
use mermaid::Diagram;
use protocol::ItemId;
use theme::ActiveTheme;
use ui::{Tooltip, TooltipExt};

use crate::ThreadView;

const MAX_HEIGHT: Pixels = px(480.);

// By their source, in the theme's colors.
pub(crate) type Diagrams = HashMap<SharedString, Loading>;

pub(crate) struct Loading {
    // `None` while it's drawn, and for one that can't be: its code shows instead.
    pub diagram: Option<Diagram>,
    // Dropped with it, so none in the old colors arrives after the theme changed.
    _task: Task<()>,
}

pub(crate) fn load(source: SharedString, cx: &Context<ThreadView>) -> Loading {
    let (theme, renderer) = (cx.theme().clone(), cx.svg_renderer());
    let drawn = cx.background_spawn({
        let source = source.clone();
        async move { mermaid::render(&source, &theme, &renderer) }
    });
    let task = cx.spawn(async move |this, cx| {
        let diagram = match drawn.await {
            Ok(diagram) => diagram,
            Err(error) => {
                tracing::debug!("couldn't draw a diagram: {error}");
                return;
            }
        };
        this.update(cx, |this, cx| this.diagram_drawn(&source, diagram, cx))
            .ok();
    });
    Loading {
        diagram: None,
        _task: task,
    }
}

pub(crate) fn diagram(
    item: ItemId,
    number: usize,
    source: &SharedString,
    diagrams: &Diagrams,
    viewing: bool,
    cx: &Context<ThreadView>,
) -> Option<AnyElement> {
    let drawn = diagrams.get(source)?.diagram.as_ref()?;
    let ratio = drawn.width / drawn.height;
    let source = source.clone();
    let selector = SharedString::from(format!("diagram-{item}-{number}"));
    let picture = div()
        .id(selector.clone())
        .debug_selector(move || selector.to_string())
        .w(px(drawn.width).min(MAX_HEIGHT * ratio))
        .max_w_full()
        .aspect_ratio(ratio)
        .cursor_pointer()
        .when(!viewing, |this| this.with_tooltip(Tooltip::new("Enlarge")))
        .on_click(cx.listener(move |this, _, _, cx| this.view_diagram(&source, cx)))
        .child(
            img(drawn.picture.clone())
                .size_full()
                .object_fit(gpui::ObjectFit::Contain),
        );
    Some(
        div()
            .w_full()
            .p(px(12.))
            .flex()
            .justify_center()
            .child(picture)
            .into_any_element(),
    )
}
