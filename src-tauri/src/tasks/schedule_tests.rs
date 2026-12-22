use super::*;

struct FakeClock {
    now: i64,
}

impl FakeClock {
    fn new(now: i64) -> Self {
        Self { now }
    }

    fn advance(&mut self, secs: i64) {
        self.now += secs;
    }

    fn rewind(&mut self, secs: i64) {
        self.now -= secs;
    }
}

fn utc(year: i16, month: i8, day: i8, hour: i8, minute: i8, second: i8) -> i64 {
    let dt = jiff::civil::DateTime::new(year, month, day, hour, minute, second, 0)
        .expect("valid test UTC datetime");
    jiff::tz::Offset::UTC
        .to_timestamp(dt)
        .expect("valid test UTC timestamp")
        .as_second()
}

fn schedule(kind: Frequency, zone: &str, start: &str, every: u32, missed: Missed) -> Schedule {
    Schedule {
        kind,
        zone: zone.to_string(),
        start: start.to_string(),
        every,
        missed,
    }
}

#[test]
fn serde_uses_camel_case_and_round_trips() {
    let original = schedule(
        Frequency::Weekdays,
        "America/New_York",
        "2026-03-02T09:00",
        0,
        Missed::OnStartup,
    );
    let json = serde_json::to_value(&original).expect("serialize schedule");
    assert_eq!(json["kind"], serde_json::json!("weekdays"));
    assert_eq!(json["zone"], serde_json::json!("America/New_York"));
    assert_eq!(json["start"], serde_json::json!("2026-03-02T09:00"));
    assert_eq!(json["every"], serde_json::json!(0));
    assert_eq!(json["missed"], serde_json::json!("onStartup"));

    let decoded: Schedule = serde_json::from_value(json).expect("deserialize schedule");
    assert_eq!(decoded, original);

    // Enums are Copy and serialize all variants in camelCase.
    let freq = Frequency::Interval;
    let freq_copy = freq;
    assert_eq!(freq, freq_copy);
    assert_eq!(
        serde_json::to_value(Frequency::Once).unwrap(),
        serde_json::json!("once")
    );
    assert_eq!(
        serde_json::to_value(Frequency::Interval).unwrap(),
        serde_json::json!("interval")
    );
    assert_eq!(
        serde_json::to_value(Frequency::Daily).unwrap(),
        serde_json::json!("daily")
    );
    assert_eq!(
        serde_json::to_value(Frequency::Weekly).unwrap(),
        serde_json::json!("weekly")
    );
    assert_eq!(
        serde_json::to_value(Frequency::Monthly).unwrap(),
        serde_json::json!("monthly")
    );

    let missed = Missed::Latest;
    let missed_copy = missed;
    assert_eq!(missed, missed_copy);
    assert_eq!(
        serde_json::to_value(Missed::Skip).unwrap(),
        serde_json::json!("skip")
    );
    assert_eq!(
        serde_json::to_value(Missed::Latest).unwrap(),
        serde_json::json!("latest")
    );
}

#[test]
fn once_returns_single_remaining_instant_and_ends() {
    let s = schedule(
        Frequency::Once,
        "UTC",
        "2026-05-10T14:30",
        0,
        Missed::Latest,
    );
    let anchor = utc(2026, 5, 10, 14, 30, 0);

    assert_eq!(s.next(anchor - 1, 3).unwrap(), vec![anchor]);
    assert_eq!(s.next(anchor, 3).unwrap(), Vec::<i64>::new());
    assert_eq!(s.next(anchor + 3600, 3).unwrap(), Vec::<i64>::new());
    assert_eq!(s.next(anchor - 1, 0).unwrap(), Vec::<i64>::new());
}

