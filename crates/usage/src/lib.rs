use gpui::{IntoElement, ParentElement, RenderOnce, Styled, Window, div, px, relative};
use protocol::{HarnessUsage, Timestamp, UsageForecast, UsageLimit};
use theme::ActiveTheme;
use ui::{Color, ProgressRing, Text, TextSize};

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

// Per mille.
const WARN_AT: u32 = 800;
const FULL_AT: u32 = 950;

// A bar per limit of an agent's plan, with when it resets and whether it will last. The faint
// part of the bar is what will be used by the reset.
#[derive(IntoElement)]
pub struct UsageMeters {
    usage: HarnessUsage,
}

impl UsageMeters {
    pub fn new(usage: HarnessUsage) -> Self {
        Self { usage }
    }
}

impl RenderOnce for UsageMeters {
    fn render(self, _: &mut Window, cx: &mut gpui::App) -> impl IntoElement {
        let now = Timestamp::now();
        let track = cx.theme().colors.muted.opacity(0.25);
        let meters = (self.usage.limits.iter()).map(|limit| {
            let limit = limit.at(now);
            let fill = usage_color(&limit).hsla(cx);
            let bar = |used: u32, color| {
                let fraction = used.min(UsageLimit::FULL) as f32 / UsageLimit::FULL as f32;
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .h_full()
                    .w(relative(fraction))
                    .rounded_full()
                    .bg(color)
            };
            let small = |text: String, color| Text::new(text).size(TextSize::XSmall).color(color);
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .gap(px(12.))
                        .child(Text::new(label(&limit)).size(TextSize::Small))
                        .child(
                            Text::new(format!("{}%", limit.used / 10))
                                .size(TextSize::Small)
                                .color(Color::Muted),
                        ),
                )
                .child(
                    div()
                        .relative()
                        .h(px(4.))
                        .rounded_full()
                        .bg(track)
                        .children(usage_at_reset(&limit).map(|used| bar(used, fill.opacity(0.35))))
                        .child(bar(limit.used, fill)),
                )
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .gap(px(12.))
                        .child(small(reset_text(&limit, now), Color::Muted))
                        .children(outlook(&limit, now).map(|(text, color)| small(text, color))),
                )
        });
        div().flex().flex_col().gap(px(14.)).children(meters)
    }
}

// How much is used, and faintly what will be by the reset.
pub fn usage_ring(limit: &UsageLimit) -> ProgressRing {
    let fraction = |used: u32| used as f32 / UsageLimit::FULL as f32;
    ProgressRing::new(fraction(limit.used))
        .projected(usage_at_reset(limit).map(fraction))
        .color(usage_color(limit))
}

// "90% of your weekly limit used", "Weekly limit for Fable used up".
pub fn usage_headline(limit: &UsageLimit) -> String {
    let mut name = window_name(limit);
    if let Some(scope) = &limit.scope {
        name = format!("{name} for {scope}");
    }
    match limit.is_full() {
        true => format!("{name} used up"),
        false => {
            let name = name.replacen(
                |c: char| c.is_ascii_uppercase(),
                &name[..1].to_lowercase(),
                1,
            );
            format!("{}% of your {name} used", limit.used / 10)
        }
    }
}

// What comes next: when it runs out, what's left at the reset, or when that is.
pub fn usage_hint(limit: &UsageLimit, now: Timestamp) -> String {
    match outlook(limit, now) {
        Some((text, _)) if !limit.is_full() => text,
        _ => reset_text(limit, now),
    }
}

fn usage_color(limit: &UsageLimit) -> Color {
    let runs_out = matches!(limit.forecast, Some(UsageForecast::RunsOut { .. }));
    match limit.used {
        FULL_AT.. => Color::Danger,
        WARN_AT.. => Color::Warning,
        _ if runs_out => Color::Warning,
        _ => Color::Muted,
    }
}

fn label(limit: &UsageLimit) -> String {
    let name = window_name(limit);
    match &limit.scope {
        Some(scope) => format!("{name} · {scope}"),
        None => name,
    }
}

fn window_name(limit: &UsageLimit) -> String {
    const HOUR: u32 = 60;
    const DAY: u32 = 24 * HOUR;
    match limit.window_minutes {
        Some(minutes) if minutes == 7 * DAY => "Weekly limit".to_owned(),
        Some(minutes) if minutes == DAY => "Daily limit".to_owned(),
        Some(minutes) if minutes > 0 && minutes % DAY == 0 => {
            format!("{}-day limit", minutes / DAY)
        }
        Some(minutes) if minutes > 0 && minutes % HOUR == 0 => {
            format!("{}-hour limit", minutes / HOUR)
        }
        Some(minutes) => format!("{minutes}-minute limit"),
        None => "Limit".to_owned(),
    }
}

fn reset_text(limit: &UsageLimit, now: Timestamp) -> String {
    match limit.resets_at {
        Some(at) => format!("Resets in {}", span(at.0 - now.0)),
        None if limit.used == 0 => "Not used yet".to_owned(),
        None => String::new(),
    }
}

// Per mille, at the pace it's being used.
fn usage_at_reset(limit: &UsageLimit) -> Option<u32> {
    match limit.forecast? {
        UsageForecast::Lasts { used } => Some(used),
        UsageForecast::RunsOut { .. } => Some(UsageLimit::FULL),
        UsageForecast::Unknown => None,
    }
}

fn outlook(limit: &UsageLimit, now: Timestamp) -> Option<(String, Color)> {
    if limit.is_full() {
        return Some(("Used up".to_owned(), Color::Danger));
    }
    match limit.forecast? {
        UsageForecast::Lasts { used } => {
            let left = match UsageLimit::FULL.saturating_sub(used) / 10 {
                0 => "Under 1%".to_owned(),
                percent => format!("About {percent}%"),
            };
            Some((format!("{left} left at reset"), Color::Muted))
        }
        UsageForecast::RunsOut { at } => Some((
            format!("Runs out in about {}", span(at.0 - now.0)),
            Color::Warning,
        )),
        UsageForecast::Unknown => None,
    }
}

// The two largest units: "1d 9h", "3h 20m", "12m".
fn span(millis: i64) -> String {
    let (large, small) = match millis {
        DAY.. => ((millis / DAY, "d"), (millis % DAY / HOUR, "h")),
        HOUR.. => ((millis / HOUR, "h"), (millis % HOUR / MINUTE, "m")),
        _ => return format!("{}m", (millis / MINUTE).max(1)),
    };
    match small.0 {
        0 => format!("{}{}", large.0, large.1),
        _ => format!("{}{} {}{}", large.0, large.1, small.0, small.1),
    }
}
