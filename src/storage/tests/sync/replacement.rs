use super::*;
use crate::{
    pairing::{self, DisposableKeychain, PairingOutcome, SavedPairing, SyncKey},
    sync::{AppendOutcome, SyncEngine, Transport},
};
use pollster::block_on;

// Exercise the same recovery with an empty disposable live history or the
// native test transport. Never look up or save an app Keychain item.
impl SyncEngine {
    pub(crate) fn test_replacement_device(cloud: &mut impl Transport) -> Result<()> {
        let keys = DisposableKeychain::new();
        replacement(
            cloud,
            |name| keys.read(name),
            |name, key| keys.store(name, key),
        )
    }
}

#[test]
#[ignore = "uses a disposable item in the local Apple Keychain"]
fn replacement_device_with_real_keychain() -> Result<()> {
    let fake = crate::cloudkit::tests::Fake::new();
    SyncEngine::test_replacement_device(&mut fake.open()?)
}

#[test]
fn replacement_device_retries_invitations_and_resumes_accepted_upload() -> Result<()> {
    let keys = std::cell::RefCell::new(HashMap::<String, SyncKey>::new());
    let fake = crate::cloudkit::tests::Fake::new();
    replacement(
        &mut fake.open()?,
        |name| Ok(keys.borrow().get(name).cloned()),
        |name, key| {
            assert!(
                keys.borrow_mut()
                    .insert(name.to_string(), key.clone())
                    .is_none()
            );
            Ok(())
        },
    )
}

fn replacement(
    cloud: &mut impl Transport,
    read: impl Fn(&str) -> Result<Option<SyncKey>>,
    save: impl FnOnce(&str, &SyncKey) -> Result<()>,
) -> Result<()> {
    ensure!(
        block_on(cloud.fetch(0))?.head == 0,
        "test requires an empty history"
    );
    let scope = cloud.scope().to_owned();
    let (a, b, c) = (tempdir()?, tempdir()?, tempdir()?);
    let key = SyncKey::generate()?;
    let mut mac = SyncEngine::with_key(Store::open(a.path())?, &scope, &key)?;
    let mut phone = SyncEngine::with_key(Store::open(b.path())?, &scope, &key)?;
    mac.store.add_title(TodoView::Personal, "From Mac")?;
    let removed = mac.store.write(None, Some(&todo("Delete")))?;
    mac.store.write(Some(removed), None)?;
    block_on(mac.sync(cloud))?;
    block_on(phone.sync(cloud))?;
    let (row, _) = phone.store.add_title(TodoView::Personal, "Accepted")?;
    let staged = phone.prepare()?.unwrap();
    assert_eq!(
        block_on(phone.append(cloud, &staged))?,
        AppendOutcome::Accepted
    );
    // No acknowledgement before the backup. A newer local revision must
    // survive both the key restore and reconciliation of the lost reply.
    phone.store.write(Some(row), Some(&todo("Offline edit")))?;
    let draft = TodoDraft {
        title: "Private draft".into(),
        ..TodoDraft::default()
    };
    phone.store.protect_draft(&List::default(), &draft)?;
    let pending = phone.store.pending_changes()?;
    let snapshot = phone.store.portable_snapshot()?;
    let baseline = phone.baseline()?;
    drop(phone);
    std::fs::copy(
        b.path().join("todos.sqlite3"),
        c.path().join("todos.sqlite3"),
    )?;
    let open = || Store::open(c.path());
    assert!(SavedPairing::read(&open()?, &read)?.is_none());
    let wrong = pairing::wrap(&SyncKey::generate()?, 1000)?;
    // Even a stale sheet requesting an initial offline save must be
    // rejected before the invitation can reach the default Keychain.
    let blocked = pairing::accept_for_store(open()?, &wrong.qr, &wrong.code, false).unwrap_err();
    assert!(blocked.to_string().contains("Verify"));
    let wrong = pairing::unwrap_invitation(&wrong.qr, &wrong.code, 1001)?;
    let reject = |_: &str, _: &SyncKey| -> Result<()> { panic!("saved wrong key") };
    assert!(block_on(pairing::recover_with(open()?, cloud, &wrong, &read, reject)).is_err());
    assert!(SavedPairing::read(&open()?, &read)?.is_none());
    let invitation = pairing::wrap(&key, 1000)?;
    let correct = pairing::unwrap_invitation(&invitation.qr, &invitation.code, 1001)?;
    assert!(
        block_on(pairing::recover_with(
            open()?,
            cloud,
            &correct,
            &read,
            |_, _| { bail!("Keychain unavailable") }
        ))
        .is_err()
    );
    assert_eq!(
        block_on(pairing::recover_with(open()?, cloud, &correct, &read, save))?,
        PairingOutcome::Complete
    );
    let store = open()?;
    let loaded = SavedPairing::read(&store, &read)?.context("missing restored key")?;
    assert!(matches!(loaded, SavedPairing::Restored(_)));
    let mut restored = SyncEngine::with_key(store, &scope, &loaded.for_history(&scope)?)?;
    assert_eq!(restored.cursor()?, 1);
    assert_eq!(restored.baseline()?, baseline);
    assert_eq!(restored.prepare()?.unwrap(), staged);
    assert_eq!(restored.store.pending_changes()?, pending);
    assert_eq!(restored.store.portable_snapshot()?, snapshot);
    assert_eq!(block_on(restored.sync(cloud))?.accepted, 1);
    assert_eq!(block_on(mac.sync(cloud))?.cursor, 3);
    assert_eq!(mac.store.portable_snapshot()?, snapshot);
    assert_eq!(snapshot.deleted(), &[removed.id]);
    assert_eq!(restored.store.sync_pending()?, Some(false));
    assert_eq!(mac.store.sync_pending()?, Some(false));
    assert_eq!(restored.store.load_drafts(TodoView::Personal)?, [draft]);
    assert!(mac.store.load_drafts(TodoView::Personal)?.is_empty());
    Ok(())
}