#[test]
fn once_on_dst_gap_is_skipped() {
    // 2026-03-08 02:30 does not exist in America/New_York (spring forward 02:00 -> 03:00).
    let s = schedule(
        Frequency::Once,
        "America/New_York",
        "2026-03-08T02:30",
        0,
        Missed::Latest,
    );
    assert!(s.validate().is_ok());
    assert_eq!(
        s.next(utc(2026, 3, 7, 0, 0, 0), 3).unwrap(),
        Vec::<i64>::new()
    );
    assert_eq!(
        s.due(utc(2026, 3, 7, 0, 0, 0), utc(2026, 3, 9, 0, 0, 0), true)
            .unwrap(),
        None
    );
}

#[test]
fn interval_uses_elapsed_time_across_dst_transitions() {
    // Spring forward: 2026-03-08 01:30 EST (-05:00) = 06:30 UTC.
    // +60m elapsed = 07:30 UTC (03:30 EDT), +120m = 08:30 UTC (04:30 EDT).
    let spring = schedule(
        Frequency::Interval,
        "America/New_York",
        "2026-03-08T01:30",
        60,
        Missed::Latest,
    );
    assert_eq!(
        spring.next(utc(2026, 3, 8, 6, 0, 0), 3).unwrap(),
        vec![
            utc(2026, 3, 8, 6, 30, 0),
            utc(2026, 3, 8, 7, 30, 0),
            utc(2026, 3, 8, 8, 30, 0),
        ]
    );
    // Strictly after anchor skips anchor itself.
    assert_eq!(
        spring.next(utc(2026, 3, 8, 6, 30, 0), 2).unwrap(),
        vec![utc(2026, 3, 8, 7, 30, 0), utc(2026, 3, 8, 8, 30, 0)]
    );

    // Fall back: 2026-11-01 01:30 is repeated (EDT -04:00 = 05:30 UTC, EST -05:00 = 06:30 UTC).
    // Anchor uses first fold (05:30 UTC), then advances by 60 elapsed minutes.
    let fall = schedule(
        Frequency::Interval,
        "America/New_York",
        "2026-11-01T01:30",
        60,
        Missed::Latest,
    );
    assert_eq!(
        fall.next(utc(2026, 11, 1, 5, 0, 0), 3).unwrap(),
        vec![
            utc(2026, 11, 1, 5, 30, 0),
            utc(2026, 11, 1, 6, 30, 0),
            utc(2026, 11, 1, 7, 30, 0),
        ]
    );
}

#[test]
fn daily_weekdays_and_weekly_next_three_instants() {
    // 2026-03-06 is Friday.
    let daily = schedule(
        Frequency::Daily,
        "UTC",
        "2026-03-06T09:00",
        0,
        Missed::Latest,
    );
    assert_eq!(
        daily.next(utc(2026, 3, 6, 8, 59, 59), 3).unwrap(),
        vec![
            utc(2026, 3, 6, 9, 0, 0),
            utc(2026, 3, 7, 9, 0, 0),
            utc(2026, 3, 8, 9, 0, 0),
        ]
    );
    assert_eq!(
        daily.next(utc(2026, 3, 6, 9, 0, 0), 3).unwrap(),
        vec![
            utc(2026, 3, 7, 9, 0, 0),
            utc(2026, 3, 8, 9, 0, 0),
            utc(2026, 3, 9, 9, 0, 0),
        ]
    );

    // Weekdays skips Saturday (Mar 7) and Sunday (Mar 8).
    let weekdays = schedule(
        Frequency::Weekdays,
        "UTC",
        "2026-03-06T09:00",
        0,
        Missed::Latest,
    );
    assert_eq!(
        weekdays.next(utc(2026, 3, 6, 8, 0, 0), 3).unwrap(),
        vec![
            utc(2026, 3, 6, 9, 0, 0),
            utc(2026, 3, 9, 9, 0, 0),
            utc(2026, 3, 10, 9, 0, 0),
        ]
    );

    // Weekdays anchored on Saturday starts on Monday.
    let weekend_anchor = schedule(
        Frequency::Weekdays,
        "UTC",
        "2026-03-07T09:00",
        0,
        Missed::Latest,
    );
    assert_eq!(
        weekend_anchor.next(utc(2026, 3, 1, 0, 0, 0), 3).unwrap(),
        vec![
            utc(2026, 3, 9, 9, 0, 0),
            utc(2026, 3, 10, 9, 0, 0),
            utc(2026, 3, 11, 9, 0, 0),
        ]
    );

    // Weekly on Friday: Mar 6, Mar 13, Mar 20.
    let weekly = schedule(
        Frequency::Weekly,
        "UTC",
        "2026-03-06T16:00",
        0,
        Missed::Latest,
    );
    assert_eq!(
        weekly.next(utc(2026, 3, 6, 15, 0, 0), 3).unwrap(),
        vec![
            utc(2026, 3, 6, 16, 0, 0),
            utc(2026, 3, 13, 16, 0, 0),
            utc(2026, 3, 20, 16, 0, 0),
        ]
    );
}

