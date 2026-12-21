use std::collections::HashMap;

use gpui::{App, Global};
use protocol::{DeviceId, HarnessId, HarnessInfo, RunConfig, Timestamp, UsageLimit};

// Per mille.
const CLOSE: u32 = 900;
const ALMOST: u32 = 950;

const HOUR: i64 = 60 * 60 * 1000;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Level {
    Close,
    Almost,
    Full,
}

fn level(limit: &UsageLimit) -> Option<Level> {
    match limit.used {
        UsageLimit::FULL.. => Some(Level::Full),
        ALMOST.. => Some(Level::Almost),
        CLOSE.. => Some(Level::Close),
        _ => None,
    }
}

#[derive(Clone, Copy)]
struct Dismissal {
    level: Level,
    resets_at: Option<Timestamp>,
}

impl Dismissal {
    // Until the limit gets worse, or starts anew. The CLIs' reset times can differ a little from
    // one check to the next.
    fn covers(&self, limit: &UsageLimit, level: Level) -> bool {
        let same_window = match (self.resets_at, limit.resets_at) {
            (Some(then), Some(now)) => (now.0 - then.0).abs() < HOUR,
            (then, now) => then == now,
        };
        same_window && level <= self.level
    }
}

type Key = (DeviceId, HarnessId, String);

// For every thread, as the limits are the account's.
#[derive(Default)]
struct Dismissed(HashMap<Key, Dismissal>);

impl Global for Dismissed {}

// The limit to tell the user of: the most pressing one the thread's model counts towards, once
// it's nearly used up.
pub(crate) fn limit(
    host: DeviceId,
    info: &HarnessInfo,
    config: &RunConfig,
    cx: &App,
) -> Option<UsageLimit> {
    let usage = info.status.usage.as_ref()?;
    let dismissed = cx.try_global::<Dismissed>();
    usage.tightest_for(info.model(config), Timestamp::now(), |limit| {
        let key = (host, info.id.clone(), limit.id.clone());
        shows(limit, dismissed.and_then(|dismissed| dismissed.0.get(&key)))
    })
}

fn shows(limit: &UsageLimit, dismissed: Option<&Dismissal>) -> bool {
    level(limit)
        .is_some_and(|level| dismissed.is_none_or(|dismissed| !dismissed.covers(limit, level)))
}

pub(crate) fn dismiss(host: DeviceId, harness: HarnessId, limit: &UsageLimit, cx: &mut App) {
    let Some(level) = level(limit) else {
        return;
    };
    let dismissal = Dismissal {
        level,
        resets_at: limit.resets_at,
    };
    (cx.default_global::<Dismissed>().0).insert((host, harness, limit.id.clone()), dismissal);
    cx.refresh_windows();
}

#[cfg(test)]
mod tests {
    use protocol::{HarnessUsage, UsageForecast};

    use super::*;

    fn at(used: u32, resets_at: i64) -> UsageLimit {
        UsageLimit {
            id: "weekly".into(),
            used,
            window_minutes: Some(10_080),
            scope: None,
            resets_at: Some(Timestamp(resets_at)),
            forecast: None,
        }
    }

    #[test]
    fn it_starts_at_ninety_percent() {
        assert_eq!(level(&at(899, 0)), None);
        assert_eq!(level(&at(900, 0)), Some(Level::Close));
        assert_eq!(level(&at(950, 0)), Some(Level::Almost));
        assert_eq!(level(&at(1000, 0)), Some(Level::Full));
    }

    #[test]
    fn one_that_is_not_close_does_not_hide_one_that_is() {
        let mut session = at(500, i64::MAX);
        session.id = "session".into();
        session.forecast = Some(UsageForecast::RunsOut { at: Timestamp(1) });
        let usage = HarnessUsage {
            checked_at: Timestamp(0),
            limits: vec![session, at(920, i64::MAX)],
        };
        let limit = usage.tightest_for(None, Timestamp(0), |limit| shows(limit, None));
        assert_eq!(limit.map(|limit| limit.id).as_deref(), Some("weekly"));
    }

    #[test]
    fn dismissed_it_comes_back_when_worse_or_after_a_reset() {
        const RESET: i64 = 100 * HOUR;
        let dismissal = Dismissal {
            level: Level::Close,
            resets_at: Some(Timestamp(RESET)),
        };
        let covers = |used, resets_at| {
            let limit = at(used, resets_at);
            dismissal.covers(&limit, level(&limit).unwrap())
        };
        assert!(covers(900, RESET));
        assert!(covers(940, RESET + 1000));
        assert!(!covers(950, RESET));
        assert!(!covers(1000, RESET));
        assert!(!covers(900, RESET + 7 * 24 * HOUR));
    }
}