#[test]
fn replacement_device_preserves_stale_keys_and_refuses_a_recreated_history() -> Result<()> {
    let dir = tempdir()?;
    let open = || Store::open(dir.path());
    let original = SyncKey::generate()?;
    let stale = SyncKey::generate()?;
    let (a, b) = (
        crate::cloudkit::tests::Fake::new(),
        crate::cloudkit::tests::Fake::new(),
    );
    let (mut cloud, mut other) = (a.open()?, b.open()?);
    assert_eq!(cloud.scope(), other.scope());
    let mut device = SyncEngine::with_key(open()?, cloud.scope(), &original)?;
    device.store.add_title(TodoView::Personal, "Original")?;
    block_on(device.sync(&mut cloud))?;
    let other_dir = tempdir()?;
    let mut writer =
        SyncEngine::with_key(Store::open(other_dir.path())?, other.scope(), &original)?;
    writer.store.add_title(TodoView::Personal, "Unrelated")?;
    block_on(writer.sync(&mut other))?;
    let stale_keys = |_: &str| Ok(Some(stale.clone()));
    let reject = |_: &str, _: &SyncKey| -> Result<()> { panic!("saved unverified key") };
    // Same account and key, different accepted chain at the same cursor.
    assert!(
        block_on(pairing::recover_with(
            open()?,
            &other,
            &original,
            stale_keys,
            reject
        ))
        .is_err()
    );
    // The Mac has compacted past the restored cursor. The snapshot must
    // still prove membership of the checkpoint saved before the restore.
    let mac_dir = tempdir()?;
    let mut mac = SyncEngine::with_key(Store::open(mac_dir.path())?, cloud.scope(), &original)?;
    block_on(mac.sync(&mut cloud))?;
    for _ in 1..64 {
        let bytes = mac.seal_fixture(&[])?;
        block_on(cloud.append(mac.cursor()?, &bytes))?;
        block_on(mac.pull(&cloud, None))?;
    }
    block_on(mac.compact(&mut cloud))?;
    assert!(
        block_on(pairing::recover_with(
            open()?,
            &cloud,
            &stale,
            stale_keys,
            reject
        ))
        .is_err()
    );
    // Simulate an older version that already saved the wrong invitation.
    // Existing primary and first-sync recovery slots cannot be overwritten.
    let mut saved = None;
    block_on(pairing::recover_with(
        open()?,
        &cloud,
        &original,
        stale_keys,
        |name, key| {
            assert!(name.contains(".restore."));
            saved = Some((name.to_owned(), key.clone()));
            Ok(())
        },
    ))?;
    let (name, value) = saved.unwrap();
    let loaded = SavedPairing::read(&open()?, |service| {
        Ok(Some(if service == name {
            value.clone()
        } else {
            stale.clone()
        }))
    })?
    .unwrap();
    assert!(matches!(loaded, SavedPairing::Restored(_)));
    let key = loaded.for_history(cloud.scope())?;
    assert!(SyncEngine::with_key(open()?, "another account", &key).is_err());
    let mut resumed = SyncEngine::with_key(open()?, cloud.scope(), &key)?;
    assert_eq!(block_on(resumed.sync(&mut cloud))?.cursor, 64);
    assert_eq!(resumed.store.load()?[0].todo.title, "Original");
    Ok(())
}