#[test]
fn monthly_skips_missing_31st_and_handles_leap_day() {
    let monthly_31 = schedule(
        Frequency::Monthly,
        "UTC",
        "2026-01-31T10:00",
        0,
        Missed::Latest,
    );
    // Feb and Apr lack a 31st and are skipped.
    assert_eq!(
        monthly_31.next(utc(2026, 1, 1, 0, 0, 0), 3).unwrap(),
        vec![
            utc(2026, 1, 31, 10, 0, 0),
            utc(2026, 3, 31, 10, 0, 0),
            utc(2026, 5, 31, 10, 0, 0),
        ]
    );

    // Leap year 2024 includes Feb 29; non-leap 2025 skips Feb; leap year 2028 includes Feb 29.
    let monthly_29 = schedule(
        Frequency::Monthly,
        "UTC",
        "2024-01-29T08:00",
        0,
        Missed::Latest,
    );
    assert_eq!(
        monthly_29.next(utc(2024, 1, 1, 0, 0, 0), 3).unwrap(),
        vec![
            utc(2024, 1, 29, 8, 0, 0),
            utc(2024, 2, 29, 8, 0, 0),
            utc(2024, 3, 29, 8, 0, 0),
        ]
    );
    assert_eq!(
        monthly_29.next(utc(2025, 1, 28, 0, 0, 0), 3).unwrap(),
        vec![
            utc(2025, 1, 29, 8, 0, 0),
            utc(2025, 3, 29, 8, 0, 0),
            utc(2025, 4, 29, 8, 0, 0),
        ]
    );
    assert_eq!(
        monthly_29.next(utc(2028, 1, 28, 0, 0, 0), 3).unwrap(),
        vec![
            utc(2028, 1, 29, 8, 0, 0),
            utc(2028, 2, 29, 8, 0, 0),
            utc(2028, 3, 29, 8, 0, 0),
        ]
    );

    // Daily across leap day vs non-leap year.
    let daily_leap = schedule(
        Frequency::Daily,
        "UTC",
        "2024-02-28T12:00",
        0,
        Missed::Latest,
    );
    assert_eq!(
        daily_leap.next(utc(2024, 2, 28, 0, 0, 0), 3).unwrap(),
        vec![
            utc(2024, 2, 28, 12, 0, 0),
            utc(2024, 2, 29, 12, 0, 0),
            utc(2024, 3, 1, 12, 0, 0),
        ]
    );
    assert_eq!(
        daily_leap.next(utc(2025, 2, 28, 0, 0, 0), 3).unwrap(),
        vec![
            utc(2025, 2, 28, 12, 0, 0),
            utc(2025, 3, 1, 12, 0, 0),
            utc(2025, 3, 2, 12, 0, 0),
        ]
    );
}

