use protocol::Timestamp;

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;
const WEEK: i64 = 7 * DAY;
const MONTH: i64 = 30 * DAY;
const YEAR: i64 = 365 * DAY;

/// How long ago `then` was, in the largest whole unit: "now", "5m", "3h", "2d", "1w", "4mo",
/// "2y". Times in the future (clock skew between devices) count as now.
pub(crate) fn relative_time(then: Timestamp, now: Timestamp) -> String {
    let ago = now.0.saturating_sub(then.0);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn ago(millis: i64) -> String {
        let now = Timestamp(1_000_000_000_000);
        relative_time(Timestamp(now.0 - millis), now)
    }

    #[test]
    fn picks_the_largest_whole_unit() {
        assert_eq!(ago(-5 * MINUTE), "now");
        assert_eq!(ago(59_999), "now");
        assert_eq!(ago(MINUTE), "1m");
        assert_eq!(ago(59 * MINUTE), "59m");
        assert_eq!(ago(HOUR), "1h");
        assert_eq!(ago(DAY - 1), "23h");
        assert_eq!(ago(6 * DAY), "6d");
        assert_eq!(ago(WEEK), "1w");
        assert_eq!(ago(29 * DAY), "4w");
        assert_eq!(ago(MONTH), "1mo");
        assert_eq!(ago(YEAR - 1), "12mo");
        assert_eq!(ago(3 * YEAR), "3y");
    }
}