impl SyncEngine {
    pub(crate) fn test_restored_first_upload(cloud: &mut impl Transport) -> Result<()> {
        let keys = DisposableKeychain::new();
        restored_first_upload(
            cloud,
            SyncKey::generate()?,
            false,
            |name| keys.read(name),
            |name, key| keys.store(name, key),
        )
    }
}

#[test]
#[ignore = "uses disposable items in the local Apple Keychain"]
fn restored_first_upload_with_real_keychain() -> Result<()> {
    let fake = crate::cloudkit::tests::Fake::new();
    SyncEngine::test_restored_first_upload(&mut fake.open()?)
}

#[test]
fn restored_first_upload_recovers_the_winner_across_keychain_and_sqlite_failures() -> Result<()> {
    for source in ["no primary", "stale primary and repair", "prior repair"] {
        let fake = crate::cloudkit::tests::Fake::new();
        let a = SyncKey::generate()?;
        let (old_primary, old_repair) = (SyncKey::generate()?, SyncKey::generate()?);
        // Model write-once Keychain services. All reads and writes go
        // through the production service selection and resolution logic.
        let restored = std::cell::RefCell::new(HashMap::<String, SyncKey>::new());
        let read = |name: &str| -> Result<Option<SyncKey>> {
            if name.contains(".restore.") {
                return Ok(restored.borrow().get(name).cloned());
            }
            if source == "no primary" {
                return Ok(None);
            }
            Ok(Some(if name.contains(".repair.") {
                if source == "prior repair" {
                    a.clone()
                } else {
                    old_repair.clone()
                }
            } else {
                old_primary.clone()
            }))
        };
        let save = |name: &str, key: &SyncKey| -> Result<()> {
            assert!(name.contains(".restore."));
            assert!(
                restored
                    .borrow_mut()
                    .insert(name.to_string(), key.clone())
                    .is_none()
            );
            Ok(())
        };
        restored_first_upload(
            &mut fake.open()?,
            a.clone(),
            source == "prior repair",
            read,
            save,
        )?;
    }
    Ok(())
}

