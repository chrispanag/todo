//! Foreground scheduling shared by the Mac and iOS. The short UI timer only
//! checks local SQLite state. Network work runs separately on a worker.
use super::manual;
use crate::storage::Store;
use anyhow::Result;
use std::{
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};

#[derive(Default)]
struct Schedule {
    next: Option<Instant>,
    idle: u8,
    failures: u8,
}

impl Schedule {
    fn due(&mut self, now: Instant, pending: bool, wake: bool) -> bool {
        if wake {
            // After a long idle period, give the other device time to answer
            // even if this first foreground pass finds no remote changes.
            self.idle = 0;
        }
        self.next.is_none_or(|next| now >= next) || (self.failures == 0 && (pending || wake))
    }

    fn complete(&mut self, now: Instant, changed: Option<bool>, retry_after: Duration) {
        let delay = match changed {
            Some(changed) => {
                self.failures = 0;
                self.idle = if changed {
                    0
                } else {
                    self.idle.saturating_add(1)
                };
                // Watch for a quick response from the other device after edits.
                match self.idle {
                    0..=6 => 1,
                    7..=30 => 2,
                    31..=40 => 6,
                    _ => 20,
                }
            }
            None => {
                self.failures = (self.failures + 1).min(7);
                1 << self.failures
            }
        };
        self.next = Some(now + Duration::from_secs(delay).max(retry_after));
    }
}

static SCHEDULE: LazyLock<Mutex<Schedule>> = LazyLock::new(Default::default);

/// Only a confirmed sync creates a checkpoint. Generating an invitation,
/// opening a local store and saving a draft must never opt a user in.
pub fn due(store: &Store, activated: bool) -> bool {
    if manual::environment().is_none() || manual::busy() {
        return false;
    }
    let Ok(Some(pending)) = store.sync_pending() else {
        return false;
    };
    let pushed = unsafe { super::todos_cloud_take_push() };
    SCHEDULE
        .lock()
        .unwrap()
        .due(Instant::now(), pending, activated || pushed)
}

pub(super) fn completed(changed: Option<bool>, retry_after: Duration) {
    SCHEDULE
        .lock()
        .unwrap()
        .complete(Instant::now(), changed, retry_after);
}

pub async fn sync_local() -> Result<()> {
    manual::automatic(Store::local).await.map(|_| ())
}

#[cfg(target_os = "macos")]
pub fn register_mac() {
    unsafe extern "C" {
        fn todos_cloud_register_mac();
    }
    unsafe { todos_cloud_register_mac() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{model::TodoView, pairing::SyncKey, sync::SyncEngine};

    #[test]
    fn idle_checks_slow_down_but_edits_and_reactivation_wake_immediately() {
        let mut schedule = Schedule::default();
        let now = Instant::now();
        assert!(schedule.due(now, false, false));
        for _ in 0..50 {
            schedule.complete(now, Some(false), Duration::ZERO);
        }
        assert!(!schedule.due(now + Duration::from_secs(19), false, false));
        assert!(schedule.due(now + Duration::from_secs(20), false, false));
        assert!(schedule.due(now, false, true));
        assert!(schedule.due(now, true, false));
        schedule.complete(now, Some(false), Duration::ZERO);
        assert!(schedule.due(now + Duration::from_secs(1), false, false));
        for _ in 0..20 {
            schedule.complete(now, Some(false), Duration::ZERO);
        }
        assert!(schedule.due(now + Duration::from_secs(2), false, false));
        schedule.complete(now, Some(true), Duration::ZERO);
        assert!(schedule.due(now + Duration::from_secs(1), false, false));
    }

    #[test]
    fn offline_edits_do_not_bypass_backoff_or_cloudkit_retry_after() {
        let mut schedule = Schedule::default();
        let now = Instant::now();
        schedule.complete(now, None, Duration::ZERO);
        assert!(!schedule.due(now, true, true));
        assert!(schedule.due(now + Duration::from_secs(2), true, false));
        schedule.complete(now, None, Duration::from_secs(60));
        assert!(!schedule.due(now + Duration::from_secs(59), true, true));
        assert!(schedule.due(now + Duration::from_secs(60), true, false));
        schedule.complete(now, Some(false), Duration::ZERO);
        assert!(schedule.due(now, true, false));
    }

    #[test]
    fn only_enrolled_databases_wake_and_both_lists_trigger_work() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut ui = Store::open(dir.path())?;
        assert_eq!(ui.sync_pending()?, None);
        let _worker =
            SyncEngine::with_key(Store::open(dir.path())?, "test", &SyncKey::generate()?)?;
        assert_eq!(ui.sync_pending()?, Some(false));
        ui.add_title(TodoView::Work, "Work")?;
        assert_eq!(ui.sync_pending()?, Some(true));
        Ok(())
    }
}
