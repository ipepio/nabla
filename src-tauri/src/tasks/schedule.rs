// Task schedule evaluator: deterministic calendar and interval occurrence math
// for `crate::tasks::schedule` (Phase 2 of `docs/plans/tasks.md`, G04-G05).
//
// Rules enforced here:
// - Calendar rules evaluate in a named IANA time zone and emit UTC Unix seconds.
// - DST gaps (nonexistent local times) are skipped; repeated local times resolve
//   to their first fold.
// - Missing month days (e.g., 31st in April, Feb 29 in non-leap years) are skipped.
// - `Interval` advances by elapsed UTC seconds from its resolved anchor instant.
// - `due` considers the single most recent instant in `(after, now]`: within 60s
//   is on time; older instants apply `Missed` without ever backfilling a backlog.

use jiff::Timestamp;
use jiff::civil::{Date, DateTime, Time, Weekday};
use jiff::tz::{AmbiguousOffset, TimeZone};
use serde::{Deserialize, Serialize};

/// Maximum occurrences returned by a single `next` call to bound work and memory.
const MAX_NEXT_COUNT: usize = 1_000;
/// Maximum interval spacing (366 days) accepted by `Frequency::Interval`.
const MAX_INTERVAL_MINUTES: u32 = 366 * 24 * 60;
/// Maximum IANA time zone identifier length accepted before lookup.
const MAX_ZONE_LEN: usize = 128;
/// Lateness tolerance in seconds for treating a due occurrence as on time.
const ON_TIME_WINDOW_SECS: i128 = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Frequency {
    Once,
    Interval,
    Daily,
    Weekdays,
    Weekly,
    Monthly,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Missed {
    Skip,
    Latest,
    OnStartup,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Schedule {
    pub kind: Frequency,
    pub zone: String,
    pub start: String,
    pub every: u32,
    pub missed: Missed,
}

impl Schedule {
    /// Validates the time zone, local ISO anchor (`YYYY-MM-DDTHH:MM`), and
    /// frequency-specific parameters.
    pub fn validate(&self) -> Result<(), String> {
        self.compile().map(|_| ())
    }

    /// Returns up to `count` scheduled UTC Unix timestamps strictly after `after`.
    pub fn next(&self, after: i64, count: usize) -> Result<Vec<i64>, String> {
        let compiled = self.compile()?;
        if count > MAX_NEXT_COUNT {
            return Err(format!(
                "requested occurrence count {count} exceeds maximum of {MAX_NEXT_COUNT}"
            ));
        }
        if count == 0 || after >= Timestamp::MAX.as_second() {
            return Ok(Vec::new());
        }
        compiled.next_instants(after, count)
    }

    /// Evaluates the single most recent scheduled UTC Unix timestamp in
    /// `(after, now]`. Instants within the last 60 seconds are always due on
    /// time; older instants apply `self.missed` (`Skip`, `Latest`, `OnStartup`).
    pub fn due(&self, after: i64, now: i64, startup: bool) -> Result<Option<i64>, String> {
        let compiled = self.compile()?;
        if now <= after || now < Timestamp::MIN.as_second() || after >= Timestamp::MAX.as_second() {
            return Ok(None);
        }
        let Some(latest) = compiled.latest_at_or_before(now)? else {
            return Ok(None);
        };
        if latest <= after {
            return Ok(None);
        }
        let lag = i128::from(now) - i128::from(latest);
        if lag <= ON_TIME_WINDOW_SECS {
            return Ok(Some(latest));
        }
        match compiled.missed {
            Missed::Skip => Ok(None),
            Missed::Latest => Ok(Some(latest)),
            Missed::OnStartup => Ok(startup.then_some(latest)),
        }
    }

    fn compile(&self) -> Result<CompiledSchedule, String> {
        let tz = parse_zone(&self.zone)?;
        let anchor = parse_anchor(&self.start)?;
        if self.kind == Frequency::Interval {
            if self.every == 0 {
                return Err("interval schedule requires `every` >= 1 minute".to_string());
            }
            if self.every > MAX_INTERVAL_MINUTES {
                return Err(format!(
                    "interval `every` ({}) exceeds maximum of {MAX_INTERVAL_MINUTES} minutes",
                    self.every
                ));
            }
        }
        let anchor_ts = resolve_local(&tz, anchor)?;
        if self.kind == Frequency::Interval && anchor_ts.is_none() {
            return Err(format!(
                "interval start {} does not exist in time zone {}",
                self.start, self.zone
            ));
        }
        Ok(CompiledSchedule {
            kind: self.kind,
            tz,
            anchor,
            every_secs: i64::from(self.every) * 60,
            missed: self.missed,
            anchor_ts,
        })
    }
}

struct CompiledSchedule {
    kind: Frequency,
    tz: TimeZone,
    anchor: DateTime,
    every_secs: i64,
    missed: Missed,
    anchor_ts: Option<i64>,
}

impl CompiledSchedule {
    fn next_instants(&self, after: i64, count: usize) -> Result<Vec<i64>, String> {
        match self.kind {
            Frequency::Once => Ok(self
                .anchor_ts
                .filter(|&ts| ts > after)
                .map(|ts| vec![ts])
                .unwrap_or_default()),
            Frequency::Interval => Ok(self.next_interval(after, count)),
            Frequency::Daily => self.next_daily_like(after, count, false),
            Frequency::Weekdays => self.next_daily_like(after, count, true),
            Frequency::Weekly => self.next_weekly(after, count),
            Frequency::Monthly => self.next_monthly(after, count),
        }
    }

    fn latest_at_or_before(&self, now: i64) -> Result<Option<i64>, String> {
        match self.kind {
            Frequency::Once => Ok(self.anchor_ts.filter(|&ts| ts <= now)),
            Frequency::Interval => Ok(self.latest_interval(now)),
            Frequency::Daily => self.latest_daily_like(now, false),
            Frequency::Weekdays => self.latest_daily_like(now, true),
            Frequency::Weekly => self.latest_weekly(now),
            Frequency::Monthly => self.latest_monthly(now),
        }
    }

    fn start_date_after(&self, after: i64) -> Result<Date, String> {
        let anchor_date = self.anchor.date();
        if after < Timestamp::MIN.as_second() {
            return Ok(anchor_date);
        }
        let ts = Timestamp::from_second(after)
            .map_err(|err| format!("timestamp {after} out of range: {err}"))?;
        let local_date = self.tz.to_datetime(ts).date();
        // Step back one local day so UTC comparison handles repeated hours or midnight folds.
        let buffered = local_date.yesterday().unwrap_or(local_date);
        Ok(buffered.max(anchor_date))
    }

    fn top_date_at(&self, now: i64) -> Result<Date, String> {
        let clamped = now.min(Timestamp::MAX.as_second());
        let ts = Timestamp::from_second(clamped)
            .map_err(|err| format!("timestamp {now} out of range: {err}"))?;
        let local_date = self.tz.to_datetime(ts).date();
        Ok(local_date.tomorrow().unwrap_or(local_date))
    }

    fn next_interval(&self, after: i64, count: usize) -> Vec<i64> {
        let Some(anchor_ts) = self.anchor_ts else {
            return Vec::new();
        };
        let anchor = i128::from(anchor_ts);
        let step = i128::from(self.every_secs);
        let after_i = i128::from(after);
        let max_ts = i128::from(Timestamp::MAX.as_second());

        let first_k = if after_i < anchor {
            0
        } else {
            (after_i - anchor) / step + 1
        };

        let mut out = Vec::with_capacity(count);
        for i in 0..count {
            let Some(k) = first_k.checked_add(i as i128) else {
                break;
            };
            let Some(offset) = k.checked_mul(step) else {
                break;
            };
            let Some(ts) = anchor.checked_add(offset) else {
                break;
            };
            if ts > max_ts {
                break;
            }
            out.push(ts as i64);
        }
        out
    }

    fn latest_interval(&self, now: i64) -> Option<i64> {
        let anchor_ts = self.anchor_ts?;
        let anchor = i128::from(anchor_ts);
        let clamped_now = i128::from(now.min(Timestamp::MAX.as_second()));
        if clamped_now < anchor {
            return None;
        }
        let step = i128::from(self.every_secs);
        let k = (clamped_now - anchor) / step;
        let ts = anchor + k * step;
        Some(ts as i64)
    }

    fn next_daily_like(
        &self,
        after: i64,
        count: usize,
        weekdays_only: bool,
    ) -> Result<Vec<i64>, String> {
        let mut date = self.start_date_after(after)?;
        let time = self.anchor.time();
        let mut out = Vec::with_capacity(count);
        while out.len() < count {
            if !weekdays_only || is_weekday(date.weekday()) {
                match resolve_local(&self.tz, date.to_datetime(time)) {
                    Ok(Some(ts)) if ts > after => out.push(ts),
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
            let Ok(next) = date.tomorrow() else {
                break;
            };
            date = next;
        }
        Ok(out)
    }

    fn latest_daily_like(&self, now: i64, weekdays_only: bool) -> Result<Option<i64>, String> {
        let anchor_date = self.anchor.date();
        let mut date = self.top_date_at(now)?;
        let time = self.anchor.time();
        while date >= anchor_date {
            let found = if !weekdays_only || is_weekday(date.weekday()) {
                resolve_at_or_before(&self.tz, date.to_datetime(time), now)
            } else {
                None
            };
            if let Some(ts) = found {
                return Ok(Some(ts));
            }
            let Ok(prev) = date.yesterday() else {
                break;
            };
            date = prev;
        }
        Ok(None)
    }

    fn next_weekly(&self, after: i64, count: usize) -> Result<Vec<i64>, String> {
        let base = self.start_date_after(after)?;
        let target_wd = weekday_index(self.anchor.date().weekday());
        let delta = (target_wd - weekday_index(base.weekday())).rem_euclid(7);
        let Some(mut date) = add_small_days(base, delta) else {
            return Ok(Vec::new());
        };
        let time = self.anchor.time();
        let mut out = Vec::with_capacity(count);
        while out.len() < count {
            match resolve_local(&self.tz, date.to_datetime(time)) {
                Ok(Some(ts)) if ts > after => out.push(ts),
                Ok(_) => {}
                Err(_) => break,
            }
            let Some(next) = add_small_days(date, 7) else {
                break;
            };
            date = next;
        }
        Ok(out)
    }

    fn latest_weekly(&self, now: i64) -> Result<Option<i64>, String> {
        let anchor_date = self.anchor.date();
        let top = self.top_date_at(now)?;
        if top < anchor_date {
            return Ok(None);
        }
        let target_wd = weekday_index(anchor_date.weekday());
        let delta = (weekday_index(top.weekday()) - target_wd).rem_euclid(7);
        let Some(mut date) = sub_small_days(top, delta) else {
            return Ok(None);
        };
        let time = self.anchor.time();
        while date >= anchor_date {
            if let Some(ts) = resolve_at_or_before(&self.tz, date.to_datetime(time), now) {
                return Ok(Some(ts));
            }
            let Some(prev) = sub_small_days(date, 7) else {
                break;
            };
            date = prev;
        }
        Ok(None)
    }

    fn next_monthly(&self, after: i64, count: usize) -> Result<Vec<i64>, String> {
        let anchor_date = self.anchor.date();
        let base = self.start_date_after(after)?;
        let target_day = anchor_date.day();
        let time = self.anchor.time();
        let (mut year, mut month) = (base.year(), base.month());
        let mut out = Vec::with_capacity(count);
        while out.len() < count {
            if let Some(date) = Date::new(year, month, target_day)
                .ok()
                .filter(|&d| d >= anchor_date)
            {
                match resolve_local(&self.tz, date.to_datetime(time)) {
                    Ok(Some(ts)) if ts > after => out.push(ts),
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
            if month == 12 {
                if year == 9999 {
                    break;
                }
                year += 1;
                month = 1;
            } else {
                month += 1;
            }
        }
        Ok(out)
    }

    fn latest_monthly(&self, now: i64) -> Result<Option<i64>, String> {
        let anchor_date = self.anchor.date();
        let top = self.top_date_at(now)?;
        if top < anchor_date {
            return Ok(None);
        }
        let target_day = anchor_date.day();
        let time = self.anchor.time();
        let (mut year, mut month) = (top.year(), top.month());
        let anchor_ym = (anchor_date.year(), anchor_date.month());
        while (year, month) >= anchor_ym {
            let found = Date::new(year, month, target_day)
                .ok()
                .filter(|&d| d >= anchor_date)
                .and_then(|d| resolve_at_or_before(&self.tz, d.to_datetime(time), now));
            if let Some(ts) = found {
                return Ok(Some(ts));
            }
            if month == 1 {
                if year <= 0 {
                    break;
                }
                year -= 1;
                month = 12;
            } else {
                month -= 1;
            }
        }
        Ok(None)
    }
}

fn parse_zone(zone: &str) -> Result<TimeZone, String> {
    if zone.is_empty()
        || zone.len() > MAX_ZONE_LEN
        || zone != zone.trim()
        || !zone.is_ascii()
        || zone.starts_with('/')
        || zone.contains("..")
    {
        return Err(format!("invalid time zone {zone:?}"));
    }
    TimeZone::get(zone).map_err(|err| format!("unknown time zone {zone:?}: {err}"))
}

fn parse_anchor(raw: &str) -> Result<DateTime, String> {
    let bytes = raw.as_bytes();
    if !raw.is_ascii()
        || bytes.len() != 16
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[10] != b'T'
        || bytes[13] != b':'
    {
        return Err(format!(
            "invalid schedule start {raw:?}: expected local ISO format YYYY-MM-DDTHH:MM"
        ));
    }
    let year = parse_ascii_digits(&raw[0..4])? as i16;
    let month = parse_ascii_digits(&raw[5..7])? as i8;
    let day = parse_ascii_digits(&raw[8..10])? as i8;
    let hour = parse_ascii_digits(&raw[11..13])? as i8;
    let minute = parse_ascii_digits(&raw[14..16])? as i8;

    let date = Date::new(year, month, day)
        .map_err(|err| format!("invalid schedule start date {raw:?}: {err}"))?;
    let time = Time::new(hour, minute, 0, 0)
        .map_err(|err| format!("invalid schedule start time {raw:?}: {err}"))?;
    Ok(date.to_datetime(time))
}

fn parse_ascii_digits(slice: &str) -> Result<u16, String> {
    if !slice.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!(
            "invalid numeric field {slice:?}: expected ASCII digits"
        ));
    }
    slice
        .parse::<u16>()
        .map_err(|err| format!("invalid numeric field {slice:?}: {err}"))
}

/// Resolves a civil local datetime in `tz`: returns `Ok(None)` for DST gaps,
/// and the earlier (first-fold) UTC Unix second for unambiguous or folded times.
fn resolve_local(tz: &TimeZone, dt: DateTime) -> Result<Option<i64>, String> {
    let ambiguous = tz.to_ambiguous_timestamp(dt);
    match ambiguous.offset() {
        AmbiguousOffset::Gap { .. } => Ok(None),
        AmbiguousOffset::Unambiguous { .. } | AmbiguousOffset::Fold { .. } => ambiguous
            .earlier()
            .map(|ts| Some(ts.as_second()))
            .map_err(|err| format!("timestamp out of range for {dt}: {err}")),
    }
}

fn resolve_at_or_before(tz: &TimeZone, dt: DateTime, limit: i64) -> Option<i64> {
    resolve_local(tz, dt)
        .ok()
        .flatten()
        .filter(|&ts| ts <= limit)
}

fn is_weekday(weekday: Weekday) -> bool {
    !matches!(weekday, Weekday::Saturday | Weekday::Sunday)
}

fn weekday_index(weekday: Weekday) -> i8 {
    match weekday {
        Weekday::Monday => 0,
        Weekday::Tuesday => 1,
        Weekday::Wednesday => 2,
        Weekday::Thursday => 3,
        Weekday::Friday => 4,
        Weekday::Saturday => 5,
        Weekday::Sunday => 6,
    }
}

fn add_small_days(mut date: Date, days: i8) -> Option<Date> {
    for _ in 0..days {
        date = date.tomorrow().ok()?;
    }
    Some(date)
}

fn sub_small_days(mut date: Date, days: i8) -> Option<Date> {
    for _ in 0..days {
        date = date.yesterday().ok()?;
    }
    Some(date)
}

#[cfg(test)]
#[path = "schedule_tests.rs"]
mod tests;
