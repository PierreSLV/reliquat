// SPDX-License-Identifier: GPL-3.0-or-later
//! Advice for fixed periods only. All rates are percentage points of total quota.
use super::*;
use rusqlite::OptionalExtension;

// Tolerate sub-minute shifts across sources and in existing databases.
const RESET_DRIFT: i64 = 59;

#[derive(Clone, Debug)]
pub struct Forecast {
    pub key: String,
    pub at: chrono::DateTime<chrono::Utc>,
    pub end: i64,
    pub used: f64,
    pub hours: (u32, u32),
}

impl Forecast {
    pub fn matches_live(
        &self,
        id: ProviderId,
        window: &collector::QuotaWindow,
        now: chrono::DateTime<chrono::Utc>,
    ) -> bool {
        window.captured_at == self.at
            && f64::from(window.used_percent) == self.used
            && self.matches_period(id, window, now)
    }

    pub fn matches_display(
        &self,
        id: ProviderId,
        window: &collector::QuotaWindow,
        now: chrono::DateTime<chrono::Utc>,
    ) -> bool {
        let used = f64::from(window.used_percent);
        if used >= 100. {
            return false;
        }
        if window.captured_at <= self.at {
            return self.matches_live(id, window, now);
        }
        let age = now - self.at;
        age >= chrono::Duration::zero()
            && age < chrono::Duration::minutes(3)
            && used >= self.used
            && self.matches_period(id, window, now)
    }

    fn matches_period(
        &self,
        id: ProviderId,
        window: &collector::QuotaWindow,
        now: chrono::DateTime<chrono::Utc>,
    ) -> bool {
        let Some(minutes @ (10080 | 43200)) = window.window_minutes else {
            return false;
        };
        matches!(
            window.kind,
            collector::WindowKind::Weekly | collector::WindowKind::Monthly
        ) && crate::summary::fresh(window, now)
            && window.resets_at.is_some_and(|reset| {
                let minimum_hours = if minutes == 10080 { 24 } else { 72 };
                let period = chrono::Duration::minutes(i64::from(minutes));
                let minimum_age = chrono::Duration::hours(minimum_hours);
                reset.timestamp().abs_diff(self.end) <= RESET_DRIFT as u64
                    && (window.used_percent >= 50. || reset - now <= period - minimum_age)
            })
            && self.end > now.timestamp()
            && self.key == format!("{}:{}:{}", id.key(), window.limit_id, minutes)
    }
}

/// Maximum evenly spaced allowance for the next 24 hours, capped at reset.
pub fn budget(last: Point, minutes: u32, now: i64) -> Option<f64> {
    let period = i64::from(minutes) * 60;
    if !matches!(minutes, 10080 | 43200)
        || !(0..=1800).contains(&(now - last.at))
        || !(0.0..100.0).contains(&last.used)
        || last.end <= now
        || last.at < last.end - period
    {
        return None;
    }
    let left = last.end - now;
    Some((100. - last.used) * left.min(DAY) as f64 / left as f64)
}

/// Only compare the same limit and preceding period, at or shortly
/// before the matching observation. Never interpolate a missing quota.
pub(super) fn previous(
    db: &Connection,
    id: ProviderId,
    key: &(String, u32),
    last: Point,
) -> Result<Option<f64>> {
    if key.0 == "unknown" {
        return Ok(None);
    }
    let period = i64::from(key.1) * 60;
    let target = last.at - period;
    Ok(db
        .query_row(
            "SELECT used FROM quota WHERE source=? AND name=? AND minutes=? AND ends BETWEEN ? AND ?
        AND at BETWEEN ? AND ? ORDER BY at DESC LIMIT 1",
            params![
                id.key(),
                key.0,
                key.1,
                last.end - period - RESET_DRIFT,
                last.end - period + RESET_DRIFT,
                (target - 1800).max(last.end - 2 * period - RESET_DRIFT),
                target
            ],
            |r| r.get(0),
        )
        .optional()?)
}

