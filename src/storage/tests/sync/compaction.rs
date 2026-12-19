use super::*;
use crate::{
    cloudkit::tests::Fake,
    pairing::SyncKey,
    sync::{SyncEngine, Transport},
};
use pollster::block_on;

#[test]
fn compacted_history_reconciles_a_lost_reply_offline_edit_and_new_device() -> Result<()> {
    let fake = Fake::new();
    let mut cloud = fake.open()?;
    let key = SyncKey::generate()?;
    let scope = cloud.scope().to_owned();
    let open = |folder: &Path| SyncEngine::with_key(Store::open(folder)?, &scope, &key);
    let (a, b, c, d) = (tempdir()?, tempdir()?, tempdir()?, tempdir()?);
    let mut mac = open(a.path())?;
    let mut phone = open(b.path())?;
    let mut tablet = open(c.path())?;
    mac.store.add_title(TodoView::Personal, "Original")?;
    let (gone, _) = mac.store.add_title(TodoView::Work, "Delete later")?;
    block_on(mac.sync(&mut cloud))?;
    block_on(phone.sync(&mut cloud))?;
    block_on(tablet.sync(&mut cloud))?;
    let edit = |device: &mut SyncEngine, title: &str| -> Result<()> {
        let row = device.store.load()?[0].key;
        device.store.write(Some(row), Some(&todo(title)))?;
        Ok(())
    };
    edit(&mut phone, "Accepted but not acknowledged")?;
    fake.fault("lost-reply");
    assert!(block_on(phone.sync(&mut cloud)).is_err());
    drop(phone);
    fake.fault("");
    edit(&mut tablet, "Edited offline")?;
    tablet.prepare()?.unwrap();
    block_on(mac.sync(&mut cloud))?;
    mac.store.write_for(TodoView::Work, Some(gone), None)?;
    for i in 2..64 {
        edit(&mut mac, &format!("Version {i}"))?;
        block_on(mac.sync(&mut cloud))?;
    }
    assert_eq!(mac.cursor()?, 64);
    let original = block_on(cloud.fetch(0))?.batches;
    fake.fault("compact-race");
    assert!(block_on(mac.compact(&mut cloud)).is_err());
    fake.fault("");
    assert_eq!(block_on(cloud.fetch(0))?.batches, original);
    fake.fault("lost-reply");
    assert!(block_on(mac.compact(&mut cloud)).is_err());
    fake.fault("");
    let mut cloud = fake.open()?;
    block_on(mac.compact(&mut cloud))?;
    let root = block_on(cloud.fetch(0))?.batches;
    assert_eq!(root.len(), 1);
    assert_eq!(block_on(cloud.fetch(63))?.batches, root);
    assert!(!root[0].windows(7).any(|s| s == b"Version"));
    edit(&mut mac, "After compaction")?;
    block_on(mac.sync(&mut cloud))?;
    let mut phone = open(b.path())?;
    assert_eq!(block_on(phone.sync(&mut cloud))?.accepted, 0);
    assert_eq!(
        phone.store.portable_snapshot()?,
        mac.store.portable_snapshot()?
    );
    assert_eq!(phone.store.sync_pending()?, Some(false));
    assert_eq!(block_on(tablet.sync(&mut cloud))?.accepted, 1);
    block_on(mac.sync(&mut cloud))?;
    let mut wrong = SyncEngine::with_key(Store::open(d.path())?, &scope, &SyncKey::generate()?)?;
    assert!(block_on(wrong.sync(&mut cloud)).is_err());
    assert_eq!(wrong.store.sync_pending()?, None);
    drop(wrong);
    block_on(SyncEngine::recover_pairing(
        Store::open(d.path())?,
        &cloud,
        &SyncKey::generate()?,
        &key,
        |verified| {
            assert_eq!(verified, scope);
            Ok(())
        },
    ))?;
    let mut fresh = open(d.path())?;
    block_on(fresh.sync_with_legacy_import(&mut cloud))?;
    assert_eq!(
        fresh.store.portable_snapshot()?,
        mac.store.portable_snapshot()?
    );
    assert_eq!(fresh.store.portable_snapshot()?.deleted().len(), 1);
    assert_eq!(fresh.store.sync_counts()?, (0, 1));
    assert_eq!(
        fresh.store.load()?[1].todo.title,
        "Edited offline (conflict copy)"
    );
    Ok(())
}

