//! Development-only companion to the iOS delivery test. Running this through
//! packaging/delivery.py signs a separate test executable, never the main app.
use super::*;
use crate::{
    cloudkit::{automatic, development},
    model::TodoView,
    pairing::SyncKey,
    storage::data_dir,
};
use pollster::block_on;
use std::{env, fs, path::Path, thread};
use uuid::Uuid;

#[test]
#[ignore = "requires a signed Development bundle and a disposable private zone"]
fn exchange() -> Result<()> {
    let run = Uuid::parse_str(&env::var("TODOS_EXCHANGE_ID")?)?;
    let zone = format!("TodosDelivery-{}", run.to_string().to_uppercase());
    let config = settings().context("missing CloudKit configuration")?;
    ensure!(matches!(config.environment, Environment::Development));
    ensure!(delivery_zone().as_deref() == Some(zone.as_str()));
    check_local_sync()?;
    let folder = data_dir()?;
    ensure!(folder.ends_with(&zone) && !folder.is_symlink());
    let command = env::var("TODOS_DELIVERY_COMMAND")?;
    let marker = folder.join("fixture-id");
    match command.as_str() {
        "enroll" => {
            enroll(&folder, run, || {
                development::delivery_enrollment(run, &folder)
            })?;
            println!("DELIVERY_ENROLLED zone={zone}");
        }
        "write" => {
            // Only queue the edit. The running Mac app must upload it by itself.
            let mut store = Store::local()?;
            ensure!(store.automatic_pending()? == Some(false));
            let snapshot = store.portable_snapshot()?;
            ensure!(snapshot.todos().is_empty() && snapshot.deleted().is_empty());
            let title = format!("Sync check {}", run.to_string()[..8].to_uppercase());
            let (key, _) = store.add_title(TodoView::Personal, &title)?;
            fs::write(marker, key.id.to_string())?;
            println!("DELIVERY_QUEUED zone={zone}");
        }
        "check" => {
            // No network access. The GUI must have received this exact deletion.
            let id = Uuid::parse_str(&fs::read_to_string(marker)?)?;
            let store = Store::local()?;
            let snapshot = store.portable_snapshot()?;
            ensure!(snapshot.todos().is_empty() && snapshot.deleted() == [id]);
            ensure!(store.sync_pending()? == Some(false));
            println!("DELIVERY_CONVERGED zone={zone}");
        }
        "cleanup" => {
            ensure!(folder.is_dir(), "No local exchange for this UUID.");
            let cloud = development::delivery_cleanup(run)?;
            cleanup(&folder, run, cloud.scope(), || {
                development::delete(&cloud, run)
            })?;
            println!("DELIVERY_CLEANED zone={zone}");
        }
        _ => anyhow::bail!("Unknown delivery command"),
    }
    Ok(())
}

fn checkpoint(folder: &Path) -> Result<Option<[u8; 32]>> {
    let path = folder.join("todos.sqlite3");
    ensure!(!path.is_symlink(), "Invalid exchange database.");
    if path.try_exists()? {
        return Store::open(folder)?.checkpoint_scope();
    }
    Ok(None)
}

fn enroll(
    folder: &Path,
    run: Uuid,
    connect: impl FnOnce() -> Result<CloudKitTransport>,
) -> Result<()> {
    // A previous attempt may have reserved or created the zone but failed
    // during the initial pull. Never reuse a completed exchange.
    if folder.try_exists()? {
        ensure!(
            folder.join(development::OWNER).is_file() && checkpoint(folder)?.is_none(),
            "Use a fresh exchange UUID."
        );
    }
    let mut cloud = connect()?;
    let key = SyncKey::delivery_fixture(run);
    ensure!(
        fs::read(folder.join(development::OWNER))? == key.checkpoint_scope(cloud.scope()),
        "Exchange owner mismatch."
    );
    let mut engine = SyncEngine::with_key(Store::open(folder)?, cloud.scope(), &key)?;
    let report = block_on(engine.sync(&mut cloud))?;
    ensure!(report.cursor == 0, "Expected an empty development zone.");
    Ok(())
}