pub(super) fn forecasts(
    db: &Connection,
    s: &Snapshot,
    now: i64,
    since: i64,
) -> Result<Vec<Forecast>> {
    let mut out = Vec::new();
    let mut stmt = db.prepare(
        "SELECT at,ends,used FROM quota WHERE source=? AND name=? AND minutes=?
        AND at BETWEEN ? AND ? ORDER BY at",
    )?;
    for (provider, w) in crate::summary::readings(&s.providers, s.taken_at) {
        let (Some(minutes @ (10080 | 43200)), Some(reset)) = (w.window_minutes, w.resets_at) else {
            continue;
        };
        if !w.limit_id.is_empty() && safe_id(&w.limit_id) == "unknown" {
            continue;
        }
        let at = w.captured_at.timestamp();
        let points = stmt
            .query_map(
                params![
                    provider.key(),
                    w.limit_id,
                    minutes,
                    since.max(at - 21600),
                    now
                ],
                |r| {
                    Ok(Point {
                        at: r.get(0)?,
                        end: r.get(1)?,
                        used: r.get(2)?,
                    })
                },
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let Some(last) = points.last() else { continue };
        if last.at != at
            || (last.end - reset.timestamp()).abs() > RESET_DRIFT
            || last.used != f64::from(w.used_percent)
            || last.used >= 100.
        {
            continue;
        }
        if let Some(Pace {
            risk: Risk::High,
            hours: Some(hours),
            ..
        }) = pace(&points, minutes, now)
        {
            out.push(Forecast {
                key: format!("{}:{}:{}", provider.key(), w.limit_id, minutes),
                at: w.captured_at,
                end: last.end,
                used: last.used,
                hours,
            });
        }
    }
    Ok(out)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Risk {
    Unknown,
    High,
    Low,
    Uncertain,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pace {
    pub difference: f64,
    pub points_hour: Option<f64>,
    pub risk: Risk,
    pub hours: Option<(u32, u32)>,
}

// Only compare a known weekly/monthly window with a stable reset. Never
// extrapolate a sliding session. The range uses the two halves of the run.
pub fn pace(points: &[Point], minutes: u32, now: i64) -> Option<Pace> {
    let last = *points.last()?;
    let duration = i64::from(minutes) * 60;
    if !matches!(minutes, 10080 | 43200)
        || last.end <= now
        || last.end - now > duration
        || !(0..=1800).contains(&(now - last.at))
        || last.at < last.end - duration
    {
        return None;
    }
    let mut run = 1;
    for pair in points.windows(2).rev() {
        let (a, b) = (pair[0], pair[1]);
        if (a.end - last.end).abs() > RESET_DRIFT
            || a.used > b.used
            || !(1..=1800).contains(&(b.at - a.at))
            || a.at < last.end - duration - RESET_DRIFT
            || last.at - a.at > 6 * 3600
        {
            break;
        }
        run += 1;
    }
    if run < 2 {
        return None;
    }
    let recent = &points[points.len() - run..];
    let first = recent[0];
    let difference = last.used - 100. * (last.at - last.end + duration) as f64 / duration as f64;
    let mut risk = Risk::Unknown;
    let mut hours = None;
    if run >= 3 && last.at - first.at >= 1800 {
        let middle = recent[run / 2];
        let estimate = |a: Point, b: Point| {
            last.used + (b.used - a.used) * (last.end - last.at) as f64 / (b.at - a.at) as f64
        };
        let (a, b) = (estimate(first, middle), estimate(middle, last));
        risk = if a.min(b) >= 100. {
            // Coarse interval only. Never quote a clock time.
            if last.used < 100. {
                let left = |value: f64| {
                    ((100. - last.used) * (last.end - last.at) as f64 / (value - last.used)
                        - (now - last.at) as f64)
                        / 3600.
                };
                let lo = left(a.max(b)).floor().max(0.) as u32;
                let hi = left(a.min(b)).ceil().max(0.) as u32;
                if hi > 0 {
                    hours = Some((lo, hi.max(lo + 1)));
                }
            }
            Risk::High
        } else if a.max(b) < 100. {
            Risk::Low
        } else {
            Risk::Uncertain
        };
    }
    Some(Pace {
        points_hour: (run >= 3 && last.at - first.at >= 1800)
            .then(|| (last.used - first.used) * 3600. / (last.at - first.at) as f64),
        difference,
        risk,
        hours,
    })
}

#[cfg(test)]
mod eligibility_tests {
    use super::*;
    use chrono::{DateTime, Duration, Utc};
    use collector::{QuotaWindow, WindowKind};

    #[test]
    fn display_and_notification_share_the_period_maturity_rule() {
        let now = DateTime::<Utc>::from_timestamp(1_800_000_000, 0).unwrap();
        for (kind, minutes, elapsed, consumed, expected) in [
            (WindowKind::Weekly, 10080, Duration::hours(3), 7., false),
            (
                WindowKind::Weekly,
                10080,
                Duration::hours(24) - Duration::seconds(1),
                49.,
                false,
            ),
            (WindowKind::Weekly, 10080, Duration::hours(24), 7., true),
            (WindowKind::Weekly, 10080, Duration::hours(3), 50., true),
            (WindowKind::Monthly, 43200, Duration::hours(24), 7., false),
            (
                WindowKind::Monthly,
                43200,
                Duration::hours(72) - Duration::seconds(1),
                49.,
                false,
            ),
            (WindowKind::Monthly, 43200, Duration::hours(72), 7., true),
            (WindowKind::Monthly, 43200, Duration::hours(3), 50., true),
        ] {
            let reset = now + Duration::minutes(i64::from(minutes)) - elapsed;
            let quota =
                QuotaWindow::from_capture(kind, Some(minutes), consumed, Some(reset), now, now);
            let forecast = Forecast {
                key: format!("codex:{}:{minutes}", quota.limit_id),
                at: now,
                end: reset.timestamp(),
                used: f64::from(consumed),
                hours: (21, 40),
            };
            assert_eq!(
                forecast.matches_display(ProviderId::Codex, &quota, now),
                expected,
                "{kind:?} {elapsed} {consumed}"
            );
            assert_eq!(
                forecast.matches_live(ProviderId::Codex, &quota, now),
                expected,
                "{kind:?} {elapsed} {consumed}"
            );
        }
    }
}
