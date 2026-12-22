use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::tasks::model::{Definition, Draft, Mode};
use crate::tasks::queue::Queue;
use crate::tasks::schedule::{Frequency, Missed, Schedule};

const MIN: i64 = 60;
const HOUR: i64 = 3_600;
const DAY: i64 = 86_400;
/// `2026-01-01T00:00:00Z` (Thursday).
const JAN_1_2026: i64 = 1_767_225_600;

static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let seq = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock after unix epoch")
            .as_nanos();
        let mut dir = std::env::temp_dir();
        dir.push(format!(
            "nabla_task_queue_{}_{}_{}_{tag}",
            std::process::id(),
            nanos,
            seq
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn daily_schedule(start: &str, missed: Missed) -> Schedule {
    Schedule {
        kind: Frequency::Daily,
        zone: "UTC".to_string(),
        start: start.to_string(),
        every: 1,
        missed,
    }
}

fn once_schedule(start: &str, missed: Missed) -> Schedule {
    Schedule {
        kind: Frequency::Once,
        zone: "UTC".to_string(),
        start: start.to_string(),
        every: 1,
        missed,
    }
}

fn task_def(id: &str, revision: u64, paused: bool, schedule: Option<Schedule>) -> Definition {
    Definition {
        id: id.to_string(),
        workspace_id: 1,
        workspace_path: "/tmp/nabla-workspace".to_string(),
        revision,
        draft: Draft {
            name: format!("Task {id}"),
            instructions: "Inspect repository status".to_string(),
            provider: "nan".to_string(),
            model: "deepseek-v4-flash".to_string(),
            effort: None,
            mode: Mode::Interactive,
            schedule,
            automatic: false,
            timeout_minutes: 15,
            wait_timeout_minutes: 1440,
            required_file: None,
            automation: None,
            access: None,
        },
        paused,
    }
}

fn single_json_file(dir: &Path) -> PathBuf {
    let files: Vec<PathBuf> = fs::read_dir(dir)
        .expect("read data dir")
        .map(|entry| entry.expect("dir entry").path())
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("json"))
        .collect();
    assert_eq!(files.len(), 1, "expected one queue json file: {files:?}");
    files.into_iter().next().expect("queue file")
}

fn pin_past_mtime(path: &Path) -> SystemTime {
    let past = UNIX_EPOCH + Duration::from_secs(1_000_000_000);
    let file = fs::OpenOptions::new()
        .write(true)
        .open(path)
        .expect("open queue file for mtime");
    file.set_modified(past).expect("set past mtime");
    fs::metadata(path)
        .expect("read pinned metadata")
        .modified()
        .expect("read pinned mtime")
}

#[test]
fn missing_file_starts_empty_and_idle_ticks_do_not_write() {
    let dir = TempDir::new("idle_no_write");
    let mut queue = Queue::open(dir.path()).expect("open empty queue");
    assert!(!queue.suspended());
    assert_eq!(queue.due("t1"), None);

    // No-op operations on an empty queue should not create a file.
    queue
        .refresh(&[], JAN_1_2026 + 8 * HOUR, false)
        .expect("empty refresh");
    queue.suspend(false).expect("idempotent suspend false");
    queue
        .consume("missing", JAN_1_2026 + 8 * HOUR)
        .expect("consume missing id");
    assert_eq!(
        fs::read_dir(dir.path()).expect("read dir").count(),
        0,
        "no file should be created when nothing changed"
    );

    // New definition anchors at now with no backfill even though start is earlier.
    let def = task_def(
        "t1",
        1,
        false,
        Some(daily_schedule("2025-12-20T09:00", Missed::Latest)),
    );
    queue
        .refresh(std::slice::from_ref(&def), JAN_1_2026 + 8 * HOUR, true)
        .expect("anchor new task");
    assert_eq!(queue.due("t1"), None);

    let file = single_json_file(dir.path());
    let pinned = pin_past_mtime(&file);

    // Idle ticks before 09:00 must not rewrite the file.
    queue
        .refresh(
            std::slice::from_ref(&def),
            JAN_1_2026 + 8 * HOUR + MIN,
            false,
        )
        .expect("idle tick 1");
    queue
        .refresh(
            std::slice::from_ref(&def),
            JAN_1_2026 + 8 * HOUR + 30 * MIN,
            false,
        )
        .expect("idle tick 2");
    assert_eq!(queue.due("t1"), None);
    assert_eq!(
        fs::metadata(&file)
            .expect("meta")
            .modified()
            .expect("mtime"),
        pinned,
        "idle refresh must not write to disk"
    );
}

#[test]
fn ten_missed_occurrences_sleep_and_restart_respect_missed_policies() {
    let dir = TempDir::new("missed_policies");
    let defs = vec![
        task_def(
            "skip",
            1,
            false,
            Some(daily_schedule("2026-01-01T09:00", Missed::Skip)),
        ),
        task_def(
            "latest",
            1,
            false,
            Some(daily_schedule("2026-01-01T09:00", Missed::Latest)),
        ),
        task_def(
            "startup",
            1,
            false,
            Some(daily_schedule("2026-01-01T09:00", Missed::OnStartup)),
        ),
    ];

    let mut queue = Queue::open(dir.path()).expect("open");
    queue
        .refresh(&defs, JAN_1_2026 + 8 * HOUR, false)
        .expect("anchor");

    // Ten daily occurrences pass while sleeping: Jan 1..Jan 10 at 09:00.
    let day10_09 = JAN_1_2026 + 9 * DAY + 9 * HOUR;
    let wake_time = JAN_1_2026 + 9 * DAY + 12 * HOUR;
    queue
        .refresh(&defs, wake_time, false)
        .expect("delayed wake while awake");

    assert_eq!(queue.due("skip"), None);
    assert_eq!(queue.due("latest"), Some(day10_09));
    assert_eq!(
        queue.due("startup"),
        None,
        "OnStartup must wait for relaunch on delayed wake while awake"
    );

    // Relaunch after sleep: Skip stays None, Latest stays single, OnStartup catches up.
    let mut reopened = Queue::open(dir.path()).expect("reopen");
    reopened
        .refresh(&defs, wake_time + 5 * MIN, true)
        .expect("startup refresh");
    assert_eq!(reopened.due("skip"), None);
    assert_eq!(reopened.due("latest"), Some(day10_09));
    assert_eq!(reopened.due("startup"), Some(day10_09));

    // Reopening again without consuming keeps the exact same pending occurrences.
    let mut reopened_again = Queue::open(dir.path()).expect("reopen again");
    reopened_again
        .refresh(&defs, wake_time + 10 * MIN, true)
        .expect("second startup refresh");
    assert_eq!(reopened_again.due("latest"), Some(day10_09));
    assert_eq!(reopened_again.due("startup"), Some(day10_09));

    // Consuming clears only the consumed tasks and prevents requeuing on restart.
    reopened_again
        .consume("latest", day10_09)
        .expect("consume latest");
    assert_eq!(reopened_again.due("latest"), None);
    assert_eq!(reopened_again.due("startup"), Some(day10_09));

    reopened_again
        .consume("startup", day10_09)
        .expect("consume startup");
    let mut after_consume = Queue::open(dir.path()).expect("reopen after consume");
    after_consume
        .refresh(&defs, wake_time + 15 * MIN, true)
        .expect("restart after consume");
    assert_eq!(after_consume.due("skip"), None);
    assert_eq!(after_consume.due("latest"), None);
    assert_eq!(after_consume.due("startup"), None);
}

#[test]
fn on_startup_missed_while_awake_is_superseded_by_next_on_time_occurrence() {
    let dir = TempDir::new("on_startup_awake_then_ontime");
    let defs = vec![task_def(
        "t1",
        1,
        false,
        Some(daily_schedule("2026-01-01T09:00", Missed::OnStartup)),
    )];

    let mut queue = Queue::open(dir.path()).expect("open");
    queue
        .refresh(&defs, JAN_1_2026 + 8 * HOUR, false)
        .expect("anchor");

    // Delayed wake while awake misses day 1 09:00.
    queue
        .refresh(&defs, JAN_1_2026 + 12 * HOUR, false)
        .expect("delayed wake");
    assert_eq!(queue.due("t1"), None);

    // Stay awake until day 2 09:00:15 (within the 60s on-time window).
    let day2_09 = JAN_1_2026 + DAY + 9 * HOUR;
    queue
        .refresh(&defs, day2_09 + 15, false)
        .expect("next occurrence on time");
    assert_eq!(queue.due("t1"), Some(day2_09));

    queue.consume("t1", day2_09).expect("consume day 2");
    let mut reopened = Queue::open(dir.path()).expect("reopen");
    reopened
        .refresh(&defs, day2_09 + 10 * MIN, true)
        .expect("restart after consume");
    assert_eq!(reopened.due("t1"), None);
}

#[test]
fn pending_due_persists_past_grace_and_coalesces_to_latest() {
    let dir = TempDir::new("coalesce_latest");
    let defs = vec![task_def(
        "t1",
        1,
        false,
        Some(daily_schedule("2026-01-01T09:00", Missed::Skip)),
    )];

    let day1_09 = JAN_1_2026 + 9 * HOUR;
    let day2_09 = JAN_1_2026 + DAY + 9 * HOUR;

    let mut queue = Queue::open(dir.path()).expect("open");
    queue
        .refresh(&defs, JAN_1_2026 + 8 * HOUR, false)
        .expect("anchor");

    // Day 1 fires on time.
    queue
        .refresh(&defs, day1_09 + 10, false)
        .expect("day 1 due");
    assert_eq!(queue.due("t1"), Some(day1_09));

    // Still pending well after the 60-second on-time window.
    queue
        .refresh(&defs, day1_09 + 15 * MIN, false)
        .expect("still pending");
    assert_eq!(queue.due("t1"), Some(day1_09));

    // Day 2 arrives on time before day 1 was consumed -> coalesces to day 2.
    queue
        .refresh(&defs, day2_09 + 5, false)
        .expect("coalesce to day 2");
    assert_eq!(queue.due("t1"), Some(day2_09));

    // A stale consume for day 1 must not clear the newer day 2 occurrence.
    queue.consume("t1", day1_09).expect("stale consume ignored");
    assert_eq!(queue.due("t1"), Some(day2_09));

    queue.consume("t1", day2_09).expect("consume day 2");
    assert_eq!(queue.due("t1"), None);
}

#[test]
fn revision_pause_resume_and_delete_reanchor_and_clear_stale_entries() {
    let dir = TempDir::new("lifecycle_transitions");
    let day1_09 = JAN_1_2026 + 9 * HOUR;
    let day2_09 = JAN_1_2026 + DAY + 9 * HOUR;
    let day8_09 = JAN_1_2026 + 7 * DAY + 9 * HOUR;

    let mut def = task_def(
        "t1",
        1,
        false,
        Some(daily_schedule("2026-01-01T09:00", Missed::Latest)),
    );
    let mut queue = Queue::open(dir.path()).expect("open");
    queue
        .refresh(std::slice::from_ref(&def), JAN_1_2026 + 8 * HOUR, false)
        .expect("anchor");
    queue
        .refresh(std::slice::from_ref(&def), day1_09, false)
        .expect("day 1 due");
    assert_eq!(queue.due("t1"), Some(day1_09));

    // Editing bumps revision: clears pending due and re-anchors without backfill.
    def.revision = 2;
    queue
        .refresh(std::slice::from_ref(&def), day1_09 + 5 * MIN, false)
        .expect("revision edit");
    assert_eq!(queue.due("t1"), None);

    // Day 2 fires on schedule.
    queue
        .refresh(std::slice::from_ref(&def), day2_09, false)
        .expect("day 2 due");
    assert_eq!(queue.due("t1"), Some(day2_09));

    // Pausing clears pending due and ignores missed occurrences while paused.
    def.paused = true;
    queue
        .refresh(std::slice::from_ref(&def), day2_09 + 5 * MIN, false)
        .expect("pause");
    assert_eq!(queue.due("t1"), None);

    let day7_12 = JAN_1_2026 + 6 * DAY + 12 * HOUR;
    queue
        .refresh(std::slice::from_ref(&def), day7_12, false)
        .expect("tick while paused");
    assert_eq!(queue.due("t1"), None);

    // Resuming re-anchors at now with no backfill of days 3..7, even across restart.
    def.paused = false;
    queue
        .refresh(std::slice::from_ref(&def), day7_12, false)
        .expect("resume");
    assert_eq!(queue.due("t1"), None);

    let mut reopened = Queue::open(dir.path()).expect("reopen after resume");
    reopened
        .refresh(std::slice::from_ref(&def), day7_12 + 5 * MIN, true)
        .expect("restart after resume");
    assert_eq!(reopened.due("t1"), None);

    // Next future occurrence fires normally.
    reopened
        .refresh(std::slice::from_ref(&def), day8_09, false)
        .expect("day 8 due");
    assert_eq!(reopened.due("t1"), Some(day8_09));

    // Deleting the definition clears stale persisted state.
    reopened
        .refresh(&[], day8_09 + MIN, false)
        .expect("delete definition");
    assert_eq!(reopened.due("t1"), None);

    let after_delete = Queue::open(dir.path()).expect("reopen after delete");
    assert_eq!(after_delete.due("t1"), None);
}

#[test]
fn once_schedule_ends_after_single_occurrence() {
    let dir = TempDir::new("once_schedule");
    let day1_09 = JAN_1_2026 + 9 * HOUR;
    let defs = vec![task_def(
        "oneoff",
        1,
        false,
        Some(once_schedule("2026-01-01T09:00", Missed::Latest)),
    )];

    let mut queue = Queue::open(dir.path()).expect("open");
    queue
        .refresh(&defs, JAN_1_2026 + 8 * HOUR, false)
        .expect("anchor");
    queue
        .refresh(&defs, day1_09 + 10, false)
        .expect("once fires");
    assert_eq!(queue.due("oneoff"), Some(day1_09));

    queue.consume("oneoff", day1_09).expect("consume once");
    let mut reopened = Queue::open(dir.path()).expect("reopen");
    reopened
        .refresh(&defs, day1_09 + DAY, true)
        .expect("restart after once");
    assert_eq!(reopened.due("oneoff"), None);
}

#[test]
fn backward_clock_across_restarts_never_requeues_consumed_or_skipped() {
    let dir = TempDir::new("backward_clock");
    let day1_09 = JAN_1_2026 + 9 * HOUR;
    let day2_09 = JAN_1_2026 + DAY + 9 * HOUR;
    let defs = vec![
        task_def(
            "consumed",
            1,
            false,
            Some(daily_schedule("2026-01-01T09:00", Missed::Latest)),
        ),
        task_def(
            "skipped",
            1,
            false,
            Some(daily_schedule("2026-01-01T09:00", Missed::Skip)),
        ),
    ];

    let mut queue = Queue::open(dir.path()).expect("open");
    queue
        .refresh(&defs, JAN_1_2026 + 8 * HOUR, false)
        .expect("anchor");

    // Jump past 09:00: "consumed" catches up and gets consumed; "skipped" skips 09:00.
    queue
        .refresh(&defs, JAN_1_2026 + 12 * HOUR, false)
        .expect("advance to noon");
    assert_eq!(queue.due("consumed"), Some(day1_09));
    assert_eq!(queue.due("skipped"), None);
    queue.consume("consumed", day1_09).expect("consume day 1");

    // Restart with the clock stepped backward before 09:00.
    let mut reopened = Queue::open(dir.path()).expect("reopen backward");
    reopened
        .refresh(&defs, day1_09 - 10 * MIN, true)
        .expect("backward restart");
    assert_eq!(reopened.due("consumed"), None);
    assert_eq!(reopened.due("skipped"), None);

    // Clock crosses 09:00 a second time: neither task may requeue day 1 09:00.
    reopened
        .refresh(&defs, day1_09 + 5, false)
        .expect("repeat crossing");
    assert_eq!(reopened.due("consumed"), None);
    assert_eq!(reopened.due("skipped"), None);

    // Day 2 09:00 fires normally for both.
    reopened
        .refresh(&defs, day2_09 + 5, false)
        .expect("day 2 crossing");
    assert_eq!(reopened.due("consumed"), Some(day2_09));
    assert_eq!(reopened.due("skipped"), Some(day2_09));
}

#[test]
fn suspend_persists_across_reopen_and_skips_redundant_writes() {
    let dir = TempDir::new("suspend");
    let mut queue = Queue::open(dir.path()).expect("open");
    assert!(!queue.suspended());

    queue.suspend(true).expect("suspend true");
    assert!(queue.suspended());

    let file = single_json_file(dir.path());
    let pinned = pin_past_mtime(&file);
    queue.suspend(true).expect("idempotent suspend true");
    assert_eq!(
        fs::metadata(&file)
            .expect("meta")
            .modified()
            .expect("mtime"),
        pinned,
        "idempotent suspend must not rewrite the file"
    );

    let mut reopened = Queue::open(dir.path()).expect("reopen");
    assert!(reopened.suspended());
    reopened.suspend(false).expect("suspend false");
    assert!(!reopened.suspended());

    let reopened_again = Queue::open(dir.path()).expect("reopen again");
    assert!(!reopened_again.suspended());
}

#[test]
fn interval_schedule_queues_and_coalesces_occurrences() {
    let dir = TempDir::new("interval");
    let schedule = Schedule {
        kind: Frequency::Interval,
        zone: "UTC".to_string(),
        start: "2026-01-01T08:00".to_string(),
        every: 15,
        missed: Missed::Latest,
    };
    let anchor = JAN_1_2026 + 8 * HOUR;
    let occs = schedule
        .next(anchor, 3)
        .expect("compute interval occurrences");
    assert_eq!(occs.len(), 3);

    let defs = vec![task_def("iv", 1, false, Some(schedule))];
    let mut queue = Queue::open(dir.path()).expect("open");
    queue.refresh(&defs, anchor, false).expect("anchor");
    assert_eq!(queue.due("iv"), None);

    queue.refresh(&defs, occs[0], false).expect("first due");
    assert_eq!(queue.due("iv"), Some(occs[0]));

    queue
        .refresh(&defs, occs[2] + 5 * MIN, false)
        .expect("coalesce to third");
    assert_eq!(queue.due("iv"), Some(occs[2]));

    queue.consume("iv", occs[2]).expect("consume third");
    assert_eq!(queue.due("iv"), None);
}

#[test]
fn corrupt_file_errors_and_invalid_schedule_preserves_existing_state() {
    let dir = TempDir::new("errors");
    let valid_def = task_def(
        "ok",
        1,
        false,
        Some(daily_schedule("2026-01-01T09:00", Missed::Latest)),
    );
    let mut queue = Queue::open(dir.path()).expect("open");
    queue
        .refresh(
            std::slice::from_ref(&valid_def),
            JAN_1_2026 + 8 * HOUR,
            false,
        )
        .expect("anchor valid");
    queue
        .refresh(
            std::slice::from_ref(&valid_def),
            JAN_1_2026 + 9 * HOUR,
            false,
        )
        .expect("queue valid");
    assert_eq!(queue.due("ok"), Some(JAN_1_2026 + 9 * HOUR));

    // Invalid schedule fails refresh without disturbing persisted or in-memory state.
    let invalid_def = task_def(
        "bad",
        1,
        false,
        Some(Schedule {
            kind: Frequency::Interval,
            zone: "UTC".to_string(),
            start: "not-a-timestamp".to_string(),
            every: 0,
            missed: Missed::Latest,
        }),
    );
    let err = queue
        .refresh(
            &[valid_def, invalid_def],
            JAN_1_2026 + 9 * HOUR + MIN,
            false,
        )
        .expect_err("invalid schedule must fail");
    assert!(!err.is_empty());
    assert_eq!(queue.due("ok"), Some(JAN_1_2026 + 9 * HOUR));
    assert_eq!(queue.due("bad"), None);

    // Corrupting the persisted file causes open to fail loudly.
    let file = single_json_file(dir.path());
    fs::write(&file, "{not valid json").expect("corrupt file");
    assert!(Queue::open(dir.path()).is_err());
}