#[test]
fn calendar_rules_skip_dst_gaps_and_use_first_fold_on_repeats() {
    // America/New_York spring forward: 2026-03-08 02:30 does not exist.
    let ny_gap = schedule(
        Frequency::Daily,
        "America/New_York",
        "2026-03-07T02:30",
        0,
        Missed::Latest,
    );
    assert_eq!(
        ny_gap.next(utc(2026, 3, 7, 0, 0, 0), 3).unwrap(),
        vec![
            utc(2026, 3, 7, 7, 30, 0),  // 02:30 EST (-05:00)
            utc(2026, 3, 9, 6, 30, 0),  // 02:30 EDT (-04:00); Mar 8 skipped
            utc(2026, 3, 10, 6, 30, 0), // 02:30 EDT (-04:00)
        ]
    );

    // Europe/Madrid spring forward: 2026-03-29 02:30 does not exist (02:00 CET -> 03:00 CEST).
    let madrid_gap = schedule(
        Frequency::Daily,
        "Europe/Madrid",
        "2026-03-28T02:30",
        0,
        Missed::Latest,
    );
    assert_eq!(
        madrid_gap.next(utc(2026, 3, 28, 0, 0, 0), 3).unwrap(),
        vec![
            utc(2026, 3, 28, 1, 30, 0), // 02:30 CET (+01:00)
            utc(2026, 3, 30, 0, 30, 0), // 02:30 CEST (+02:00); Mar 29 skipped
            utc(2026, 3, 31, 0, 30, 0), // 02:30 CEST (+02:00)
        ]
    );

    // America/New_York fall back: 2026-11-01 01:30 occurs at 05:30 UTC (EDT) and 06:30 UTC (EST).
    // Must pick first fold (05:30 UTC) only.
    let ny_fold = schedule(
        Frequency::Daily,
        "America/New_York",
        "2026-10-31T01:30",
        0,
        Missed::Skip,
    );
    assert_eq!(
        ny_fold.next(utc(2026, 10, 31, 0, 0, 0), 3).unwrap(),
        vec![
            utc(2026, 10, 31, 5, 30, 0), // 01:30 EDT
            utc(2026, 11, 1, 5, 30, 0),  // 01:30 EDT (first fold)
            utc(2026, 11, 2, 6, 30, 0),  // 01:30 EST
        ]
    );

    // `after` inside the repeated hour's second fold (01:15 EST = 06:15 UTC):
    // local clock reads 01:15 (< 01:30), but UTC is already past the first fold (05:30 UTC).
    assert_eq!(
        ny_fold.next(utc(2026, 11, 1, 6, 15, 0), 2).unwrap(),
        vec![utc(2026, 11, 2, 6, 30, 0), utc(2026, 11, 3, 6, 30, 0),]
    );

    // Second fold must never fire as a second due occurrence after first fold was claimed.
    assert_eq!(
        ny_fold
            .due(
                utc(2026, 11, 1, 5, 30, 0),
                utc(2026, 11, 1, 6, 30, 0),
                false
            )
            .unwrap(),
        None
    );

    // At the second fold (06:30 UTC), the first fold (05:30 UTC) is 3600s old (> 60s),
    // so Skip treats it as missed rather than on-time.
    assert_eq!(
        ny_fold
            .due(utc(2026, 11, 1, 5, 0, 0), utc(2026, 11, 1, 6, 30, 0), false)
            .unwrap(),
        None
    );

    // Europe/Madrid fall back: 2026-10-25 02:30 occurs at 00:30 UTC (CEST) and 01:30 UTC (CET).
    let madrid_fold = schedule(
        Frequency::Daily,
        "Europe/Madrid",
        "2026-10-24T02:30",
        0,
        Missed::Latest,
    );
    assert_eq!(
        madrid_fold.next(utc(2026, 10, 24, 0, 0, 0), 3).unwrap(),
        vec![
            utc(2026, 10, 24, 0, 30, 0), // 02:30 CEST
            utc(2026, 10, 25, 0, 30, 0), // 02:30 CEST (first fold)
            utc(2026, 10, 26, 1, 30, 0), // 02:30 CET
        ]
    );
}

