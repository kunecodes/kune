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
