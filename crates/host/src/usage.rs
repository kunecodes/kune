use std::time::Duration;

use protocol::{HarnessId, HarnessUsage, ThreadStatus, Timestamp, UsageForecast, UsageLimit};

use crate::{
    StoreError,
    shared::{Core, Shared},
    store::UsageSample,
};

const MINUTE: i64 = 60_000;
const DAY: i64 = 24 * 60 * MINUTE;

const TICK: Duration = Duration::from_secs(60);
const WORKING_GAP: i64 = 5 * MINUTE;
// Once the last thread is done, or a limit has reset.
const SETTLED_GAP: i64 = MINUTE;
// The account may be used elsewhere too.
const IDLE_GAP: i64 = 30 * MINUTE;
// A harness nobody has used for this long is left alone.
const IN_USE: i64 = 7 * DAY;

// Longer than any window there is.
const KEPT: i64 = 14 * DAY;
// The recent pace is that of the last seventh of the window: a day of a week, so nights count.
const RECENT_PART: i64 = 7;
// Of the window; before that much has passed, one long answer would look like the usual pace.
const TOO_EARLY_PART: i64 = 30;
// Per mille. Small drops are corrections, bigger ones a reset.
const RESET_DROP: u32 = 20;

pub(crate) async fn watch(core: Shared) {
    let mut ticks = tokio::time::interval(TICK);
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        ticks.tick().await;
        let now = Timestamp::now();
        let Ok(due) = core.with(move |core| due(core, now)).await else {
            return;
        };
        for id in due {
            tokio::spawn(refresh(core.clone(), id));
        }
    }
}

fn due(core: &Core, now: Timestamp) -> Vec<HarnessId> {
    (core.harnesses().into_iter())
        .map(|(id, _)| id)
        .filter(|id| {
            let mut activity = Activity::default();
            for thread in (core.state.threads.iter()).filter(|thread| thread.harness == *id) {
                activity.working |= matches!(
                    thread.status,
                    ThreadStatus::Running | ThreadStatus::AwaitingApproval
                );
                activity.last_used = activity.last_used.max(Some(thread.updated_at));
            }
            activity.checked = core.usage_checks.get(id).copied();
            activity.resets = (core.status(id).usage.iter())
                .flat_map(|usage| &usage.limits)
                .filter_map(|limit| limit.resets_at)
                .collect();
            activity.is_due(now)
        })
        .collect()
}

#[derive(Default)]
struct Activity {
    working: bool,
    last_used: Option<Timestamp>,
    checked: Option<Timestamp>,
    resets: Vec<Timestamp>,
}

impl Activity {
    fn is_due(&self, now: Timestamp) -> bool {
        let Some(last_used) = self.last_used.filter(|at| now.0 - at.0 < IN_USE) else {
            return false;
        };
        let Some(checked) = self.checked else {
            return true;
        };
        let gap = if self.working {
            WORKING_GAP
        } else if last_used > checked {
            SETTLED_GAP
        } else {
            IDLE_GAP
        };
        let reset = (self.resets.iter()).any(|at| *at > checked && *at <= now);
        now.0 - checked.0 >= if reset { SETTLED_GAP } else { gap }
    }
}

// What was known stays when the harness can't tell.
pub(crate) async fn refresh(core: Shared, id: HarnessId) {
    let harness = core
        .with({
            let id = id.clone();
            move |core| {
                let harness = core.harness(&id)?;
                core.usage_checks.insert(id, Timestamp::now());
                Some(harness)
            }
        })
        .await;
    let Ok(Some(harness)) = harness else {
        return;
    };
    match harness.usage().await {
        Ok(limits) => {
            let _ = core
                .with(move |core| record(core, &id, limits, Timestamp::now()))
                .await;
        }
        Err(error) => tracing::debug!(harness = %id, %error, "couldn't get the usage"),
    }
}

// Signed out, its limits and what they were at are another account's to come.
pub(crate) fn forget(core: &mut Core, id: &HarnessId) {
    if let Err(error) = core.store.delete_usage_samples(id) {
        tracing::warn!(harness = %id, %error, "couldn't delete the usage samples");
    }
    if core.status(id).usage.is_some() {
        core.update_status(id, |status| status.usage = None);
    }
}

