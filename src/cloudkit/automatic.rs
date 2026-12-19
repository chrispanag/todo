//! Foreground scheduling shared by the Mac and iOS. The short UI timer only
//! checks local SQLite state. Network work runs separately on a worker.
use super::manual;
use crate::{storage::Store, sync::SyncReport};
use anyhow::Result;
use std::{
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};

#[derive(Default)]
struct Schedule {
    next: Option<Instant>,
    retry_until: Option<Instant>,
    activation_pending: bool,
    // Native signal 1 is a matching push. 2 also witnessed an unfocused Mac.
    push_pending: u8,
    delivery: Option<String>,
    // First queued edit, last change and the outline and queue revisions.
    batch: Option<(Instant, Instant, (i64, i64))>,
    idle: u8,
    last_success: Option<chrono::DateTime<chrono::Local>>,
    failures: u8,
}

impl Schedule {
    fn due(&mut self, now: Instant, edits: Option<(i64, i64)>, activated: bool) -> bool {
        // A timer tick can observe a push during backoff, or lose the race
        // for the worker. Keep it until an automatic pass actually starts.
        self.activation_pending |= activated;
        let wake = self.activation_pending || self.push_pending != 0;
        if self.retry_until.is_some_and(|until| now < until) {
            return false;
        }
        if let Some(stamp) = edits {
            let (start, last, previous) = self.batch.get_or_insert((now, now, stamp));
            if *previous != stamp {
                *previous = stamp;
                *last = now;
            }
            // Let rapid saves settle for one local polling interval. Never
            // starve continuous editing or defer a push, activation or retry.
            if !wake
                && self.failures == 0
                && now.duration_since(*last) < Duration::from_millis(400)
                && now.duration_since(*start) < Duration::from_secs(2)
            {
                return false;
            }
        } else {
            self.batch = None;
        }
        if wake {
            // After a long idle period, give the other device time to answer
            // even if this first foreground pass finds no remote changes.
            self.idle = 0;
        }
        self.next.is_none_or(|next| now >= next)
            || (self.failures == 0 && (edits.is_some() || wake))
    }

    fn started(&mut self, now: Instant, background: bool) -> Trigger {
        // Attribute a pass only after winning the worker. A push coinciding
        // with a due poll, activation or local edit cannot prove early wake.
        let activated = std::mem::take(&mut self.activation_pending);
        let pushed = std::mem::take(&mut self.push_pending);
        let early_ms = self
            .next
            .map_or(0, |next| next.saturating_duration_since(now).as_millis());
        let name = if background && pushed != 0 {
            "background"
        } else if background || self.batch.is_some() {
            "other"
        } else if activated {
            "activation"
        } else if pushed == 2 && early_ms > 0 {
            "unfocused-push"
        } else if pushed == 1 && early_ms > 0 {
            "push"
        } else if pushed == 0 && self.next.is_some_and(|next| now >= next) && self.failures == 0 {
            "poll"
        } else {
            "other"
        };
        Trigger { name, early_ms }
    }

