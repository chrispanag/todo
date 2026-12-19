//! Exercise the public sync pass across transport boundaries. Deliver one
//! batch per page and intervene between fetch, append and read-back.
use super::*;
use crate::pairing::SyncKey;
use crate::sync::{AppendOutcome, Page, SyncEngine, SyncReport, Transport};
use pollster::block_on;
use simulator::SCOPE;

#[derive(Default)]
struct Network {
    relay: Relay,
    scope: Option<&'static str>,
    missing_page: Option<usize>,
    on_append: Option<Interruption>,
}

enum Interruption {
    CompetingWrite(Vec<u8>),
    LocalEdit(PathBuf, Key),
    LostReply,
    InvisibleWrite,
    SwitchAccount,
}

impl Transport for Network {
    fn scope(&self) -> &str {
        self.scope.unwrap_or(SCOPE)
    }

    async fn fetch(&self, cursor: usize) -> Result<Page> {
        let batches = self
            .relay
            .batches
            .get(cursor)
            .filter(|_| self.missing_page != Some(cursor))
            .cloned()
            .into_iter()
            .collect();
        Ok(Page {
            head: self.relay.batches.len(),
            batches,
        })
    }

    async fn append(&mut self, cursor: usize, bytes: &[u8]) -> Result<AppendOutcome> {
        match self.on_append.take() {
            Some(Interruption::CompetingWrite(other)) => self.relay.append(cursor, &other)?,
            Some(Interruption::LocalEdit(path, key)) => {
                Store::open(&path)?.write(Some(key), Some(&todo("Newer")))?;
            }
            Some(Interruption::LostReply) => {
                self.relay.append(cursor, bytes)?;
                bail!("connection closed");
            }
            Some(Interruption::InvisibleWrite) => return Ok(AppendOutcome::Accepted),
            Some(Interruption::SwitchAccount) => self.scope = Some("different account"),
            None => {}
        }
        Transport::append(&mut self.relay, cursor, bytes).await
    }
}

fn run(device: &mut Device, network: &mut Network) -> Result<SyncReport> {
    fn require_send<T: Send>(value: T) -> T {
        value
    }
    block_on(require_send(device.engine.sync(network)))
}

#[test]
fn append_race_rebases_and_retries_in_the_same_pass() -> Result<()> {
    let (mut phone, mut mac, _) = Device::pair()?;
    phone.store.add_title(TodoView::Personal, "Phone")?;
    mac.store.add_title(TodoView::Work, "Mac")?;
    let winner = mac.prepare()?.unwrap().bytes;
    let mut net = Network {
        on_append: Some(Interruption::CompetingWrite(winner.clone())),
        ..Network::default()
    };
    assert_eq!(
        run(&mut phone, &mut net)?,
        SyncReport {
            cursor: 2,
            accepted: 1,
            conflicts: 1
        }
    );
    assert_eq!(net.relay.batches[0], winner);
    converge(&mut mac, &mut phone, &mut net.relay)?;
    assert_eq!(mac.store.portable_snapshot()?.todos().len(), 2);
    Ok(())
}

#[test]
fn automatic_pass_batches_in_flight_edits_with_later_saves() -> Result<()> {
    let (mut phone, mut mac, _) = Device::pair()?;
    let (key, _) = phone.store.add_title(TodoView::Personal, "First")?;
    let mut net = Network {
        on_append: Some(Interruption::LocalEdit(phone.dir.path().to_owned(), key)),
        ..Network::default()
    };
    assert_eq!(block_on(phone.sync_batched(&mut net))?.accepted, 1);
    assert_eq!(phone.store.sync_pending()?, Some(true));
    let key = phone.store.load()?[0].key;
    phone.store.write(Some(key), Some(&todo("Final")))?;
    phone.store.add_title(TodoView::Work, "Work")?;
    assert_eq!(block_on(phone.sync_batched(&mut net))?.accepted, 1);
    assert_eq!(phone.store.sync_pending()?, Some(false));
    run(&mut mac, &mut net)?;
    assert_eq!(mac.store.load()?[0].todo.title, "Final");
    assert_eq!(mac.store.read_view(TodoView::Work)?[0].todo.title, "Work");
    assert_eq!(net.relay.batches.len(), 2);
    Ok(())
}