fn cleanup(
    folder: &Path,
    run: Uuid,
    scope: &str,
    delete_zone: impl FnOnce() -> Result<()>,
) -> Result<()> {
    // The UUID alone does not identify a private zone across accounts. Bind
    // this fresh connection to the exact history enrolled by the Mac.
    let owner = folder.join(development::OWNER);
    let expected = SyncKey::delivery_fixture(run).checkpoint_scope(scope);
    let reserved = owner.try_exists()?;
    if reserved {
        ensure!(
            !owner.is_symlink() && fs::read(&owner)? == expected,
            "Exchange owner mismatch."
        );
    }
    // A reservation authorizes cleanup before the first pull commits. Never
    // let it override a mismatched checkpoint, even on an interrupted retry.
    let enrolled = checkpoint(folder)?;
    ensure!(
        enrolled == Some(expected) || (enrolled.is_none() && reserved),
        "Exchange checkpoint mismatch. Check the UUID, iCloud account and container."
    );
    delete_zone()?;
    // Keep the checkpoint available for retries until CloudKit confirms deletion.
    for name in [
        "fixture-id",
        "todos.sqlite3-wal",
        "todos.sqlite3-shm",
        "todos.sqlite3",
        development::OWNER,
    ] {
        let path = folder.join(name);
        if path.exists() {
            fs::remove_file(path)?;
        }
    }
    fs::remove_dir(folder)?;
    Ok(())
}

#[test]
fn only_enrollment_can_create_a_delivery_zone() -> Result<()> {
    let run = Uuid::new_v4();
    let root = tempfile::tempdir()?;
    let folder = root.path().join("exchange");
    let fake = crate::cloudkit::tests::Fake::new();
    let join = || development::fake_delivery(&fake, run, None);
    ensure!(join().is_err() && join().is_err());
    let start = || development::fake_delivery(&fake, run, Some(&folder));
    enroll(&folder, run, start)?;
    let participant = join()?;
    ensure!(block_on(participant.fetch(0))?.head == 0);
    ensure!(enroll(&folder, run, start).is_err());
    let other = root.path().join("different-mac");
    ensure!(development::fake_delivery(&fake, run, Some(&other)).is_err());
    ensure!(!other.exists());
    Ok(())
}

#[test]
fn interrupted_enrollment_can_retry_or_clean_up_only_on_the_original_account() -> Result<()> {
    for (before_store, retry) in [(true, false), (false, false), (false, true)] {
        let run = Uuid::new_v4();
        let root = tempfile::tempdir()?;
        let folder = root.path().join("exchange");
        let fake = crate::cloudkit::tests::Fake::new();
        let start = || development::fake_delivery(&fake, run, Some(&folder));
        let join = || development::fake_delivery(&fake, run, None);
        if before_store {
            // Stop immediately after zone creation, before opening SQLite.
            drop(start()?);
            ensure!(!folder.join("todos.sqlite3").exists());
        } else {
            fake.fault("offline");
            ensure!(enroll(&folder, run, start).is_err());
            ensure!(folder.join("todos.sqlite3").is_file());
        }
        let original = join()?;
        ensure!(checkpoint(&folder)?.is_none());
        fake.fault("switch");
        let other = join()?;
        ensure!(other.scope() != original.scope());
        ensure!(enroll(&folder, run, start).is_err());
        ensure!(cleanup(&folder, run, other.scope(), || panic!("wrong account")).is_err());
        // A different account without the zone must not create one on retry.
        let empty = crate::cloudkit::tests::Fake::new();
        empty.fault("switch");
        ensure!(development::fake_delivery(&empty, run, Some(&folder)).is_err());
        ensure!(development::fake_delivery(&empty, run, None).is_err());
        fake.fault("");
        if retry {
            enroll(&folder, run, start)?;
            ensure!(checkpoint(&folder)?.is_some());
        }
        let mut removed = false;
        cleanup(&folder, run, join()?.scope(), || {
            removed = true;
            Ok(())
        })?;
        ensure!(removed && !folder.exists());
    }
    Ok(())
}

