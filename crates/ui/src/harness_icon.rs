use gpui::{Styled, rgb};

use crate::{Icon, IconName, IconSize};

const CLAUDE_ORANGE: u32 = 0xD97757;

// Takes the `HarnessId` string so `ui` stays free of `protocol`.
pub fn harness_icon(harness_id: &str) -> Option<Icon> {
    let (icon, color) = match harness_id {
        "claude_code" => (IconName::Claude, CLAUDE_ORANGE),
        _ => return None,
    };
    Some(
        Icon::new(icon)
            .icon_size(IconSize::Small)
            .text_color(rgb(color)),
    )
}