#[test]
fn bounded_cleanup_resumes_and_a_second_snapshot_extends_the_chain() -> Result<()> {
    let fake = Fake::new();
    let mut cloud = fake.open()?;
    let key = SyncKey::generate()?;
    let dir = tempdir()?;
    let mut writer = SyncEngine::with_key(Store::open(dir.path())?, cloud.scope(), &key)?;
    // Empty authenticated markers keep this fixture small.
    writer.enroll_fixture()?;
    for _ in 0..132 {
        let batch = writer.seal_fixture(&[])?;
        block_on(cloud.append(writer.cursor()?, &batch))?;
        block_on(writer.pull(&cloud, None))?;
    }
    block_on(writer.compact(&mut cloud))?;
    assert_eq!(block_on(cloud.fetch(129))?.batches.len(), 3);
    let mut cloud = fake.open()?;
    block_on(writer.compact(&mut cloud))?;
    assert_eq!(
        block_on(cloud.fetch(129))?.batches,
        block_on(cloud.fetch(0))?.batches
    );
    for _ in 0..64 {
        let batch = writer.seal_fixture(&[])?;
        block_on(cloud.append(writer.cursor()?, &batch))?;
        block_on(writer.pull(&cloud, None))?;
    }
    block_on(writer.compact(&mut cloud))?;
    assert_eq!(
        block_on(cloud.fetch(195))?.batches,
        block_on(cloud.fetch(0))?.batches
    );
    let reader = tempdir()?;
    let mut fresh = SyncEngine::with_key(Store::open(reader.path())?, cloud.scope(), &key)?;
    assert_eq!(block_on(fresh.sync(&mut cloud))?.cursor, 196);
    Ok(())
}

#[test]
fn legacy_reader_uses_snapshot_during_partial_cleanup() -> Result<()> {
    let fake = Fake::new();
    let mut cloud = fake.open()?;
    let key = SyncKey::generate()?;
    let a = tempdir()?;
    let b = tempdir()?;
    let mut writer = SyncEngine::with_key(Store::open(a.path())?, cloud.scope(), &key)?;
    let mut reader = SyncEngine::with_key(Store::open(b.path())?, cloud.scope(), &key)?;
    writer.enroll_fixture()?;
    reader.enroll_fixture()?;
    for i in 0..132 {
        let bytes = writer.legacy_fixture(&[])?;
        block_on(cloud.append(i, &bytes))?;
        writer.store.db.execute(
            "UPDATE sync_checkpoint SET cursor=cursor+1, previous=?1",
            [&bytes[bytes.len() - 16..]],
        )?;
        if i == 129 {
            reader.store.db.execute(
                "UPDATE sync_checkpoint SET cursor=130, previous=?1",
                [&bytes[bytes.len() - 16..]],
            )?;
        }
    }
    block_on(writer.sync_with_legacy_import(&mut cloud))?;
    block_on(writer.compact(&mut cloud))?;
    assert_eq!(block_on(reader.sync(&mut cloud))?.cursor, 133);
    block_on(writer.compact(&mut cloud))?;
    assert_eq!(
        block_on(reader.sync_with_legacy_import(&mut cloud))?.cursor,
        133
    );
    Ok(())
}