#[test]
fn due_on_time_window_boundary_is_60_seconds() {
    let skip = schedule(Frequency::Daily, "UTC", "2026-04-01T09:00", 0, Missed::Skip);
    let on_startup = schedule(
        Frequency::Daily,
        "UTC",
        "2026-04-01T09:00",
        0,
        Missed::OnStartup,
    );
    let occ = utc(2026, 4, 1, 9, 0, 0);
    let after = occ - 3600;

    // Exact instant (0s lag) and 60s lag are on time regardless of missed policy.
    assert_eq!(skip.due(after, occ, false).unwrap(), Some(occ));
    assert_eq!(skip.due(after, occ + 60, false).unwrap(), Some(occ));
    assert_eq!(on_startup.due(after, occ + 60, false).unwrap(), Some(occ));

    // 61s lag is missed and applies the missed policy.
    assert_eq!(skip.due(after, occ + 61, false).unwrap(), None);
    assert_eq!(on_startup.due(after, occ + 61, false).unwrap(), None);
    assert_eq!(on_startup.due(after, occ + 61, true).unwrap(), Some(occ));
}

#[test]
fn missed_policies_across_ten_missed_occurrences_sleep_and_restart() {
    let base = utc(2026, 6, 1, 9, 0, 0);
    let mut clock = FakeClock::new(base);
    // Simulate 10 missed daily occurrences (June 2..=June 11) plus 3 hours of sleep.
    clock.advance(10 * 86_400 + 3 * 3_600);
    let tenth_occ = utc(2026, 6, 11, 9, 0, 0);

    let skip = schedule(Frequency::Daily, "UTC", "2026-06-01T09:00", 0, Missed::Skip);
    let latest = schedule(
        Frequency::Daily,
        "UTC",
        "2026-06-01T09:00",
        0,
        Missed::Latest,
    );
    let on_startup = schedule(
        Frequency::Daily,
        "UTC",
        "2026-06-01T09:00",
        0,
        Missed::OnStartup,
    );

    // Skip yields none on both wake and restart.
    assert_eq!(skip.due(base, clock.now, false).unwrap(), None);
    assert_eq!(skip.due(base, clock.now, true).unwrap(), None);

    // Latest yields only the single most recent missed occurrence on wake or restart.
    assert_eq!(latest.due(base, clock.now, false).unwrap(), Some(tenth_occ));
    assert_eq!(latest.due(base, clock.now, true).unwrap(), Some(tenth_occ));

    // OnStartup waits for relaunch, then yields only the single most recent occurrence.
    assert_eq!(on_startup.due(base, clock.now, false).unwrap(), None);
    assert_eq!(
        on_startup.due(base, clock.now, true).unwrap(),
        Some(tenth_occ)
    );

    // Once claimed (after advances to tenth_occ), reopening or restarting cannot claim it twice.
    assert_eq!(latest.due(tenth_occ, clock.now, true).unwrap(), None);
    assert_eq!(on_startup.due(tenth_occ, clock.now, true).unwrap(), None);

    // Backward clock jump yields None cleanly.
    clock.rewind(15 * 86_400);
    assert_eq!(latest.due(base, clock.now, true).unwrap(), None);
    assert_eq!(latest.due(base, base, true).unwrap(), None);
}

