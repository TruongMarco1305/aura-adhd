//! Weekly report: what the child did over the last 7 local days.
use crate::{bad_request, ApiError, AuthUser};
use axum::extract::{Query, State};
use axum::Json;
use serde::Deserialize;
use shared::{EventKind, WeeklyMetric, WeeklyReport};
use sqlx::PgPool;

const DAY: i64 = 86_400;
/// Fewer finished activities than this in a week is "not enough data".
const ENOUGH: u32 = 3;
const TRACKED: [EventKind; 5] =
    [EventKind::EmotionDone, EventKind::StoryRead, EventKind::RoutineActivityDone, EventKind::CalmDone, EventKind::AacSpoken];

#[derive(Deserialize)]
pub struct Tz {
    /// Minutes east of UTC (Vietnam: 420), so "today" matches the family's clock.
    tz: Option<i64>,
}

pub async fn weekly(State(db): State<PgPool>, user: AuthUser, Query(q): Query<Tz>) -> Result<Json<WeeklyReport>, ApiError> {
    let tz = q.tz.unwrap_or(0);
    if !(-840..=840).contains(&tz) {
        return Err(bad_request("Múi giờ không hợp lệ"));
    }
    let now: i64 = sqlx::query_scalar("SELECT unixepoch()").fetch_one(&db).await?;
    let kinds = TRACKED.map(EventKind::as_str);
    let events: Vec<(String, i64)> = sqlx::query_as(
        "SELECT kind, created_at FROM events WHERE user_id = $1 AND created_at >= $2 AND kind IN ($3, $4, $5, $6, $7)",
    )
    .bind(user.id)
    .bind(now - 9 * DAY) // a little more than 7 days covers every timezone's window
    .bind(kinds[0])
    .bind(kinds[1])
    .bind(kinds[2])
    .bind(kinds[3])
    .bind(kinds[4])
    .fetch_all(&db)
    .await?;
    Ok(Json(build(&events, now, tz)))
}

/// Pure so it can be tested at a fixed instant. `events` are `(kind, unix seconds)`.
pub fn build(events: &[(String, i64)], now: i64, tz_min: i64) -> WeeklyReport {
    let local_day = |ts: i64| (ts + tz_min * 60).div_euclid(DAY);
    let today = local_day(now);
    let first = today - 6;

    let mut metrics: Vec<WeeklyMetric> = TRACKED.iter().map(|&kind| WeeklyMetric { kind, total: 0, per_day: [0; 7] }).collect();
    for (kind, ts) in events {
        let idx = local_day(*ts) - first;
        if !(0..=6).contains(&idx) {
            continue;
        }
        if let Some(m) = metrics.iter_mut().find(|m| m.kind.as_str() == kind) {
            m.per_day[idx as usize] += 1;
            m.total += 1;
        }
    }

    // Weekday of day 0 (1970-01-01) was Thursday; 0 = Sunday.
    const NAMES: [&str; 7] = ["CN", "T2", "T3", "T4", "T5", "T6", "T7"];
    let day_labels = std::array::from_fn(|i| NAMES[(first + i as i64 + 4).rem_euclid(7) as usize].to_string());
    let fmt = |day| {
        let (_, m, d) = civil_from_days(day);
        format!("{d:02}/{m:02}")
    };
    // Spoken sentences are shown but are not "finished activities".
    let enough_data = metrics.iter().filter(|m| m.kind != EventKind::AacSpoken).map(|m| m.total).sum::<u32>() >= ENOUGH;
    WeeklyReport { from: fmt(first), to: fmt(today), day_labels, metrics, enough_data }
}