#[test]
fn rejected_first_upload_can_be_repaired_without_losing_newer_edits() -> Result<()> {
    let fake = Fake::new();
    let mut cloud = fake.open()?;
    let right = SyncKey::generate()?;
    let wrong = SyncKey::generate()?;
    let a = tempdir()?;
    let b = tempdir()?;
    let mut writer = SyncEngine::with_key(Store::open(a.path())?, cloud.scope(), &right)?;
    let mut reader = SyncEngine::with_key(Store::open(b.path())?, cloud.scope(), &wrong)?;
    reader.store.add_title(TodoView::Personal, "Unsent")?;
    block_on(reader.pull(&cloud, None))?;
    let upload = reader.prepare()?.unwrap();
    writer.store.add_title(TodoView::Personal, "Mac")?;
    block_on(writer.sync(&mut cloud))?;
    let outcome = block_on(reader.append(&mut cloud, &upload))?;
    assert_eq!(outcome, crate::sync::AppendOutcome::Conflict);
    assert!(block_on(reader.pull(&cloud, Some((&upload, outcome)))).is_err());
    let row = reader.store.load()?[0].key;
    reader.store.write(Some(row), Some(&todo("Newer")))?;
    let queued = reader.store.pending_changes()?;
    assert!(
        block_on(SyncEngine::recover_pairing(
            Store::open(b.path())?,
            &cloud,
            &wrong,
            &SyncKey::generate()?,
            |_| panic!("wrong key saved")
        ))
        .is_err()
    );
    assert_eq!(reader.prepare()?.unwrap(), upload);
    block_on(SyncEngine::recover_pairing(
        reader.store,
        &cloud,
        &wrong,
        &right,
        |_| Ok(()),
    ))?;
    let mut repaired = SyncEngine::with_key(Store::open(b.path())?, cloud.scope(), &right)?;
    assert_eq!(repaired.store.pending_changes()?, queued);
    assert_eq!(block_on(repaired.sync(&mut cloud))?.accepted, 1);
    block_on(writer.sync(&mut cloud))?;
    assert_eq!(writer.store.load()?.len(), 2);
    assert!(writer.store.load()?.iter().any(|r| r.todo.title == "Newer"));
    Ok(())
}

#[test]
fn same_length_replacement_rejects_stale_writes_before_and_after_compaction() -> Result<()> {
    let old = Fake::new();
    let new = Fake::new();
    let mut left = old.open()?;
    let mut right = new.open()?;
    assert_eq!(left.scope(), right.scope());
    let key = SyncKey::generate()?;
    let (a, b, c) = (tempdir()?, tempdir()?, tempdir()?);
    let mut stale = SyncEngine::with_key(Store::open(a.path())?, left.scope(), &key)?;
    let mut current = SyncEngine::with_key(Store::open(b.path())?, right.scope(), &key)?;
    for (dev, cloud) in [(&mut stale, &mut left), (&mut current, &mut right)] {
        dev.enroll_fixture()?;
        for _ in 0..64 {
            let bytes = dev.seal_fixture(&[])?;
            block_on(cloud.append(dev.cursor()?, &bytes))?;
            block_on(dev.pull(cloud, None))?;
        }
    }
    stale.store.add_title(TodoView::Personal, "stale client")?;
    assert!(block_on(stale.sync_batched(&mut right)).is_err());
    let staged = stale.prepare()?.unwrap();
    block_on(current.compact(&mut right))?;
    assert!(block_on(stale.sync_batched(&mut right)).is_err());
    assert_eq!(stale.prepare()?.unwrap(), staged);
    assert_eq!(block_on(current.sync(&mut right))?.cursor, 64);
    let mut fresh = SyncEngine::with_key(Store::open(c.path())?, right.scope(), &key)?;
    assert_eq!(block_on(fresh.sync(&mut right))?.cursor, 64);
    assert_eq!(block_on(stale.sync(&mut left))?.accepted, 1);
    Ok(())
}

#[test]
fn a_snapshot_arriving_mid_pull_continues_the_verified_prefix() -> Result<()> {
    use crate::sync::{AppendOutcome, Page};
    struct Switch {
        scope: String,
        first: Page,
        root: Page,
    }
    impl Transport for Switch {
        fn scope(&self) -> &str {
            &self.scope
        }
        async fn fetch(&self, cursor: usize) -> Result<Page> {
            let p = if cursor == 0 { &self.first } else { &self.root };
            Ok(Page {
                head: p.head,
                batches: p.batches.clone(),
            })
        }
        async fn append(&mut self, _: usize, _: &[u8]) -> Result<AppendOutcome> {
            unreachable!()
        }
    }
    let fake = Fake::new();
    let mut cloud = fake.open()?;
    let key = SyncKey::generate()?;
    let (a, b) = (tempdir()?, tempdir()?);
    let mut writer = SyncEngine::with_key(Store::open(a.path())?, cloud.scope(), &key)?;
    writer.enroll_fixture()?;
    for _ in 0..63 {
        let bytes = writer.seal_fixture(&[])?;
        block_on(cloud.append(writer.cursor()?, &bytes))?;
        block_on(writer.pull(&cloud, None))?;
    }
    writer
        .store
        .add_title(TodoView::Personal, "Only in the snapshot")?;
    block_on(writer.sync(&mut cloud))?;
    let first = block_on(cloud.fetch(0))?;
    block_on(writer.compact(&mut cloud))?;
    let root = block_on(cloud.fetch(1))?;
    let mut reader = SyncEngine::with_key(Store::open(b.path())?, cloud.scope(), &key)?;
    assert_eq!(
        block_on(reader.sync(&mut Switch {
            scope: cloud.scope().into(),
            first,
            root
        }))?
        .cursor,
        64
    );
    assert_eq!(
        reader.store.portable_snapshot()?,
        writer.store.portable_snapshot()?
    );
    Ok(())
}

