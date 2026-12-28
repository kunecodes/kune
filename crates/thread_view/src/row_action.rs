use gpui::{
    App, ClickEvent, ElementId, InteractiveElement, IntoElement, ParentElement, SharedString,
    Styled, Window, div,
};
use ui::{Button, ButtonSize, ButtonVariant, IconName, Side, Tooltip, TooltipExt, keep_press};

// A small icon button on a row of the shelf, or beside a message that waits.
pub(crate) fn row_action(
    id: impl Into<SharedString>,
    icon: IconName,
    tooltip: &'static str,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let id = id.into();
    let button = Button::new(ElementId::Name(id.clone()))
        .icon(icon)
        .size(ButtonSize::XSmall)
        .variant(ButtonVariant::Ghost)
        .on_click(on_click)
        .with_tooltip(Tooltip::new(tooltip).side(Side::Top));
    keep_press(div().debug_selector(move || id.to_string()).flex_none()).child(button)
}
