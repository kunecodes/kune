use devices::Devices;
use gpui::{App, FontWeight, IntoElement, ParentElement, Styled, div, px};
use ui::{Button, ButtonVariant, Color, Modal, ModalWidth, Text, TextSize};

// A device asking to control this one, oldest first, whatever's on screen. It closes when
// answered, or when the device stops waiting (2 minutes). One that follows another shows its
// code only when asked to, away from where Approve is.
pub(crate) fn approval_dialog(cx: &App) -> Option<impl IntoElement + use<>> {
    let devices = Devices::try_global(cx)?;
    let (id, device, code) = devices
        .read(cx)
        .requests()
        .next()
        .map(|request| (request.id, request.device.clone(), request.code))?;
    let name = device.name;
    let platform = ::devices::platform_name(&device.platform).to_owned();
    let deny = devices.clone();
    let dismiss = devices.clone();
    let open = devices.clone();
    let opened = code.is_some();
    let check = match code {
        Some(_) => format!("Make sure {name} shows the same code"),
        None => "This is a new request with a new code".to_owned(),
    };
    let code = match code {
        Some(code) => div()
            .text_size(px(28.))
            .font_weight(FontWeight::SEMIBOLD)
            .font_family(ui::MONOSPACE)
            .child(code.to_string())
            .into_any_element(),
        None => Button::new("approve-device-open")
            .label("Show code")
            .on_click(move |_, _, cx| open.update(cx, |devices, cx| devices.open_request(id, cx)))
            .into_any_element(),
    };

    Some(
        Modal::new(gpui::ElementId::Name(
            format!("approve-device-{id:?}").into(),
        ))
        .width(ModalWidth::Small)
        .title(format!("{name} wants to control this device"))
        .description(format!(
            "{platform}, on your account. It will be able to run agents here, and they \
             can read and change files."
        ))
        .show_close(false)
        .dismiss_on_overlay_click(false)
        .content(
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(8.))
                .py(px(8.))
                .child(code)
                .child(Text::new(check).size(TextSize::Small).color(Color::Muted)),
        )
        .footer(
            div()
                .flex()
                .gap(px(8.))
                .child(
                    Button::new("approve-device-deny")
                        .label("Deny")
                        .on_click(move |_, _, cx| {
                            deny.update(cx, |devices, cx| devices.deny(id, cx))
                        }),
                )
                .child(
                    Button::new("approve-device-approve")
                        .label("Approve")
                        .variant(ButtonVariant::Accent)
                        .disabled(!opened)
                        .on_click(move |_, _, cx| {
                            devices.update(cx, |devices, cx| devices.approve(id, cx))
                        }),
                ),
        )
        .on_dismiss(move |_, cx| dismiss.update(cx, |devices, cx| devices.deny(id, cx))),
    )
}