fn restored_first_upload(
    cloud: &mut impl Transport,
    a: SyncKey,
    prior_repair: bool,
    read: impl Fn(&str) -> Result<Option<SyncKey>>,
    save: impl Fn(&str, &SyncKey) -> Result<()>,
) -> Result<()> {
    ensure!(
        block_on(cloud.fetch(0))?.head == 0,
        "test requires an empty history"
    );
    let b = SyncKey::generate()?;
    let scope = cloud.scope().to_owned();
    let (backup, dir, other) = (tempdir()?, tempdir()?, tempdir()?);
    let mut phone = SyncEngine::with_key(Store::open(backup.path())?, &scope, &a)?;
    let (row, _) = phone.store.add_title(TodoView::Personal, "First upload")?;
    block_on(phone.pull(cloud, None))?;
    let staged = phone.prepare()?.unwrap();
    phone
        .store
        .write(Some(row), Some(&todo("Newer offline edit")))?;
    let pending = phone.store.pending_changes()?;
    drop(phone);
    std::fs::copy(
        backup.path().join("todos.sqlite3"),
        dir.path().join("todos.sqlite3"),
    )?;
    let open = || Store::open(dir.path());
    let load = || {
        SavedPairing::read(&open()?, &read)?
            .context("pairing disappeared")?
            .resolve(&scope, &read)
    };
    let reject = |_: &str, _: &SyncKey| -> Result<()> {
        panic!("saved a key without verifying both the staged upload and a different winner")
    };
    if prior_repair {
        // Even with the original key, an empty history cannot rule out
        // an unacknowledged first upload.
        assert_eq!(load()?.checkpoint_scope(&scope), a.checkpoint_scope(&scope));
        assert!(block_on(pairing::recover_with(open()?, cloud, &b, &read, reject)).is_err());
    }
    let mut mac = SyncEngine::with_key(Store::open(other.path())?, &scope, &b)?;
    mac.store
        .add_title(TodoView::Personal, "Mac wins slot zero")?;
    block_on(mac.sync(cloud))?;
    if !prior_repair {
        // The Mac won before the restored phone scanned either invitation.
        // The winning key cannot authenticate the phone's staged upload.
        assert!(block_on(pairing::recover_with(open()?, cloud, &b, &read, reject)).is_err());
        assert_eq!(
            block_on(pairing::recover_with(open()?, cloud, &a, &read, &save))?,
            PairingOutcome::NeedsWinningMac
        );
        assert_eq!(load()?.checkpoint_scope(&scope), a.checkpoint_scope(&scope));
    }

    // Crash before the Keychain save. The prepared target is absent
    // and the old key must still resolve to the original outbox.
    assert!(
        block_on(pairing::recover_with(open()?, cloud, &b, &read, |_, _| {
            bail!("Keychain unavailable")
        }))
        .is_err()
    );
    assert_eq!(
        open()?.prepared_pairing_scope()?,
        Some(b.checkpoint_scope(&scope))
    );
    assert_eq!(
        SyncEngine::with_key(open()?, &scope, &load()?)?
            .prepare()?
            .unwrap(),
        staged
    );

    // Crash after the Keychain save. The prepared B item now takes
    // precedence over restored A and any stale primary or repair.
    open()?.db.execute_batch(
        "CREATE TRIGGER interrupt BEFORE UPDATE OF scope ON sync_checkpoint
         BEGIN SELECT RAISE(ABORT,'disk fault'); END;",
    )?;
    let fault = block_on(pairing::recover_with(open()?, cloud, &b, &read, &save)).unwrap_err();
    assert!(fault.to_string().contains("disk fault"));
    open()?.db.execute_batch("DROP TRIGGER interrupt")?;
    let target = load()?;
    assert_eq!(target.checkpoint_scope(&scope), b.checkpoint_scope(&scope));
    assert!(SyncEngine::with_key(open()?, "other account", &target).is_err());
    assert_eq!(
        open()?.checkpoint_scope()?,
        Some(a.checkpoint_scope(&scope))
    );
    assert_eq!(
        SyncEngine::with_key(open()?, &scope, &a)?
            .prepare()?
            .unwrap(),
        staged
    );
    drop(SyncEngine::with_key(open()?, &scope, &target)?);
    assert!(open()?.prepared_pairing_scope()?.is_none());
    assert_eq!(
        open()?.checkpoint_scope()?,
        Some(b.checkpoint_scope(&scope))
    );

    // A second restart uses only the completed checkpoint.
    let mut resumed = SyncEngine::with_key(open()?, &scope, &load()?)?;
    assert_eq!(resumed.store.pending_changes()?, pending);
    assert_eq!(block_on(resumed.sync(cloud))?.accepted, 1);
    assert_eq!(block_on(mac.sync(cloud))?.cursor, 2);
    assert_eq!(
        mac.store.portable_snapshot()?,
        resumed.store.portable_snapshot()?
    );
    assert!(
        mac.store
            .load()?
            .iter()
            .any(|r| r.todo.title == "Newer offline edit")
    );
    assert_eq!(resumed.store.sync_pending()?, Some(false));
    assert_eq!(mac.store.sync_pending()?, Some(false));
    Ok(())
}