#[test]
fn pairing_repair_keeps_an_unconfirmed_or_accepted_first_upload() -> Result<()> {
    let fake = Fake::new();
    let mut cloud = fake.open()?;
    let original = SyncKey::generate()?;
    let candidate = SyncKey::generate()?;
    let dir = tempdir()?;
    let mut device = SyncEngine::with_key(Store::open(dir.path())?, cloud.scope(), &original)?;
    device.store.add_title(TodoView::Work, "Preserve me")?;
    block_on(device.pull(&cloud, None))?;
    let upload = device.prepare()?.unwrap();
    for accepted in [false, true] {
        if accepted {
            block_on(device.append(&mut cloud, &upload))?;
        }
        assert!(
            block_on(SyncEngine::recover_pairing(
                Store::open(dir.path())?,
                &cloud,
                &original,
                &candidate,
                |_| panic!("unexpected key save")
            ))
            .is_err()
        );
        assert_eq!(device.prepare()?.unwrap(), upload);
    }
    assert_eq!(block_on(device.sync(&mut cloud))?.cursor, 1);
    assert_eq!(device.store.sync_pending()?, Some(false));
    Ok(())
}

#[test]
fn replacement_after_final_page_cannot_be_overwritten_by_compaction() -> Result<()> {
    let key = SyncKey::generate()?;
    let (fa, fb) = (Fake::new(), Fake::new());
    let (mut a, mut b) = (fa.open()?, fb.open()?);
    let (d, e, f) = (tempdir()?, tempdir()?, tempdir()?);
    let mut left = SyncEngine::with_key(Store::open(d.path())?, a.scope(), &key)?;
    let mut right = SyncEngine::with_key(Store::open(e.path())?, b.scope(), &key)?;
    left.enroll_fixture()?;
    let first = left.seal_fixture(&[])?;
    for (engine, cloud, title) in [(&mut left, &mut a, "A"), (&mut right, &mut b, "B")] {
        block_on(cloud.append(0, &first))?;
        block_on(engine.pull(cloud, None))?;
        for _ in 1..63 {
            let bytes = engine.seal_fixture(&[])?;
            block_on(cloud.append(engine.cursor()?, &bytes))?;
            block_on(engine.pull(cloud, None))?;
        }
        engine.store.add_title(TodoView::Personal, title)?;
        block_on(engine.sync(cloud))?;
    }
    assert!(block_on(left.sync_with_legacy_import(&mut b)).is_err());
    assert!(block_on(left.sync_batched(&mut b)).is_err());
    fa.swap_after_read(&fb);
    assert!(block_on(left.compact(&mut a)).is_err());
    assert_eq!(
        block_on(a.fetch(63))?.batches,
        block_on(b.fetch(63))?.batches
    );
    block_on(right.compact(&mut a))?;
    assert!(block_on(left.sync_with_legacy_import(&mut a)).is_err());
    assert!(block_on(left.sync_batched(&mut a)).is_err());
    assert_eq!(block_on(right.sync_with_legacy_import(&mut a))?.cursor, 64);
    let mut fresh = SyncEngine::with_key(Store::open(f.path())?, a.scope(), &key)?;
    block_on(fresh.sync(&mut a))?;
    assert_eq!(
        fresh.store.portable_snapshot()?,
        right.store.portable_snapshot()?
    );
    assert_eq!(fresh.store.load()?[0].todo.title, "B");
    Ok(())
}