    fn complete(&mut self, now: Instant, changed: Option<bool>, retry_after: Duration) {
        self.batch = None;
        self.retry_until = (!retry_after.is_zero()).then(|| now + retry_after);
        let delay = match changed {
            Some(changed) => {
                self.last_success = Some(chrono::Local::now());
                self.failures = 0;
                self.idle = if changed {
                    0
                } else {
                    self.idle.saturating_add(1)
                };
                // Watch for a quick response from the other device after edits.
                match self.idle {
                    0..=3 => 5,
                    4..=8 => 10,
                    9..=12 => 30,
                    _ => 60,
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

#[derive(serde::Serialize)]
pub struct Status {
    pub detail: String,
    pub paused: Option<bool>,
}

pub fn status(store: &Store) -> Result<Status> {
    let environment = match manual::environment() {
        Some(super::Environment::Development) => "Development",
        Some(super::Environment::Production) => "Production",
        None => "Local",
    };
    let mut detail = format!("{environment} · End-to-end encrypted");
    if let Some(zone) = manual::delivery_zone() {
        detail.push_str(&format!("\n{zone}"));
        if let Some(delivery) = &SCHEDULE.lock().unwrap().delivery {
            detail.push_str(&format!("\n{delivery}"));
        }
    }
    let Some(pending) = store.sync_pending()? else {
        detail.push_str("\nUse Sync Now to enable automatic sync on this device.");
        return Ok(Status {
            detail,
            paused: None,
        });
    };
    let paused = store.sync_paused()?;
    detail.push_str(if paused {
        "\nAutomatic sync paused"
    } else {
        "\nAutomatic sync on"
    });
    let (count, copies) = store.sync_counts()?;
    if pending && count == 0 {
        detail.push_str("\nUpload awaiting confirmation");
    } else {
        detail.push_str(&format!("\nPending changes — {count}"));
    }
    if let Some(last) = SCHEDULE.lock().unwrap().last_success {
        detail.push_str(&format!(
            "\nLast successful sync — {}",
            last.format("%b %d, %H:%M")
        ));
    } else {
        detail.push_str("\nNo successful sync this session");
    }
    if copies > 0 {
        detail.push_str(&format!(
            "\nCompeting edits preserved automatically ({copies})."
        ));
    }
    detail.push_str("\nPausing preserves pending edits. Sync Now still works.");
    Ok(Status {
        detail,
        paused: Some(paused),
    })
}

/// Only a confirmed sync creates a checkpoint. Generating an invitation,
/// opening a local store and saving a draft must never opt a user in.
pub fn due(store: &Store, activated: bool) -> bool {
    if manual::environment().is_none() || manual::busy() {
        return false;
    }
    let Ok(Some(pending)) = store.automatic_pending() else {
        return false;
    };
    let edits = if pending {
        let Ok(stamp) = store.sync_stamp() else {
            return false;
        };
        Some(stamp)
    } else {
        None
    };
    let mut schedule = SCHEDULE.lock().unwrap();
    let pushed = unsafe { super::todos_cloud_take_push() };
    if pushed != 0 {
        schedule.push_pending = pushed;
    }
    schedule.due(Instant::now(), edits, activated)
}

pub(super) struct Trigger {
    name: &'static str,
    early_ms: u128,
}

pub(super) fn started(background: bool) -> Trigger {
    SCHEDULE.lock().unwrap().started(Instant::now(), background)
}

impl Trigger {
    pub(super) fn record(&self, before: usize, report: &SyncReport) {
        let Some(zone) = manual::delivery_zone() else {
            return;
        };
        let detail = format!(
            "trigger={} before={before} after={} accepted={} early_ms={}",
            self.name, report.cursor, report.accepted, self.early_ms,
        );
        eprintln!("DELIVERY_SYNC zone={zone} {detail}");
        // Keep only the most recent checkpoint advance for the opt-in UI test.
        // An idle foreground refresh must not erase background evidence.
        if report.cursor > before {
            SCHEDULE.lock().unwrap().delivery = Some(detail);
        }
    }
}

pub(super) fn completed(changed: Option<bool>, retry_after: Duration) {
    SCHEDULE
        .lock()
        .unwrap()
        .complete(Instant::now(), changed, retry_after);
}

pub async fn sync_local() -> Result<()> {
    manual::check_local_sync()?;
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
    fn idle_checks_slow_down_and_reactivation_wakes_immediately() {
        let mut schedule = Schedule::default();
        let now = Instant::now();
        assert!(schedule.due(now, None, false));
        for _ in 0..50 {
            schedule.complete(now, Some(false), Duration::ZERO);
        }
        assert!(!schedule.due(now + Duration::from_secs(59), None, false));
        assert!(schedule.due(now + Duration::from_secs(60), None, false));
        assert!(schedule.due(now, None, true));
        schedule.started(now, false);
        assert!(!schedule.due(now, Some((1, 1)), false));
        schedule.complete(now, Some(false), Duration::ZERO);
        assert!(schedule.due(now + Duration::from_secs(5), None, false));
        for _ in 0..4 {
            schedule.complete(now, Some(false), Duration::ZERO);
        }
        assert!(schedule.due(now + Duration::from_secs(10), None, false));
        schedule.complete(now, Some(true), Duration::ZERO);
        assert!(schedule.due(now + Duration::from_secs(5), None, false));
    }

    #[test]
    fn bursts_wait_for_quiet_but_continuous_edits_flush_and_pushes_bypass() {
        let mut schedule = Schedule::default();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        assert!(!schedule.due(start, Some((1, 1)), false));
        assert!(!schedule.due(at(400), Some((1, 2)), false));
        assert!(!schedule.due(at(800), Some((2, 2)), false));
        assert!(schedule.due(at(1200), Some((2, 2)), false));
        schedule.complete(at(1200), Some(true), Duration::ZERO);
        for n in 0..5 {
            assert!(!schedule.due(at(1600 + 400 * n), Some((2, n as i64)), false));
        }
        assert!(schedule.due(at(3600), Some((2, 6)), false));
        schedule.complete(at(3600), Some(true), Duration::ZERO);
        assert!(schedule.due(at(3700), Some((2, 7)), true));
    }

    #[test]
    fn offline_edits_do_not_bypass_backoff_or_cloudkit_retry_after() {
        let mut schedule = Schedule::default();
        let now = Instant::now();
        schedule.complete(now, None, Duration::ZERO);
        assert!(!schedule.due(now, Some((1, 1)), true));
        assert!(schedule.due(now + Duration::from_secs(2), Some((1, 1)), false));
        schedule.started(now, false);
        schedule.complete(now, None, Duration::from_secs(60));
        assert!(!schedule.due(now + Duration::from_secs(59), Some((1, 1)), true));
        assert!(schedule.due(now + Duration::from_secs(60), Some((1, 1)), false));
        schedule.started(now, false);
        schedule.complete(now, Some(false), Duration::ZERO);
        assert!(!schedule.due(now, Some((1, 1)), false));
    }

    #[test]
    fn private_drafts_do_not_delay_a_queued_save() -> Result<()> {
        use crate::model::{List, TodoDraft};
        let dir = tempfile::tempdir()?;
        let mut ui = Store::open(dir.path())?;
        SyncEngine::with_key(Store::open(dir.path())?, "test", &SyncKey::generate()?)?
            .enroll_fixture()?;
        let (key, _) = ui.add_title(TodoView::Personal, "Ready")?;
        let mut schedule = Schedule::default();
        let now = Instant::now();
        let stamp = ui.sync_stamp()?;
        assert!(!schedule.due(now, Some(stamp), false));
        ui.protect_draft(
            &List::default(),
            &TodoDraft {
                title: "Private".into(),
                ..Default::default()
            },
        )?;
        assert_eq!(ui.sync_stamp()?, stamp);
        assert!(schedule.due(
            now + Duration::from_millis(400),
            Some(ui.sync_stamp()?),
            false
        ));
        Store::open(dir.path())?.write(Some(key), None)?;
        assert_ne!(ui.sync_stamp()?, stamp);
        Ok(())
    }

    #[test]
    fn push_survives_server_delay_and_a_lost_worker_race() {
        let mut schedule = Schedule::default();
        let now = Instant::now();
        for _ in 0..15 {
            schedule.complete(now, Some(false), Duration::from_secs(8));
        }
        let at = |s| now + Duration::from_secs(s);
        schedule.push_pending = 2;
        assert!(!schedule.due(at(2), None, false));
        assert!(!schedule.due(at(7), None, false));
        // Normal idle polling would wait a full minute. No new push arrives.
        assert!(schedule.due(at(8), None, false));
        assert!(schedule.due(at(9), Some((1, 1)), false));
        assert_eq!(schedule.started(at(9), false).name, "other");
        schedule.complete(at(9), Some(false), Duration::ZERO);
        assert!(!schedule.due(at(10), None, false));
        assert!(schedule.due(at(14), None, false));
    }

    #[test]
    fn only_a_matching_push_that_beats_polling_proves_early_delivery() {
        let now = Instant::now();
        let at = |s| now + Duration::from_secs(s);
        for (signal, activation, start, background, expected) in [
            (2, false, 1, false, "unfocused-push"),
            (1, false, 1, false, "push"),
            (2, false, 60, false, "other"), // worker didn't actually start early
            (2, true, 1, false, "activation"),
            (1, false, 61, true, "background"),
            (0, false, 61, true, "other"),
            (0, false, 60, false, "poll"),
        ] {
            let mut schedule = Schedule::default();
            for _ in 0..15 {
                schedule.complete(now, Some(false), Duration::ZERO);
            }
            assert!(!schedule.due(at(1), None, false));
            schedule.push_pending = signal;
            assert!(schedule.due(at(start), None, activation));
            let trigger = schedule.started(at(start), background);
            assert_eq!(trigger.name, expected);
            if expected == "unfocused-push" {
                assert_eq!(trigger.early_ms, 59_000);
            }
            assert_eq!(schedule.push_pending, 0);
            assert!(!schedule.activation_pending);
        }
    }

    #[test]
    fn successful_pass_with_server_delay_cannot_be_woken_early() {
        let mut schedule = Schedule::default();
        let now = Instant::now();
        schedule.complete(now, Some(false), Duration::from_secs(60));
        assert!(!schedule.due(now, Some((1, 1)), true));
        assert!(schedule.due(now + Duration::from_secs(60), None, true));
    }

    #[test]
    fn only_enrolled_databases_wake_and_both_lists_trigger_work() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut ui = Store::open(dir.path())?;
        assert_eq!(ui.sync_pending()?, None);
        assert!(ui.set_sync_paused(true).is_err());
        let mut worker =
            SyncEngine::with_key(Store::open(dir.path())?, "test", &SyncKey::generate()?)?;
        assert_eq!(ui.sync_pending()?, None);
        worker.enroll_fixture()?;
        assert_eq!(ui.sync_pending()?, Some(false));
        ui.add_title(TodoView::Work, "Work")?;
        assert_eq!(ui.automatic_pending()?, Some(true));
        ui.set_sync_paused(true)?;
        let reopened = Store::open(dir.path())?;
        assert_eq!(status(&reopened)?.paused, Some(true));
        assert_eq!(reopened.automatic_pending()?, None);
        assert_eq!(reopened.sync_pending()?, Some(true));
        reopened.set_sync_paused(false)?;
        assert_eq!(ui.automatic_pending()?, Some(true));
        Ok(())
    }
}