/// Days since 1970-01-01 to (year, month, day); Howard Hinnant's algorithm.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-11-27 00:00 UTC, a Friday.
    const DAY0: i64 = 1_795_737_600;
    const NOON: i64 = DAY0 + 12 * 3600;

    fn ev(kind: EventKind, ts: i64) -> (String, i64) {
        (kind.as_str().to_string(), ts)
    }

    #[test]
    fn dates_and_weekdays() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(DAY0 / DAY), (2026, 11, 27));
        assert_eq!(civil_from_days(19_782), (2024, 2, 29)); // leap day
        let r = build(&[], NOON, 0);
        assert_eq!((r.from.as_str(), r.to.as_str()), ("21/11", "27/11"));
        assert_eq!(r.day_labels.to_vec(), ["T7", "CN", "T2", "T3", "T4", "T5", "T6"]);
        // Across a month and year boundary.
        let r = build(&[], DAY0 + 35 * DAY, 0); // 2027-01-01
        assert_eq!((r.from.as_str(), r.to.as_str()), ("26/12", "01/01"));
    }

    #[test]
    fn events_land_on_their_day_and_old_ones_drop_out() {
        let events = [
            ev(EventKind::CalmDone, DAY0 + 3600),                 // today
            ev(EventKind::CalmDone, DAY0 - 1),                    // yesterday 23:59:59
            ev(EventKind::StoryRead, DAY0 - 6 * DAY),             // first day of the window
            ev(EventKind::StoryRead, DAY0 - 7 * DAY),             // one day too old
            ev(EventKind::AacSpoken, DAY0 + 10),                  // today
            ev(EventKind::RoutineStepDone, DAY0 + 10),            // not tracked
            ("unknown".into(), DAY0 + 10),
        ];
        let r = build(&events, NOON, 0);
        let by = |k| r.metrics.iter().find(|m| m.kind == k).unwrap();
        assert_eq!(by(EventKind::CalmDone).per_day, [0, 0, 0, 0, 0, 1, 1]);
        assert_eq!(by(EventKind::CalmDone).total, 2);
        assert_eq!(by(EventKind::StoryRead).per_day, [1, 0, 0, 0, 0, 0, 0]);
        assert_eq!(by(EventKind::StoryRead).total, 1);
        assert_eq!(by(EventKind::EmotionDone).total, 0);
        assert_eq!(by(EventKind::AacSpoken).per_day, [0, 0, 0, 0, 0, 0, 1]);
        assert_eq!(r.metrics.iter().map(|m| m.kind).collect::<Vec<_>>(), TRACKED);
    }

    #[test]
    fn the_families_clock_decides_which_day_an_event_is_on() {
        // 23:00 UTC yesterday is 06:00 today in Vietnam (UTC+7).
        let events = [ev(EventKind::RoutineActivityDone, DAY0 - 3600)];
        let utc = build(&events, NOON, 0);
        let vn = build(&events, NOON, 420);
        let routine = |r: &WeeklyReport| r.metrics[2].per_day;
        assert_eq!(routine(&utc), [0, 0, 0, 0, 0, 1, 0]);
        assert_eq!(routine(&vn), [0, 0, 0, 0, 0, 0, 1]);
        // West of UTC works too (negative offsets).
        assert_eq!(build(&events, NOON, -300).metrics[2].per_day, [0, 0, 0, 0, 0, 1, 0]);
    }

    #[test]
    fn enough_data_needs_three_finished_activities() {
        let two = [ev(EventKind::CalmDone, DAY0), ev(EventKind::StoryRead, DAY0)];
        assert!(!build(&two, NOON, 0).enough_data);
        let three = [ev(EventKind::CalmDone, DAY0), ev(EventKind::StoryRead, DAY0), ev(EventKind::EmotionDone, DAY0 - DAY)];
        assert!(build(&three, NOON, 0).enough_data);
        assert!(!build(&[], NOON, 0).enough_data);
        let aac = [ev(EventKind::AacSpoken, DAY0), ev(EventKind::AacSpoken, DAY0), ev(EventKind::AacSpoken, DAY0)];
        assert!(!build(&aac, NOON, 0).enough_data);
    }
}