fn record(core: &mut Core, id: &HarnessId, mut limits: Vec<UsageLimit>, now: Timestamp) {
    let signed_out = (core.status(id).account).is_some_and(|account| !account.signed_in);
    if limits.is_empty() || signed_out {
        return forget(core, id);
    }
    for limit in &mut limits {
        let samples = sample(core, id, limit, now).unwrap_or_else(|error| {
            tracing::warn!(harness = %id, %error, "couldn't keep a usage sample");
            Vec::new()
        });
        limit.forecast = forecast(limit, &samples, now);
    }
    core.update_status(id, |status| {
        status.usage = Some(HarnessUsage {
            checked_at: now,
            limits,
        })
    });
}

fn sample(
    core: &Core,
    id: &HarnessId,
    limit: &UsageLimit,
    now: Timestamp,
) -> Result<Vec<UsageSample>, StoreError> {
    let sample = UsageSample {
        at: now,
        used: limit.used,
    };
    core.store
        .delete_usage_samples_before(Timestamp(now.0 - KEPT))?;
    core.store.add_usage_sample(id, &limit.id, sample)?;
    core.store.usage_samples(id, &limit.id)
}

// The pace is halfway between the whole window's so far and the recent one: the first alone is
// slow to notice a burst, the second takes every break for the end of it. The window's needs no
// samples, so there's a forecast from the first check on.
fn forecast(limit: &UsageLimit, samples: &[UsageSample], now: Timestamp) -> Option<UsageForecast> {
    let resets_at = limit.resets_at?;
    let window = i64::from(limit.window_minutes?) * MINUTE;
    let start = Timestamp(resets_at.0 - window);
    let (elapsed, left) = (now.0 - start.0, resets_at.0 - now.0);
    if limit.used == 0 || limit.is_full() || left <= 0 || elapsed < window / TOO_EARLY_PART {
        return None;
    }
    let overall = f64::from(limit.used) / elapsed as f64;
    let pace = match recent_pace(limit.used, samples, start, now, window / RECENT_PART) {
        Some(recent) => (overall + recent) / 2.,
        None => overall,
    };
    let lasts = (f64::from(UsageLimit::FULL - limit.used) / pace).round() as i64;
    Some(match lasts >= left {
        true => UsageForecast::Lasts {
            used: (limit.used + (pace * left as f64).round() as u32).min(UsageLimit::FULL),
        },
        false => UsageForecast::RunsOut {
            at: Timestamp(now.0 + lasts),
        },
    })
}