#[test]
fn another_connection_can_edit_while_an_append_is_in_flight() -> Result<()> {
    let (mut phone, mut mac, _) = Device::pair()?;
    let (key, _) = phone.store.add_title(TodoView::Personal, "First")?;
    let mut net = Network {
        on_append: Some(Interruption::LocalEdit(phone.dir.path().to_owned(), key)),
        ..Network::default()
    };
    assert_eq!(run(&mut phone, &mut net)?.accepted, 2);
    run(&mut mac, &mut net)?;
    assert_eq!(mac.store.load()?[0].todo.title, "Newer");
    assert_eq!(net.relay.batches.len(), 2);
    Ok(())
}

#[test]
fn missing_second_page_does_not_commit_the_first_or_ack_its_receipts() -> Result<()> {
    let (mut phone, mut mac, mut relay) = Device::pair()?;
    phone.store.add_title(TodoView::Personal, "Local")?;
    let sent = phone.prepare()?.unwrap();
    let pending = phone.store.pending_changes()?;
    relay.append(sent.cursor, &sent.bytes)?;
    mac.store.add_title(TodoView::Work, "Second")?;
    mac.sync(&mut relay)?;
    let mut net = Network {
        relay,
        missing_page: Some(1),
        ..Network::default()
    };
    assert!(run(&mut phone, &mut net).is_err());
    phone = phone.restart()?;
    assert_eq!(phone.cursor()?, 0);
    assert_eq!(phone.store.pending_changes()?, pending);
    assert_eq!(phone.prepare()?.unwrap(), sent);
    net.missing_page = None;
    assert_eq!(run(&mut phone, &mut net)?.cursor, 2);
    assert_eq!(
        phone.store.portable_snapshot()?,
        mac.store.portable_snapshot()?
    );
    assert!(phone.store.pending_changes()?.is_empty());
    Ok(())
}

#[test]
fn interrupted_long_history_restarts_at_last_authenticated_checkpoint() -> Result<()> {
    let (mut reader, mut writer, mut relay) = Device::pair()?;
    let (key, _) = writer.store.add_title(TodoView::Personal, "Initial")?;
    writer.sync(&mut relay)?;
    reader.sync(&mut relay)?;
    let mut revision = key;
    for index in 1..=128 {
        writer
            .store
            .write(Some(revision), Some(&todo(&format!("Edit {index}"))))?;
        revision = writer.store.load()?[0].key;
        writer.sync(&mut relay)?;
    }
    let mut net = Network {
        relay,
        missing_page: Some(125),
        ..Network::default()
    };
    assert!(run(&mut reader, &mut net).is_err());
    reader = reader.restart()?;
    assert_eq!(reader.cursor()?, 1);
    assert_eq!(reader.store.load()?[0].todo.title, "Initial");
    net.missing_page = None;
    assert_eq!(run(&mut reader, &mut net)?.cursor, 129);
    assert_eq!(
        reader.store.portable_snapshot()?,
        writer.store.portable_snapshot()?
    );
    Ok(())
}

#[test]
fn ambiguous_write_requires_read_back_before_acknowledgement() -> Result<()> {
    for fault in [
        Interruption::LostReply,
        Interruption::InvisibleWrite,
        Interruption::SwitchAccount,
    ] {
        let (mut phone, _, _) = Device::pair()?;
        phone.store.add_title(TodoView::Personal, "Local")?;
        let sent = phone.prepare()?.unwrap();
        let pending = phone.store.pending_changes()?;
        let mut net = Network {
            on_append: Some(fault),
            ..Network::default()
        };
        assert!(run(&mut phone, &mut net).is_err());
        assert_eq!(phone.cursor()?, 0);
        assert_eq!(phone.store.pending_changes()?, pending);
        if net.scope() != SCOPE {
            assert!(run(&mut phone, &mut net).is_err());
            net.scope = None;
        }
        phone = phone.restart()?;
        assert_eq!(phone.prepare()?.unwrap(), sent);
        run(&mut phone, &mut net)?;
        assert_eq!(net.relay.batches, [sent.bytes]);
        assert!(phone.store.pending_changes()?.is_empty());
    }
    Ok(())
}

