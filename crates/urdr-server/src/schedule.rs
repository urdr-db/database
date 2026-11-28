//! Backups the server makes by itself (decision `backup-schedule`):
//! every database, or those named, every `every`, the first at `at` in
//! the server's timezone, keeping the newest `keep` scheduled backups of
//! each. Each is an ordinary backup, listed and restored as any other;
//! only the schedule deletes the ones it made.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use urdr_engine::Engine;

use crate::config::BackupSchedule;
use crate::metrics::Metrics;

/// How long after `now` the first scheduled backup runs: at the next
/// `at` in the timezone `timezone` minutes east of UTC, at once within
/// the minute `at` names, or `every` after `now` without `at`.
#[must_use]
pub fn first_delay(schedule: &BackupSchedule, timezone: i16, now: SystemTime) -> Duration {
    let Some((hour, minute)) = schedule.at else {
        return schedule.every;
    };
    let since = now.duration_since(UNIX_EPOCH).unwrap_or(Duration::ZERO);
    let local = i64::try_from(since.as_secs()).unwrap_or(0) + i64::from(timezone) * 60;
    let into_day = local.rem_euclid(86_400);
    let target = i64::from(hour) * 3600 + i64::from(minute) * 60;
    if (target..target + 60).contains(&into_day) {
        return Duration::ZERO;
    }
    let wait = (target - into_day).rem_euclid(86_400);
    // The start of the minute asked for.
    Duration::from_secs(u64::try_from(wait).unwrap_or(0))
        .saturating_sub(Duration::from_nanos(u64::from(since.subsec_nanos())))
}

/// Backs up each database `schedule` names, or every one, once: one after
/// another, each on a blocking thread, since writes to a database wait
/// while it is copied. Says what happened in the diagnostic log and on
/// the metrics page; a failure is logged and the others go on.
pub async fn run_once(engine: &Engine, schedule: &BackupSchedule, metrics: &Metrics) {
    let names = if schedule.databases.is_empty() {
        engine.database_names()
    } else {
        schedule.databases.clone()
    };
    for name in names {
        let e = engine.clone();
        let keep = schedule.keep;
        let database = name.clone();
        let done = tokio::task::spawn_blocking(move || e.scheduled_backup(&database, keep)).await;
        match done {
            Ok(Ok(made)) => {
                metrics.record_backup(&name, true, SystemTime::now());
                #[allow(clippy::cast_precision_loss)] // Shown to one decimal.
                let mb = made.backup.bytes as f64 / 1e6;
                tracing::info!(
                    "scheduled backup of {name}: {}, {} records, {mb:.1} MB{}",
                    made.backup.id,
                    made.backup.records,
                    if made.removed.is_empty() {
                        String::new()
                    } else {
                        format!("; deleted the older {}", made.removed.join(", "))
                    }
                );
            }
            Ok(Err(e)) => {
                metrics.record_backup(&name, false, SystemTime::now());
                tracing::error!("scheduled backup of {name} failed: {e}");
            }
            Err(e) => {
                metrics.record_backup(&name, false, SystemTime::now());
                tracing::error!("scheduled backup of {name} failed: {e}");
            }
        }
    }
}

/// Runs `schedule` until the task is dropped: the first run after
/// [`first_delay`], then one every `every` from the start of the last. A
/// run that takes longer than `every` delays the next rather than
/// starting two at once.
pub async fn run(engine: Engine, schedule: BackupSchedule, timezone: i16, metrics: Arc<Metrics>) {
    let first = tokio::time::Instant::now() + first_delay(&schedule, timezone, SystemTime::now());
    let mut ticks = tokio::time::interval_at(first, schedule.every);
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        ticks.tick().await;
        run_once(&engine, &schedule, &metrics).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schedule(at: Option<(u8, u8)>) -> BackupSchedule {
        BackupSchedule {
            every: Duration::from_secs(86_400),
            at,
            keep: 7,
            databases: Vec::new(),
        }
    }

    #[test]
    fn the_first_backup_waits_for_its_time_of_day() {
        // 2026-11-28 01:30:00 UTC.
        let now = UNIX_EPOCH + Duration::from_secs(1_795_829_400);
        let hours = |h: u64| Duration::from_secs(h * 3600);
        assert_eq!(first_delay(&schedule(None), 0, now), hours(24));
        assert_eq!(
            first_delay(&schedule(Some((3, 0))), 0, now),
            Duration::from_secs(5400)
        );
        // 03:00 at +01:00 is 02:00 UTC.
        assert_eq!(
            first_delay(&schedule(Some((3, 0))), 60, now),
            Duration::from_secs(1800)
        );
        // Passed today: tomorrow.
        assert_eq!(
            first_delay(&schedule(Some((1, 0))), 0, now),
            hours(24) - Duration::from_secs(1800)
        );
        assert_eq!(
            first_delay(&schedule(Some((1, 30))), 0, now),
            Duration::ZERO
        );
        // Within the minute asked for: at once.
        let later = now + Duration::from_secs(59);
        assert_eq!(
            first_delay(&schedule(Some((1, 30))), 0, later),
            Duration::ZERO
        );
        assert_eq!(
            first_delay(&schedule(Some((1, 29))), 0, later),
            hours(24) - Duration::from_secs(119)
        );
        // West of UTC: 20:00 at -05:00 is 01:00 UTC, passed.
        assert_eq!(
            first_delay(&schedule(Some((20, 0))), -300, now),
            hours(24) - Duration::from_secs(1800)
        );
    }
}