// Per millisecond, over about the last `span`. `None` if the samples don't go back half of it.
fn recent_pace(
    used: u32,
    samples: &[UsageSample],
    start: Timestamp,
    now: Timestamp,
    span: i64,
) -> Option<f64> {
    let mut later = used;
    let mut base = None;
    for sample in (samples.iter().rev()).filter(|sample| sample.at < now) {
        if sample.at < start || sample.used > later + RESET_DROP {
            break;
        }
        later = sample.used;
        base = Some(*sample);
        if now.0 - sample.at.0 >= span {
            break;
        }
    }
    let base = base.filter(|base| now.0 - base.at.0 >= span / 2)?;
    Some(f64::from(used.saturating_sub(base.used)) / (now.0 - base.at.0) as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: i64 = 60 * MINUTE;
    const NOW: Timestamp = Timestamp(100 * DAY);

    fn ago(millis: i64) -> Timestamp {
        Timestamp(NOW.0 - millis)
    }

    // One that started `elapsed` ago.
    fn limit(used: u32, window: i64, elapsed: i64) -> UsageLimit {
        UsageLimit {
            id: "limit".into(),
            used,
            window_minutes: Some((window / MINUTE) as u32),
            scope: None,
            resets_at: Some(Timestamp(NOW.0 + window - elapsed)),
            forecast: None,
        }
    }

    fn samples(samples: &[(i64, u32)]) -> Vec<UsageSample> {
        (samples.iter())
            .map(|&(millis, used)| UsageSample {
                at: ago(millis),
                used,
            })
            .collect()
    }

    fn lasts_with(used: u32) -> Option<UsageForecast> {
        Some(UsageForecast::Lasts { used })
    }

    fn runs_out_in(millis: i64) -> Option<UsageForecast> {
        Some(UsageForecast::RunsOut {
            at: Timestamp(NOW.0 + millis),
        })
    }

    #[test]
    fn without_samples_the_window_so_far_is_the_pace() {
        // Half in two hours: the rest in two more, an hour before the reset.
        let fast = limit(500, 5 * HOUR, 2 * HOUR);
        assert_eq!(forecast(&fast, &[], NOW), runs_out_in(2 * HOUR));
        let slow = limit(200, 5 * HOUR, 2 * HOUR);
        assert_eq!(forecast(&slow, &[], NOW), lasts_with(500));
    }

    #[test]
    fn there_is_no_forecast_without_enough_to_go_by() {
        let early = limit(100, 5 * HOUR, 5 * MINUTE);
        assert_eq!(forecast(&early, &[], NOW), None);
        let unused = limit(0, 5 * HOUR, HOUR);
        assert_eq!(forecast(&unused, &[], NOW), None);
        let full = limit(UsageLimit::FULL, 5 * HOUR, HOUR);
        assert_eq!(forecast(&full, &[], NOW), None);
        let over = limit(500, 5 * HOUR, 6 * HOUR);
        assert_eq!(forecast(&over, &[], NOW), None);
        let endless = UsageLimit {
            resets_at: None,
            ..limit(500, 5 * HOUR, HOUR)
        };
        assert_eq!(forecast(&endless, &[], NOW), None);
    }

    #[test]
    fn a_burst_and_a_break_change_the_pace() {
        let week = limit(400, 7 * DAY, 4 * DAY);
        assert_eq!(forecast(&week, &[], NOW), lasts_with(700));
        // 100 a day overall and 350 in the last one: at 225, the other 600 last 64 hours.
        let burst = samples(&[(2 * DAY, 40), (DAY, 50), (HOUR, 390), (0, 400)]);
        assert_eq!(forecast(&week, &burst, NOW), runs_out_in(64 * HOUR));

        let session = limit(600, 5 * HOUR, 3 * HOUR);
        assert_eq!(forecast(&session, &[], NOW), lasts_with(1000));
        // 200 an hour overall, 400 an hour in the last hour.
        let burst = samples(&[(2 * HOUR, 100), (HOUR, 200), (0, 600)]);
        assert_eq!(forecast(&session, &burst, NOW), runs_out_in(80 * MINUTE));

        let busy = limit(600, 5 * HOUR, 2 * HOUR);
        assert!(matches!(
            forecast(&busy, &[], NOW),
            Some(UsageForecast::RunsOut { .. })
        ));
        let paused = samples(&[(HOUR, 600), (30 * MINUTE, 600), (0, 600)]);
        // Half the 300 an hour before the break: 400 lasts 160 minutes of the 180 left.
        assert_eq!(forecast(&busy, &paused, NOW), runs_out_in(160 * MINUTE));
    }

    #[test]
    fn samples_from_before_a_reset_or_too_new_say_nothing_of_the_pace() {
        let pace = |list: &[(i64, u32)]| {
            recent_pace(100, &samples(list), ago(5 * HOUR), NOW, HOUR).map(|p| p * HOUR as f64)
        };
        assert_eq!(pace(&[(HOUR, 50), (0, 100)]), Some(50.));
        assert_eq!(pace(&[(HOUR, 900), (10 * MINUTE, 80), (0, 100)]), None);
        assert_eq!(pace(&[(6 * HOUR, 50), (0, 100)]), None);
        assert_eq!(pace(&[(0, 100)]), None);
        // A correction isn't a reset.
        assert_eq!(pace(&[(HOUR, 110), (0, 100)]), Some(0.));
    }

    #[test]
    fn harnesses_in_use_are_asked_more_often() {
        let activity = |working, last_used, checked| Activity {
            working,
            last_used: Some(ago(last_used)),
            checked: Some(ago(checked)),
            resets: Vec::new(),
        };
        assert!(!Activity::default().is_due(NOW), "never used");
        let unchecked = Activity {
            checked: None,
            ..activity(false, DAY, 0)
        };
        assert!(unchecked.is_due(NOW));
        assert!(!activity(false, 8 * DAY, 9 * DAY).is_due(NOW), "forgotten");

        assert!(!activity(true, 0, 4 * MINUTE).is_due(NOW));
        assert!(activity(true, 0, 5 * MINUTE).is_due(NOW));
        assert!(activity(false, MINUTE, 2 * MINUTE).is_due(NOW), "just done");
        assert!(!activity(false, HOUR, 20 * MINUTE).is_due(NOW));
        assert!(activity(false, HOUR, 30 * MINUTE).is_due(NOW));
        let reset = Activity {
            resets: vec![ago(MINUTE)],
            ..activity(false, HOUR, 20 * MINUTE)
        };
        assert!(reset.is_due(NOW));
    }
}
