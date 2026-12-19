use super::*;
use pollster::block_on;

#[link(name = "todos_cloudkit_tests", kind = "static")]
unsafe extern "C" {
    fn todos_cloud_fake_new() -> *mut NSObject;
    fn todos_cloud_fake_session(cloud: &NSObject) -> *mut TDCloudSession;
    fn todos_cloud_fake_swap_after_read(cloud: &NSObject, replacement: &NSObject);
    fn todos_cloud_fake_fault(cloud: &NSObject, fault: &NSString);
    fn todos_cloud_fake_finish_cancelled(cloud: &NSObject) -> bool;
    fn todos_cloud_fake_upload_removed(cloud: &NSObject) -> bool;
    fn todos_cloud_fake_subscribed(cloud: &NSObject) -> bool;
}

pub(crate) struct Fake(Retained<NSObject>);

impl Fake {
    pub(crate) fn new() -> Self {
        Self(unsafe { Retained::from_raw(todos_cloud_fake_new()) }.unwrap())
    }

    pub(crate) fn finish_cancelled(&self) -> bool {
        unsafe { todos_cloud_fake_finish_cancelled(&self.0) }
    }

    pub(crate) fn swap_after_read(&self, replacement: &Self) {
        unsafe { todos_cloud_fake_swap_after_read(&self.0, &replacement.0) };
    }

    pub(crate) fn fault(&self, name: &str) {
        unsafe { todos_cloud_fake_fault(&self.0, &NSString::from_str(name)) };
    }

    pub(crate) fn open(&self) -> Result<CloudKitTransport> {
        self.connect(Environment::Development)
    }

    pub(super) fn session(&self) -> Retained<TDCloudSession> {
        unsafe { Retained::from_raw(todos_cloud_fake_session(&self.0)) }.unwrap()
    }

    fn connect(&self, env: Environment) -> Result<CloudKitTransport> {
        block_on(CloudKitTransport::open(
            self.session(),
            "iCloud.example.Tests",
            env,
        ))
    }
}

#[test]
fn stalled_foreground_request_cancels_and_retries_the_staged_upload() -> Result<()> {
    use crate::{model::TodoView, pairing::SyncKey, storage::Store, sync::SyncEngine};
    let fake = Fake::new();
    let mut transport = fake.open()?;
    transport.request_timeout = Duration::from_millis(100);
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path())?;
    store.add_title(TodoView::Work, "queued")?;
    let key = SyncKey::generate()?;
    let mut engine = SyncEngine::with_key(store, transport.scope(), &key)?;
    fake.fault("stall-save");
    let error = block_on(engine.sync_batched(&mut transport)).unwrap_err();
    assert!(error.to_string().contains("timed out"));
    assert!(fake.finish_cancelled());
    assert!(block_on(transport.fetch(0)).is_err());
    drop(engine);
    fake.fault("");
    let mut fresh = fake.open()?;
    let store = Store::open(dir.path())?;
    assert_eq!(store.sync_pending()?, Some(true));
    let mut retry = SyncEngine::with_key(store, fresh.scope(), &key)?;
    assert_eq!(block_on(retry.sync_batched(&mut fresh))?.accepted, 1);
    assert_eq!(block_on(retry.sync_batched(&mut fresh))?.cursor, 1);
    assert_eq!(Store::open(dir.path())?.sync_pending()?, Some(false));
    Ok(())
}

#[test]
fn idle_tip_cache_requires_matching_version_position_and_freshness() -> Result<()> {
    let fake = Fake::new();
    let transport = fake.open()?;
    let observe = |version: &str| {
        transport
            .head
            .lock()
            .unwrap()
            .observe(Some(version.to_owned()))
    };
    observe("first");
    transport.remember_tip(64, [1; 16]);
    observe("first");
    assert!(transport.tip_verified(64, [1; 16]));
    assert!(!transport.tip_verified(64, [2; 16]));
    assert!(!transport.tip_verified(65, [1; 16]));
    assert!(!fake.open()?.tip_verified(64, [1; 16]));
    observe("second");
    assert!(!transport.tip_verified(64, [1; 16]));
    transport.remember_tip(64, [1; 16]);
    transport.head.lock().unwrap().verified.as_mut().unwrap().2 -= Duration::from_secs(61);
    assert!(!transport.tip_verified(64, [1; 16]));
    transport.head.lock().unwrap().observe(None);
    transport.remember_tip(64, [1; 16]);
    assert!(!transport.tip_verified(64, [1; 16]));
    Ok(())
}

#[test]
fn subscription_is_private_silent_and_reused_across_sessions() -> Result<()> {
    let fake = Fake::new();
    fake.fault("subscription-offline");
    let transport = fake.open()?;
    transport.subscribe();
    assert!(!unsafe { todos_cloud_fake_subscribed(&fake.0) });
    assert_eq!(block_on(transport.fetch(0))?.head, 0);
    fake.fault("");
    fake.open()?.subscribe();
    fake.open()?.subscribe();
    assert!(unsafe { todos_cloud_fake_subscribed(&fake.0) });
    Ok(())
}