#[test]
fn verified_repair_resumes_after_keychain_save_and_database_failure() -> Result<()> {
    let fake = Fake::new();
    let mut cloud = fake.open()?;
    let right = SyncKey::generate()?;
    let wrong = SyncKey::generate()?;
    let a = tempdir()?;
    let b = tempdir()?;
    let mut writer = SyncEngine::with_key(Store::open(a.path())?, cloud.scope(), &right)?;
    let mut reader = SyncEngine::with_key(Store::open(b.path())?, cloud.scope(), &wrong)?;
    reader.enroll_fixture()?;
    reader.store.add_title(TodoView::Work, "Keep local edits")?;
    reader.prepare()?.unwrap();
    let queued = reader.store.pending_changes()?;
    writer.store.add_title(TodoView::Personal, "Mac")?;
    block_on(writer.sync(&mut cloud))?;
    reader.store.db.execute_batch(
        "CREATE TRIGGER fail BEFORE UPDATE OF scope ON sync_checkpoint
         BEGIN SELECT RAISE(ABORT,'disk fault'); END;",
    )?;
    let mut saved = false;
    assert!(
        block_on(SyncEngine::recover_pairing(
            reader.store,
            &cloud,
            &wrong,
            &right,
            |_| {
                saved = true;
                Ok(())
            }
        ))
        .is_err()
    );
    assert!(saved);
    let store = Store::open(b.path())?;
    store.db.execute_batch("DROP TRIGGER fail")?;
    assert!(
        SyncEngine::with_key(Store::open(b.path())?, cloud.scope(), &SyncKey::generate()?).is_err()
    );
    let mut resumed = SyncEngine::with_key(store, cloud.scope(), &right)?;
    assert_eq!(resumed.store.pending_changes()?, queued);
    assert_eq!(block_on(resumed.sync(&mut cloud))?.accepted, 1);
    drop(resumed);
    let mut again = SyncEngine::with_key(Store::open(b.path())?, cloud.scope(), &right)?;
    assert_eq!(block_on(again.sync(&mut cloud))?.accepted, 0);
    assert_eq!(again.store.portable_snapshot()?.todos().len(), 2);
    Ok(())
}

#[test]
fn legacy_marker_can_be_confirmed_after_concurrent_compaction() -> Result<()> {
    use crate::sync::{AppendOutcome, Page};
    struct AutoCompact {
        cloud: crate::cloudkit::CloudKitTransport,
        key: SyncKey,
    }
    impl Transport for AutoCompact {
        fn scope(&self) -> &str {
            self.cloud.scope()
        }
        async fn fetch(&self, cursor: usize) -> Result<Page> {
            self.cloud.fetch(cursor).await
        }
        async fn append(&mut self, cursor: usize, b: &[u8]) -> Result<AppendOutcome> {
            let outcome = self.cloud.append(cursor, b).await?;
            let dir = tempdir()?;
            let mut other =
                SyncEngine::with_key(Store::open(dir.path())?, self.cloud.scope(), &self.key)?;
            other.sync(&mut self.cloud).await?;
            other.compact(&mut self.cloud).await?;
            Ok(outcome)
        }
    }
    let fake = Fake::new();
    let key = SyncKey::generate()?;
    let mut cloud = fake.open()?;
    let dir = tempdir()?;
    let mut dev = SyncEngine::with_key(Store::open(dir.path())?, cloud.scope(), &key)?;
    dev.enroll_fixture()?;
    for i in 0..63 {
        let bytes = dev.legacy_fixture(&[])?;
        block_on(cloud.append(i, &bytes))?;
        dev.store.db.execute(
            "UPDATE sync_checkpoint SET cursor=cursor+1, previous=?1",
            [&bytes[bytes.len() - 16..]],
        )?;
    }
    let mut transport = AutoCompact { cloud, key };
    assert_eq!(
        block_on(dev.sync_with_legacy_import(&mut transport))?.cursor,
        64
    );
    assert_eq!(
        block_on(dev.sync_with_legacy_import(&mut transport))?.cursor,
        64
    );
    Ok(())
}
