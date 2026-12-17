use std::rc::Rc;

use client::{Hosts, ProjectGroup};
use gpui::{
    AnyElement, App, InteractiveElement, IntoElement, ParentElement, Pixels, SharedString, Styled,
    Window, div, prelude::FluentBuilder, px,
};
use protocol::{DeviceId, ProjectId};
use theme::ActiveTheme;
use ui::{
    Align, DropdownMenu, Icon, IconName, IconSize, Menu, MenuItem, Side, Tooltip, TooltipExt,
};

use crate::composer::CONTROL;

// A device the thread could run on: its copy of the project, if it has one.
pub(crate) struct Place {
    pub host_id: DeviceId,
    pub name: SharedString,
    pub project_id: Option<ProjectId>,
    pub online: bool,
}

pub(crate) fn places(hosts: &Hosts, group: Option<&ProjectGroup>, cx: &App) -> Vec<Place> {
    (hosts.clients())
        .map(|client| {
            let host_id = client.host_id();
            Place {
                host_id,
                name: hosts.device_name(host_id).to_owned().into(),
                project_id: group.and_then(|group| group.copy_on(host_id)),
                online: hosts.is_local(client) || hosts.is_connected(host_id, cx),
            }
        })
        .collect()
}

pub(crate) type OnPick = Rc<dyn Fn(ProjectId, &mut Window, &mut App)>;

// Where the thread runs. A draft picks among the devices with the project; a thread just shows
// its device, since it can't move.
pub(crate) fn chip(
    places: Vec<Place>,
    current: DeviceId,
    radius: Pixels,
    on_pick: Option<OnPick>,
    cx: &App,
) -> AnyElement {
    let colors = &cx.theme().colors;
    let (hover, text, muted) = (colors.hover, colors.text, colors.muted);
    let name = (places.iter())
        .find(|place| place.host_id == current)
        .map_or_else(|| SharedString::from("This device"), |place| place.name.clone());
    let editable = on_pick.is_some() && places.len() > 1;

    let trigger = div()
        .id("composer-device")
        .group("composer-device")
        .flex_none()
        .h(CONTROL)
        .px(px(8.))
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded(radius)
        .text_size(px(13.))
        .text_color(muted)
        .whitespace_nowrap()
        .child(
            Icon::new(IconName::Monitor)
                .icon_size(IconSize::Small)
                .text_color(muted)
                .group_hover("composer-device", move |style| style.text_color(text)),
        )
        .child(
            div()
                .max_w(px(160.))
                .overflow_hidden()
                .text_ellipsis()
                .group_hover("composer-device", move |style| style.text_color(text))
                .child(name.clone()),
        )
        .when(editable, |this| {
            this.cursor_pointer()
                .hover(move |style| style.bg(hover))
                .child(
                    Icon::new(IconName::ChevronDown)
                        .icon_size(IconSize::XSmall)
                        .text_color(muted),
                )
        });

    let Some(on_pick) = on_pick.filter(|_| editable) else {
        return trigger
            .with_tooltip(Tooltip::new(format!("Runs on {name}")).side(Side::Top))
            .into_any_element();
    };
    let places = Rc::new(places);
    DropdownMenu::new("composer-device-menu")
        .trigger(trigger)
        .side(Side::Top)
        .align(Align::Start)
        .menu(move |_, _| {
            let menu = Menu::new().header("Run on");
            places.iter().fold(menu, |menu, place| {
                let note = match (place.online, place.project_id) {
                    (false, _) => Some("Offline"),
                    (true, None) => Some("Not on this device"),
                    (true, Some(_)) => None,
                };
                let item = MenuItem::new(place.name.clone())
                    .icon(IconName::Monitor)
                    .checked(place.host_id == current)
                    .disabled(note.is_some());
                let item = match note {
                    Some(note) => item.description(note),
                    None => item,
                };
                let item = match place.project_id.filter(|_| place.host_id != current) {
                    Some(project_id) => {
                        let on_pick = on_pick.clone();
                        item.on_click(move |window, cx| on_pick(project_id, window, cx))
                    }
                    None => item,
                };
                menu.item(item)
            })
        })
        .into_any_element()
}
