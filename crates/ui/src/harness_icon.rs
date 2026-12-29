use gpui::{Styled, rgb};

use crate::{Icon, IconName, IconSize};

const CLAUDE_ORANGE: u32 = 0xD97757;

// Takes the `HarnessId` string so `ui` stays free of `protocol`.
pub fn harness_icon(harness_id: &str) -> Option<Icon> {
    let (icon, color) = match harness_id {
        "claude_code" => (IconName::Claude, Some(CLAUDE_ORANGE)),
        // These marks are monochrome, so they take the text color.
        "codex" => (IconName::Openai, None),
        "grok" => (IconName::Grok, None),
        "ollama" => (IconName::Ollama, None),
        _ => return None,
    };
    let icon = Icon::new(icon).icon_size(IconSize::Small);
    Some(match color {
        Some(color) => icon.text_color(rgb(color)),
        None => icon,
    })
}
