const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;
const WEEK: i64 = 7 * DAY;
const MONTH: i64 = 30 * DAY;
const YEAR: i64 = 365 * DAY;

// Unix millis. Future times (clock skew between devices) count as now.
pub fn relative_time(then: i64, now: i64) -> String {
    let ago = now.saturating_sub(then);
    let (unit, suffix) = match ago {
        ..MINUTE => return "now".to_owned(),
        MINUTE..HOUR => (MINUTE, "m"),
        HOUR..DAY => (HOUR, "h"),
        DAY..WEEK => (DAY, "d"),
        WEEK..MONTH => (WEEK, "w"),
        MONTH..YEAR => (MONTH, "mo"),
        YEAR.. => (YEAR, "y"),
    };
    format!("{}{suffix}", ago / unit)
}

pub fn relative_time_long(then: i64, now: i64) -> String {
    let ago = now.saturating_sub(then);
    let (unit, name) = match ago {
        ..MINUTE => return "just now".to_owned(),
        MINUTE..HOUR => (MINUTE, "minute"),
        HOUR..DAY => (HOUR, "hour"),
        DAY..WEEK => (DAY, "day"),
        WEEK..MONTH => (WEEK, "week"),
        MONTH..YEAR => (MONTH, "month"),
        YEAR.. => (YEAR, "year"),
    };
    let count = ago / unit;
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {name}{plural} ago")
}