#[test]
fn large_batches_round_trip_as_assets_and_remove_temporary_uploads() -> Result<()> {
    let fake = Fake::new();
    let mut transport = fake.open()?;
    let bytes = vec![47; 1_100_000];
    fake.fault("quota");
    assert!(block_on(transport.append(0, &bytes)).is_err());
    assert!(unsafe { todos_cloud_fake_upload_removed(&fake.0) });
    fake.fault("");
    assert_eq!(
        block_on(transport.append(0, &bytes))?,
        AppendOutcome::Accepted
    );
    assert!(unsafe { todos_cloud_fake_upload_removed(&fake.0) });
    assert_eq!(block_on(transport.fetch(0))?.batches, [bytes]);
    Ok(())
}

#[test]
fn native_pages_preserve_slot_order_and_immutable_retries() -> Result<()> {
    let fake = Fake::new();
    let mut transport = fake.open()?;
    assert_eq!(block_on(transport.fetch(0))?.head, 0);
    for cursor in 0..18 {
        let bytes = [cursor as u8, 0, 255];
        assert_eq!(
            block_on(transport.append(cursor, &bytes))?,
            AppendOutcome::Accepted
        );
    }
    let page = block_on(transport.fetch(0))?;
    assert_eq!(page.head, 18);
    assert_eq!(
        page.batches,
        (0..16).map(|i| vec![i, 0, 255]).collect::<Vec<_>>()
    );
    assert_eq!(
        block_on(transport.fetch(16))?.batches,
        [[16, 0, 255], [17, 0, 255]]
    );
    assert!(block_on(transport.fetch(18))?.batches.is_empty());
    assert!(block_on(transport.fetch(19)).is_err());
    assert_eq!(
        block_on(transport.append(3, &[3, 0, 255]))?,
        AppendOutcome::Accepted
    );
    assert_eq!(
        block_on(transport.append(3, b"other"))?,
        AppendOutcome::Conflict
    );
    assert_eq!(block_on(transport.fetch(3))?.batches[0], [3, 0, 255]);
    Ok(())
}

#[test]
fn concurrent_save_failures_and_lost_replies_are_distinct() -> Result<()> {
    let fake = Fake::new();
    let mut transport = fake.open()?;
    fake.fault("quota");
    assert!(block_on(transport.append(0, b"one")).is_err());
    assert_eq!(block_on(transport.fetch(0))?.head, 0);
    fake.fault("race");
    assert_eq!(
        block_on(transport.append(0, b"one"))?,
        AppendOutcome::Conflict
    );
    assert_eq!(block_on(transport.fetch(0))?.batches[0], b"winner");
    fake.fault("lost-reply");
    assert!(block_on(transport.append(1, b"two")).is_err());
    fake.fault("");
    assert_eq!(
        block_on(transport.append(1, b"two"))?,
        AppendOutcome::Accepted
    );
    assert_eq!(block_on(transport.fetch(0))?.head, 2);
    Ok(())
}

#[test]
fn missing_history_and_non_atomic_zones_fail_closed() -> Result<()> {
    let fake = Fake::new();
    fake.fault("non-atomic");
    assert!(fake.open().is_err());
    fake.fault("");
    let mut transport = fake.open()?;
    block_on(transport.append(0, b"one"))?;
    for fault in ["gap", "bad-head", "no-head"] {
        fake.fault(fault);
        assert!(block_on(transport.fetch(0)).is_err(), "{fault}");
    }
    Ok(())
}

#[test]
fn first_access_notification_requires_a_stable_account_before_opening() -> Result<()> {
    let fake = Fake::new();
    fake.fault("initial-notification");
    let transport = fake.open()?;
    assert_eq!(block_on(transport.fetch(0))?.head, 0);
    for fault in [
        "initial-notification-switch",
        "initial-notification-repeated",
    ] {
        fake.fault(fault);
        assert!(fake.open().is_err(), "{fault}");
    }
    Ok(())
}

#[test]
fn an_account_change_during_a_read_permanently_invalidates_the_session() -> Result<()> {
    let fake = Fake::new();
    let mut transport = fake.open()?;
    assert_ne!(
        transport.scope(),
        fake.connect(Environment::Production)?.scope()
    );
    block_on(transport.append(0, b"one"))?;
    fake.fault("switch-during-read");
    assert!(block_on(transport.fetch(0)).is_err());
    assert_ne!(transport.scope(), fake.open()?.scope());
    fake.fault("");
    assert!(block_on(transport.append(1, b"two")).is_err());
    assert_eq!(block_on(fake.open()?.fetch(0))?.head, 1);
    Ok(())
}