#[test]
fn enrollment_publishes_restored_rows_and_tombstones_only_once() -> Result<()> {
    let dir = tempdir()?;
    let mut source = Store::open(dir.path())?;
    source.add_title(TodoView::Work, "Keep")?;
    let deleted = source.write(None, Some(&todo("Removed")))?;
    source.write(Some(deleted), None)?;
    let snapshot = source.portable_snapshot()?;
    let target = tempdir()?;
    let mut restored = Store::open(target.path())?;
    restored.restore_portable_snapshot(snapshot.clone())?;
    assert!(restored.pending_changes()?.is_empty());
    assert!(!crate::sync::enrolled(&restored.db)?);

    let key = SyncKey::generate()?;
    let mut mac = Device::open(target, key.clone())?;
    let mut phone = Device::open(tempdir()?, key)?;
    assert!(
        phone
            .store
            .restore_portable_snapshot(snapshot.clone())
            .is_err()
    );
    let receipt = restored.pending_changes()?[0].receipt;
    assert!(restored.acknowledge_changes(&[receipt]).is_err());
    let mut relay = Relay::default();
    mac.sync(&mut relay)?;
    mac = mac.restart()?;
    assert!(mac.store.pending_changes()?.is_empty());
    converge(&mut mac, &mut phone, &mut relay)?;
    assert_eq!(phone.store.portable_snapshot()?, snapshot);
    assert_eq!(relay.batches.len(), 1);
    Ok(())
}

#[test]
fn checkpoint_rejects_another_account_or_key_even_before_first_upload() -> Result<()> {
    let dir = tempdir()?;
    let key = SyncKey::generate()?;
    let open = |scope, key: &SyncKey| SyncEngine::with_key(Store::open(dir.path())?, scope, key);
    assert!(open(" ", &key).is_err());
    let mut engine = open(SCOPE, &key)?;
    engine.enroll_fixture()?;
    engine.store.add_title(TodoView::Personal, "Local")?;
    let original = engine.prepare()?.unwrap();
    drop(engine);
    assert!(open("other account", &key).is_err());
    assert!(open(SCOPE, &SyncKey::generate()?).is_err());
    assert_eq!(open(SCOPE, &key)?.prepare()?.unwrap(), original);
    Ok(())
}

#[test]
fn first_sync_reconciles_a_deletion_after_restore_in_either_order() -> Result<()> {
    for deletion_first in [true, false] {
        let a = tempdir()?;
        let b = tempdir()?;
        let mut source = Store::open(a.path())?;
        let (original, _) = source.add_title(TodoView::Personal, "Tickets")?;
        let mut restored = Store::open(b.path())?;
        restored.restore_portable_snapshot(source.portable_snapshot()?)?;
        let row = restored.load()?[0].key;
        restored.write(Some(row), None)?;

        let key = SyncKey::generate()?;
        let mut live = Device::open(a, key.clone())?;
        let mut deleted = Device::open(b, key)?;
        let mut relay = Relay::default();
        if deletion_first {
            converge(&mut deleted, &mut live, &mut relay)?;
        } else {
            converge(&mut live, &mut deleted, &mut relay)?;
        }
        let snapshot = live.store.portable_snapshot()?;
        assert_eq!(snapshot.deleted(), &[original.id]);
        assert_eq!(snapshot.todos().len(), 1);
        assert_eq!(snapshot.todos()[0].title, "Tickets (conflict copy)");
        assert_eq!(snapshot.outline()[0].id, snapshot.todos()[0].id);
    }
    Ok(())
}

#[test]
fn first_sync_rejects_another_history_even_with_the_same_pairing_key() -> Result<()> {
    let key = SyncKey::generate()?;
    let mut sender = Device::open(tempdir()?, key.clone())?;
    sender.store.add_title(TodoView::Personal, "Private")?;
    let mut net = Network::default();
    run(&mut sender, &mut net)?;

    for scope in ["other-account/history", "test-account/other-history"] {
        net.scope = Some(scope);
        let dir = tempdir()?;
        let mut receiver = SyncEngine::with_key(Store::open(dir.path())?, scope, &key)?;
        receiver.enroll_fixture()?;
        receiver.store.add_title(TodoView::Work, "Local")?;
        let before = receiver.store.portable_snapshot()?;
        let pending = receiver.store.pending_changes()?;
        let upload = receiver.prepare()?.unwrap();
        let err = block_on(receiver.sync(&mut net)).unwrap_err();
        assert_eq!(err.to_string(), "sync batch authentication failed");
        assert_eq!(receiver.cursor()?, 0);
        assert_eq!(receiver.store.portable_snapshot()?, before);
        assert_eq!(receiver.store.pending_changes()?, pending);
        assert_eq!(receiver.prepare()?.unwrap(), upload);
        assert_eq!(net.relay.batches.len(), 1);
    }
    Ok(())
}