#[test]
fn due_handles_once_interval_weekdays_weekly_and_monthly_skip_months() {
    // Missed Once respects missed policy.
    let once_ts = utc(2026, 5, 10, 14, 30, 0);
    let once_skip = schedule(Frequency::Once, "UTC", "2026-05-10T14:30", 0, Missed::Skip);
    let once_latest = schedule(
        Frequency::Once,
        "UTC",
        "2026-05-10T14:30",
        0,
        Missed::Latest,
    );
    assert_eq!(
        once_skip.due(once_ts - 600, once_ts + 300, true).unwrap(),
        None
    );
    assert_eq!(
        once_latest
            .due(once_ts - 600, once_ts + 300, false)
            .unwrap(),
        Some(once_ts)
    );

    // Interval yields only the single latest missed occurrence across 10 missed ticks.
    let interval = schedule(
        Frequency::Interval,
        "UTC",
        "2026-06-01T00:00",
        15,
        Missed::Latest,
    );
    let start = utc(2026, 6, 1, 0, 0, 0);
    assert_eq!(
        interval.due(start, start + 10 * 900 + 120, false).unwrap(),
        Some(start + 10 * 900)
    );

    // Weekdays across a weekend: Friday 09:00 already claimed -> Sunday 12:00 has nothing due.
    let weekdays = schedule(
        Frequency::Weekdays,
        "UTC",
        "2026-03-06T09:00",
        0,
        Missed::Latest,
    );
    assert_eq!(
        weekdays
            .due(utc(2026, 3, 6, 9, 0, 0), utc(2026, 3, 8, 12, 0, 0), true)
            .unwrap(),
        None
    );

    // Weekly yields the most recent Friday in (after, now].
    let weekly = schedule(
        Frequency::Weekly,
        "UTC",
        "2026-03-06T16:00",
        0,
        Missed::Latest,
    );
    assert_eq!(
        weekly
            .due(utc(2026, 3, 6, 16, 0, 0), utc(2026, 3, 25, 0, 0, 0), false)
            .unwrap(),
        Some(utc(2026, 3, 20, 16, 0, 0))
    );

    // Monthly 31st: Jan 31 already claimed -> Mar 15 has nothing due because Feb has no 31st.
    let monthly_31 = schedule(
        Frequency::Monthly,
        "UTC",
        "2026-01-31T10:00",
        0,
        Missed::Latest,
    );
    assert_eq!(
        monthly_31
            .due(utc(2026, 1, 31, 10, 0, 0), utc(2026, 3, 15, 10, 0, 0), true)
            .unwrap(),
        None
    );
}

#[test]
fn far_future_and_extreme_bounds_stay_fast_and_safe() {
    let far_after = utc(2526, 6, 15, 12, 0, 0);
    let far_now = utc(2526, 6, 20, 18, 0, 0);

    let cases = [
        schedule(
            Frequency::Interval,
            "UTC",
            "2026-01-01T00:00",
            5,
            Missed::Latest,
        ),
        schedule(
            Frequency::Daily,
            "America/New_York",
            "2026-01-01T09:00",
            0,
            Missed::Latest,
        ),
        schedule(
            Frequency::Weekdays,
            "America/New_York",
            "2026-01-01T09:00",
            0,
            Missed::Latest,
        ),
        schedule(
            Frequency::Weekly,
            "Europe/Madrid",
            "2026-01-01T09:00",
            0,
            Missed::Latest,
        ),
        schedule(
            Frequency::Monthly,
            "UTC",
            "2026-01-31T09:00",
            0,
            Missed::Latest,
        ),
    ];

    for sched in &cases {
        let next = sched.next(far_after, 3).expect("far future next");
        assert_eq!(next.len(), 3);
        assert!(next[0] > far_after);
        assert!(next[0] < next[1] && next[1] < next[2]);

        let due = sched.due(utc(2026, 1, 1, 0, 0, 0), far_now, false).unwrap();
        let due_ts = due.expect("far future due");
        assert!(due_ts <= far_now);

        // Extreme i64 values must not panic, overflow or hang.
        let from_min = sched.next(i64::MIN, 2).expect("after i64::MIN");
        assert_eq!(from_min.len(), 2);
        assert_eq!(
            sched.next(i64::MAX, 2).expect("after i64::MAX"),
            Vec::<i64>::new()
        );
        assert_eq!(sched.due(i64::MAX, i64::MAX, true).unwrap(), None);
        assert_eq!(sched.due(i64::MIN, i64::MIN, true).unwrap(), None);
        assert!(sched.due(i64::MIN, i64::MAX, true).unwrap().is_some());
    }

    // Near upper calendar boundary (year 9999) terminates cleanly.
    let near_max = schedule(
        Frequency::Daily,
        "UTC",
        "9999-12-29T12:00",
        0,
        Missed::Latest,
    );
    let tail = near_max.next(utc(9999, 12, 28, 0, 0, 0), 10).unwrap();
    assert!(!tail.is_empty() && tail.len() <= 3);

    // Malicious huge count is rejected before allocation.
    let daily = schedule(
        Frequency::Daily,
        "UTC",
        "2026-01-01T09:00",
        0,
        Missed::Latest,
    );
    assert!(daily.next(utc(2026, 1, 1, 0, 0, 0), usize::MAX).is_err());
    assert!(daily.next(utc(2026, 1, 1, 0, 0, 0), 10_000).is_err());
}

