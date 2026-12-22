use gpui::{
    InteractiveElement, IntoElement, ParentElement, Styled, div, prelude::FluentBuilder, px,
};
use protocol::ContextUsage;
use ui::{Color, ProgressRing, Side, Text, Tooltip, TooltipExt};

use crate::composer::CONTROL;

const WARN_AT: f32 = 0.8;
const FULL_AT: f32 = 0.95;

// How full the context window is, as a ring in the composer's footer.
pub(crate) fn meter(context: ContextUsage, show_percent: bool) -> impl IntoElement {
    let fraction = context.fraction();
    let color = match fraction {
        Some(f) if f >= FULL_AT => Color::Danger,
        Some(f) if f >= WARN_AT => Color::Warning,
        _ => Color::Muted,
    };
    let used = tokens(context.used_tokens);
    let tooltip = match (fraction, context.window_tokens) {
        (Some(fraction), Some(window)) => Tooltip::new(format!(
            "{}% · {used} / {}",
            percent(fraction),
            tokens(window)
        )),
        _ => Tooltip::new(format!("{used} tokens")),
    };
    let label = fraction
        .filter(|_| show_percent)
        .map(|fraction| Text::new(format!("{}%", percent(fraction))).color(color));
    div()
        .id("composer-context")
        .flex_none()
        .h(CONTROL)
        .flex()
        .items_center()
        .justify_center()
        .map(|this| match label.is_some() {
            true => this.px(px(8.)).gap(px(6.)),
            false => this.w(CONTROL),
        })
        .child(
            ProgressRing::new(fraction.unwrap_or(0.))
                .size(px(14.))
                .color(color),
        )
        .children(label)
        .with_tooltip(tooltip.side(Side::Top))
}

// Rounded down, so it reads 100% only when full.
fn percent(fraction: f32) -> u32 {
    (fraction * 100.).floor() as u32
}

pub(crate) fn tokens(count: u64) -> String {
    let short = |value: f64, unit: &str| {
        let text = format!("{value:.1}");
        format!("{}{unit}", text.trim_end_matches(".0"))
    };
    match count {
        0..1_000 => count.to_string(),
        1_000..999_950 => short(count as f64 / 1_000., "k"),
        _ => short(count as f64 / 1_000_000., "M"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_counts_read_short() {
        assert_eq!(tokens(0), "0");
        assert_eq!(tokens(999), "999");
        assert_eq!(tokens(1_000), "1k");
        assert_eq!(tokens(42_120), "42.1k");
        assert_eq!(tokens(200_000), "200k");
        assert_eq!(tokens(999_960), "1M");
        assert_eq!(tokens(1_000_000), "1M");
        assert_eq!(tokens(1_230_000), "1.2M");
    }

    #[test]
    fn percent_rounds_down() {
        assert_eq!(percent(0.999), 99);
        assert_eq!(percent(1.), 100);
        assert_eq!(percent(0.042), 4);
    }
}