#[test]
fn provisional_store_cannot_chain_a_second_correction() -> Result<()> {
    let dir = tempdir()?;
    let primary = SyncKey::generate()?;
    let first = SyncKey::generate()?;
    let existing = std::cell::OnceCell::<(String, SyncKey)>::new();
    let read = |name: &str| -> Result<Option<SyncKey>> {
        if let Some((service, key)) = existing.get()
            && name == service
        {
            return Ok(Some(key.clone()));
        }
        Ok(Some(primary.clone()))
    };
    for key in [&first, &SyncKey::generate()?] {
        let fake = crate::cloudkit::tests::Fake::new();
        let mut cloud = fake.open()?;
        let other = tempdir()?;
        let mut mac = SyncEngine::with_key(Store::open(other.path())?, cloud.scope(), key)?;
        mac.store.add_title(TodoView::Personal, "Mac")?;
        block_on(mac.sync(&mut cloud))?;
        let occupied = existing.get().is_some();
        let result = block_on(pairing::recover_with(
            Store::open(dir.path())?,
            &cloud,
            key,
            read,
            |name, value| {
                if let Some((service, _)) = existing.get() {
                    assert_eq!(name, service, "attempted a second correction service");
                    bail!("occupied Keychain item");
                }
                assert!(name.contains(".repair."));
                assert!(existing.set((name.to_owned(), value.clone())).is_ok());
                Ok(())
            },
        ));
        if occupied {
            assert_eq!(result.unwrap_err().to_string(), "occupied Keychain item");
        } else {
            result?;
        }
        let store = Store::open(dir.path())?;
        assert!(store.checkpoint_scope()?.is_none());
        let loaded = SavedPairing::read(&store, read)?
            .unwrap()
            .resolve(cloud.scope(), read)?;
        assert_eq!(
            loaded.checkpoint_scope(cloud.scope()),
            first.checkpoint_scope(cloud.scope())
        );
    }
    Ok(())
}

#[test]
fn restored_zero_cursor_checks_empty_matching_and_compacted_histories() -> Result<()> {
    let dir = tempdir()?;
    let open = || Store::open(dir.path());
    let fake = crate::cloudkit::tests::Fake::new();
    let mut cloud = fake.open()?;
    let local = SyncKey::generate()?;
    SyncEngine::with_key(open()?, cloud.scope(), &local)?.enroll_fixture()?;
    let verify = |cloud: &crate::cloudkit::CloudKitTransport| {
        block_on(pairing::recover_with(
            open()?,
            cloud,
            &local,
            |_| Ok(None),
            |_, _| Ok(()),
        ))
    };
    assert_eq!(verify(&cloud)?, PairingOutcome::Complete);
    for (key, expected) in [
        (&local, PairingOutcome::Complete),
        (&SyncKey::generate()?, PairingOutcome::NeedsWinningMac),
    ] {
        let fake = crate::cloudkit::tests::Fake::new();
        cloud = fake.open()?;
        let mac = tempdir()?;
        let mut writer = SyncEngine::with_key(Store::open(mac.path())?, cloud.scope(), key)?;
        writer.store.add_title(TodoView::Personal, "First upload")?;
        block_on(writer.sync(&mut cloud))?;
        fake.fault("bad-head");
        assert!(verify(&cloud).is_err());
        fake.fault("");
        assert_eq!(verify(&cloud)?, expected);
        for _ in 1..64 {
            let bytes = writer.seal_fixture(&[])?;
            block_on(cloud.append(writer.cursor()?, &bytes))?;
            block_on(writer.pull(&cloud, None))?;
        }
        block_on(writer.compact(&mut cloud))?;
        assert_eq!(verify(&cloud)?, expected);
        assert_eq!(
            SyncEngine::with_key(open()?, cloud.scope(), &local)?.cursor()?,
            0
        );
        if expected == PairingOutcome::NeedsWinningMac {
            let outcome = block_on(pairing::recover_with(
                open()?,
                &cloud,
                key,
                |_| Ok(Some(local.clone())),
                |_, _| Ok(()),
            ))?;
            assert_eq!(outcome, PairingOutcome::Complete);
            assert_eq!(
                open()?.checkpoint_scope()?,
                Some(key.checkpoint_scope(cloud.scope()))
            );
        }
    }
    Ok(())
}