#[test]
fn legacy_prefix_requires_confirmation_then_authenticates_the_whole_chain() -> Result<()> {
    let key = SyncKey::generate()?;
    let mut source = Device::open(tempdir()?, key.clone())?;
    source.store.add_title(TodoView::Personal, "Old data")?;
    let changes: Vec<_> = source
        .store
        .pending_changes()?
        .into_iter()
        .map(|p| p.change)
        .collect();
    let old = source.legacy_fixture(&changes)?;
    let dir = tempdir()?;
    let open = || SyncEngine::with_key(Store::open(dir.path())?, SCOPE, &key);
    let mut fresh = open()?;
    let mut net = Network::default();
    net.relay.append(0, &old)?;
    assert!(block_on(fresh.sync(&mut net)).is_err());
    assert_eq!(fresh.store.sync_pending()?, None);
    assert!(fresh.store.load()?.is_empty());
    assert_eq!(net.relay.batches.len(), 1);
    // Loss of the marker's reply needs no second marker on retry.
    net.on_append = Some(Interruption::LostReply);
    assert!(block_on(fresh.sync_with_legacy_import(&mut net)).is_err());
    assert_eq!(fresh.store.sync_pending()?, None);
    assert_eq!(net.relay.batches[1][0], 2);
    drop(fresh);
    let mut fresh = open()?;
    assert_eq!(block_on(fresh.sync(&mut net))?.cursor, 2);
    assert_eq!(fresh.store.load()?[0].todo.title, "Old data");
    let other = tempdir()?;
    net.scope = Some("different-account");
    let mut other = SyncEngine::with_key(Store::open(other.path())?, net.scope(), &key)?;
    assert!(block_on(other.sync_with_legacy_import(&mut net)).is_err());
    assert_eq!(other.store.sync_pending()?, None);
    assert_eq!(net.relay.batches.len(), 2);
    net.scope = None;
    let downgrade = fresh.legacy_fixture(&[])?;
    net.relay.append(2, &downgrade)?;
    assert!(block_on(fresh.sync_with_legacy_import(&mut net)).is_err());
    assert_eq!(fresh.cursor()?, 2);
    Ok(())
}

#[test]
fn old_outbox_preserves_newer_edits_whether_or_not_it_was_accepted() -> Result<()> {
    for accepted in [false, true] {
        let (mut phone, mut mac, mut relay) = Device::pair()?;
        let (id, _) = phone.store.add_title(TodoView::Personal, "Original")?;
        let changes: Vec<_> = phone
            .store
            .pending_changes()?
            .into_iter()
            .map(|p| p.change)
            .collect();
        phone.prepare()?;
        let old = phone.legacy_fixture(&changes)?;
        phone
            .store
            .db
            .execute("UPDATE sync_checkpoint SET batch=?1", [&old])?;
        if accepted {
            relay.append(0, &old)?;
        }
        phone.store.write(Some(id), Some(&todo("Newer")))?;
        phone = phone.restart()?;
        block_on(phone.sync_with_legacy_import(&mut relay))?;
        converge(&mut phone, &mut mac, &mut relay)?;
        assert_eq!(mac.store.load()?.len(), 1);
        assert_eq!(mac.store.load()?[0].todo.title, "Newer");
        assert!(
            relay
                .batches
                .iter()
                .skip(usize::from(accepted))
                .all(|b| b[0] == 2)
        );
    }
    Ok(())
}

#[test]
fn failed_first_native_pull_leaves_local_data_and_pairing_retryable() -> Result<()> {
    let cloud = crate::cloudkit::tests::Fake::new();
    let mut net = cloud.open()?;
    let key = SyncKey::generate()?;
    let a = tempdir()?;
    let b = tempdir()?;
    let mut source = SyncEngine::with_key(Store::open(a.path())?, net.scope(), &key)?;
    source.store.add_title(TodoView::Personal, "Remote")?;
    block_on(source.sync(&mut net))?;
    let mut local = Store::open(b.path())?;
    local.add_title(TodoView::Work, "Local")?;
    let draft = TodoDraft {
        title: "Not finished".into(),
        ..TodoDraft::default()
    };
    local.protect_draft(&List::default(), &draft)?;
    let before = local.portable_snapshot()?;
    let pending = local.pending_changes()?;
    let mut wrong = SyncEngine::with_key(local, net.scope(), &SyncKey::generate()?)?;
    assert!(block_on(wrong.sync_with_legacy_import(&mut net)).is_err());
    assert_eq!(wrong.store.sync_pending()?, None);
    assert_eq!(wrong.store.portable_snapshot()?, before);
    assert_eq!(wrong.store.pending_changes()?, pending);
    drop(wrong);
    let mut retry = SyncEngine::with_key(Store::open(b.path())?, net.scope(), &key)?;
    block_on(retry.sync(&mut net))?;
    assert_eq!(retry.store.sync_pending()?, Some(false));
    assert_eq!(retry.store.portable_snapshot()?.todos().len(), 2);
    assert_eq!(retry.store.load_drafts(TodoView::Personal)?, [draft]);
    Ok(())
}