#[test]
fn cleanup_requires_the_enrolled_history_and_confirmed_deletion() -> Result<()> {
    let run = Uuid::new_v4();
    let root = tempfile::tempdir()?;
    let folder = root.path().join("exchange");
    let marker = folder.join("fixture-id");
    let fake = crate::cloudkit::tests::Fake::new();
    let owner = fake.open()?;
    let scope = owner.scope();
    let key = SyncKey::delivery_fixture(run);
    let reject = || -> Result<()> { panic!("deleted an unverified zone") };
    fs::create_dir(&folder)?;
    ensure!(cleanup(&folder, run, scope, reject).is_err());
    ensure!(!folder.join("todos.sqlite3").exists());
    let store = Store::open(&folder)?;
    ensure!(cleanup(&folder, run, scope, reject).is_err());
    SyncEngine::with_key(store, scope, &key)?.enroll_fixture()?;
    fs::write(&marker, "keep")?;

    // An identically named zone can exist under the newly signed-in account.
    fake.fault("switch");
    let other = fake.open()?;
    ensure!(other.scope() != scope);
    ensure!(cleanup(&folder, run, other.scope(), reject).is_err());
    ensure!(cleanup(&folder, Uuid::new_v4(), scope, reject).is_err());
    // A matching reservation cannot override a different enrolled checkpoint.
    let reservation = folder.join(development::OWNER);
    fs::write(&reservation, key.checkpoint_scope(other.scope()))?;
    ensure!(cleanup(&folder, run, other.scope(), reject).is_err());
    fs::write(&reservation, key.checkpoint_scope(scope))?;
    ensure!(cleanup(&folder, run, scope, || anyhow::bail!("offline")).is_err());
    ensure!(fs::read_to_string(&marker)? == "keep");
    ensure!(Store::open(&folder)?.checkpoint_scope()? == Some(key.checkpoint_scope(scope)));

    fake.fault("");
    let mut deleted = false;
    cleanup(&folder, run, fake.open()?.scope(), || {
        deleted = true;
        Ok(())
    })?;
    ensure!(deleted && !folder.exists());
    Ok(())
}

#[test]
#[ignore = "requires signed Development CloudKit access and one minute of idle polling"]
fn missed_push() -> Result<()> {
    let run = Uuid::new_v4();
    development::disposable(run, || poll_without_push(run, &mut development::join(run)?))
}

fn poll_without_push(run: Uuid, reader: &mut CloudKitTransport) -> Result<()> {
    // Independent databases and sessions. No app delegate, registration,
    // subscription, foreground activation, or timer shortcut on this reader.
    let key = SyncKey::generate()?;
    let mut writer = development::join(run)?;
    ensure!(reader.scope() == writer.scope());
    let dirs = [tempfile::tempdir()?, tempfile::tempdir()?];
    let idle = Store::open(dirs[0].path())?;
    let mut receiver = SyncEngine::with_key(Store::open(dirs[0].path())?, reader.scope(), &key)?;
    let mut sender = SyncEngine::with_key(Store::open(dirs[1].path())?, writer.scope(), &key)?;
    // Prime the real idle counter using successful unchanged reads. Measure
    // the final interval from completion, including the independent write.
    for _ in 0..13 {
        ensure!(block_on(receiver.sync_batched(reader))?.cursor == 0);
        automatic::completed(Some(false), Duration::ZERO);
    }
    let start = Instant::now();
    ensure!(!automatic::due(&idle, false));
    Store::open(dirs[1].path())?.add_title(TodoView::Personal, "Missed push")?;
    ensure!(block_on(sender.sync(&mut writer))?.accepted == 1);
    ensure!(
        start.elapsed() < Duration::from_secs(60),
        "Write missed the test window."
    );
    println!("POLL_WAITING before=0 idle_seconds=60");
    while !automatic::due(&idle, false) {
        ensure!(
            start.elapsed() < Duration::from_secs(70),
            "Idle poll never started."
        );
        thread::sleep(Duration::from_millis(400));
    }
    let elapsed = start.elapsed();
    ensure!(elapsed >= Duration::from_millis(59_999), "Poll fired early");
    let trigger = automatic::started(false);
    let report = block_on(receiver.sync_batched(reader))?;
    trigger.record(0, &report);
    ensure!(report.cursor == 1 && report.accepted == 0);
    let source = Store::open(dirs[1].path())?;
    ensure!(idle.portable_snapshot()? == source.portable_snapshot()?);
    ensure!(idle.sync_pending()? == Some(false) && source.sync_pending()? == Some(false));
    println!(
        "POLL_CONVERGED before=0 after=1 elapsed_ms={}",
        elapsed.as_millis()
    );
    Ok(())
}