#[test]
fn validation_rejects_invalid_zones_starts_and_intervals() {
    let invalid = [
        // Invalid zones.
        schedule(Frequency::Daily, "", "2026-03-01T09:00", 0, Missed::Latest),
        schedule(
            Frequency::Daily,
            " UTC ",
            "2026-03-01T09:00",
            0,
            Missed::Latest,
        ),
        schedule(
            Frequency::Daily,
            "Mars/Phobos",
            "2026-03-01T09:00",
            0,
            Missed::Latest,
        ),
        schedule(
            Frequency::Daily,
            "+02:00",
            "2026-03-01T09:00",
            0,
            Missed::Latest,
        ),
        schedule(
            Frequency::Daily,
            &"A".repeat(256),
            "2026-03-01T09:00",
            0,
            Missed::Latest,
        ),
        // Invalid starts.
        schedule(Frequency::Daily, "UTC", "", 0, Missed::Latest),
        schedule(
            Frequency::Daily,
            "UTC",
            "2026-03-01 09:00",
            0,
            Missed::Latest,
        ),
        schedule(
            Frequency::Daily,
            "UTC",
            "2026-03-01t09:00",
            0,
            Missed::Latest,
        ),
        schedule(
            Frequency::Daily,
            "UTC",
            "2026-03-01T09:00:00",
            0,
            Missed::Latest,
        ),
        schedule(
            Frequency::Daily,
            "UTC",
            "2026-03-01T09:00Z",
            0,
            Missed::Latest,
        ),
        schedule(
            Frequency::Daily,
            "UTC",
            "2025-02-29T09:00",
            0,
            Missed::Latest,
        ),
        schedule(
            Frequency::Daily,
            "UTC",
            "2026-04-31T09:00",
            0,
            Missed::Latest,
        ),
        schedule(
            Frequency::Daily,
            "UTC",
            "2026-03-01T24:00",
            0,
            Missed::Latest,
        ),
        schedule(
            Frequency::Daily,
            "UTC",
            "2026-03-01T09:60",
            0,
            Missed::Latest,
        ),
        // Non-ASCII 16-byte string must not panic on slicing.
        schedule(Frequency::Daily, "UTC", "éé-03-01T09:00", 0, Missed::Latest),
        // Invalid intervals.
        schedule(
            Frequency::Interval,
            "UTC",
            "2026-03-01T09:00",
            0,
            Missed::Latest,
        ),
        schedule(
            Frequency::Interval,
            "UTC",
            "2026-03-01T09:00",
            u32::MAX,
            Missed::Latest,
        ),
        // Interval anchored in a nonexistent DST gap has no UTC anchor instant.
        schedule(
            Frequency::Interval,
            "America/New_York",
            "2026-03-08T02:30",
            30,
            Missed::Latest,
        ),
    ];

    let after = utc(2026, 3, 1, 0, 0, 0);
    let now = utc(2026, 3, 2, 0, 0, 0);
    for case in &invalid {
        assert!(case.validate().is_err(), "expected invalid: {case:?}");
        assert!(case.next(after, 1).is_err(), "expected next err: {case:?}");
        assert!(
            case.due(after, now, false).is_err(),
            "expected due err: {case:?}"
        );
    }
}