#[test]
fn pairing_repair_requires_scoped_history_and_an_unstarted_store() -> Result<()> {
    let dir = tempdir()?;
    let old = SyncKey::generate()?;
    let correct = SyncKey::generate()?;
    let mut device = Device::open(dir, old.clone())?;
    device.store.add_title(TodoView::Personal, "Still local")?;
    let mut source = Device::open(tempdir()?, correct.clone())?;
    source.store.add_title(TodoView::Personal, "From Mac")?;
    let mut relay = Relay::default();
    let open = || Store::open(device.dir.path());
    let reject = |_: &str| -> Result<()> { panic!("saved unverified key") };
    assert!(
        block_on(SyncEngine::recover_pairing(
            open()?,
            &relay,
            &old,
            &correct,
            reject
        ))
        .is_err()
    );
    source.sync(&mut relay)?;
    assert!(
        block_on(SyncEngine::recover_pairing(
            open()?,
            &relay,
            &old,
            &SyncKey::generate()?,
            reject
        ))
        .is_err()
    );
    assert!(
        block_on(SyncEngine::recover_pairing(
            open()?,
            &relay,
            &old,
            &correct,
            |_| bail!("Keychain unavailable")
        ))
        .is_err()
    );
    let mut repaired = false;
    block_on(SyncEngine::recover_pairing(
        open()?,
        &relay,
        &old,
        &correct,
        |scope| {
            assert_eq!(scope, SCOPE);
            repaired = true;
            Ok(())
        },
    ))?;
    assert!(repaired);
    let mut worker = SyncEngine::with_key(open()?, SCOPE, &correct)?;
    block_on(worker.sync(&mut relay))?;
    assert_eq!(worker.store.load()?.len(), 2);
    assert!(
        block_on(SyncEngine::recover_pairing(
            open()?,
            &relay,
            &correct,
            &old,
            reject
        ))
        .is_err()
    );
    Ok(())
}

#[test]
fn caught_up_legacy_device_binds_once_even_without_local_edits() -> Result<()> {
    let (mut device, mut reader, mut relay) = Device::pair()?;
    let old = device.legacy_fixture(&[])?;
    relay.append(0, &old)?;
    device.store.db.execute(
        "UPDATE sync_checkpoint SET cursor=1,previous=?1",
        [&old[old.len() - 16..]],
    )?;
    block_on(device.sync_with_legacy_import(&mut relay))?;
    block_on(device.sync_with_legacy_import(&mut relay))?;
    assert_eq!(relay.batches.len(), 2);
    assert_eq!(relay.batches[1][0], 2);
    reader.sync(&mut relay)?;
    assert_eq!(reader.cursor()?, 2);
    Ok(())
}

#[test]
fn rejected_initial_install_does_not_enroll_or_consume_local_changes() -> Result<()> {
    let key = SyncKey::generate()?;
    let mut device = Device::open(tempdir()?, key.clone())?;
    device.store.add_title(TodoView::Personal, "Remote")?;
    let mut relay = Relay::default();
    device.sync(&mut relay)?;
    let dir = tempdir()?;
    let mut store = Store::open(dir.path())?;
    store.add_title(TodoView::Work, "Keep")?;
    let pending = store.pending_changes()?;
    store.db.execute_batch("CREATE TEMP TRIGGER fail_install BEFORE INSERT ON todos BEGIN SELECT RAISE(ABORT,'install failed'); END;")?;
    let mut worker = SyncEngine::with_key(store, SCOPE, &key)?;
    assert!(block_on(worker.sync(&mut relay)).is_err());
    assert_eq!(worker.store.sync_pending()?, None);
    assert_eq!(worker.store.pending_changes()?, pending);
    worker
        .store
        .db
        .execute_batch("DROP TRIGGER fail_install;")?;
    block_on(worker.sync(&mut relay))?;
    assert_eq!(worker.store.portable_snapshot()?.todos().len(), 2);
    Ok(())
}
