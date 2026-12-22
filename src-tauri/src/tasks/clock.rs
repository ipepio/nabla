//! Pi must keep the original RPC channel while a dialog is outstanding. Stop
//! charging work time from the first request until the last answer is delivered.
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Expiry {
    Work,
    Response,
}

pub(super) struct RunClock {
    since: Instant,
    spent: Duration,
    waiting_until: Option<i64>,
}

impl RunClock {
    pub fn new(now: Instant) -> Self {
        Self {
            since: now,
            spent: Duration::ZERO,
            waiting_until: None,
        }
    }

    pub fn wait(&mut self, now: Instant, wall: i64, minutes: u32) {
        if self.waiting_until.is_none() {
            self.spent += now.saturating_duration_since(self.since);
            self.since = now;
            self.waiting_until = Some(wall.saturating_add(i64::from(minutes) * 60));
        }
    }

    pub fn resume(&mut self, now: Instant) {
        if self.waiting_until.take().is_some() {
            self.since = now;
        }
    }

    pub fn deadline(&self) -> Option<i64> {
        self.waiting_until
    }

    pub fn expired(&self, now: Instant, wall: i64, work: u32, wait: u32) -> Option<Expiry> {
        let elapsed = now.saturating_duration_since(self.since);
        let budget = Duration::from_secs(u64::from(work) * 60);
        if let Some(deadline) = self.waiting_until {
            if self.spent >= budget {
                return Some(Expiry::Work);
            }
            // Include time asleep, and don't let a backward clock extend a wait.
            (wall >= deadline || elapsed.as_secs() >= u64::from(wait) * 60)
                .then_some(Expiry::Response)
        } else {
            (self.spent + elapsed >= budget).then_some(Expiry::Work)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multiple_dialogs_share_a_wait_and_neither_spend_nor_reset_work_time() {
        let origin = Instant::now();
        let at = |s| origin + Duration::from_secs(s);
        let mut clock = RunClock::new(origin);
        clock.wait(at(50), 50, 1440);
        clock.wait(at(600), 600, 1440);
        assert_eq!(clock.deadline(), Some(86450));
        assert_eq!(clock.expired(at(80000), 80000, 1, 1440), None);
        clock.resume(at(80000));
        clock.wait(at(80005), 80005, 1440);
        clock.resume(at(90000));
        assert_eq!(clock.expired(at(90004), 90004, 1, 1440), None);
        assert_eq!(clock.expired(at(90005), 90005, 1, 1440), Some(Expiry::Work));
    }

    #[test]
    fn response_deadline_accounts_for_sleep_and_clock_changes() {
        let start = Instant::now();
        let mut clock = RunClock::new(start);
        clock.wait(start, 1000, 60);
        assert_eq!(clock.expired(start, 4599, 15, 60), None);
        assert_eq!(clock.expired(start, 4600, 15, 60), Some(Expiry::Response));
        assert_eq!(
            clock.expired(start + Duration::from_secs(3600), 0, 15, 60),
            Some(Expiry::Response)
        );
    }
}
