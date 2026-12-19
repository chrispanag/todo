//! Test-only access to UUID-scoped private zones in a signed development app.
use super::*;
use objc2_foundation::NSBundle;
use pollster::block_on;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use uuid::Uuid;

type Authorization = DynBlock<dyn Fn(*mut NSString, i32) -> i32>;
pub(crate) const OWNER: &str = "enrollment";

unsafe extern "C" {
    fn todos_development_create(
        identifier: &NSString,
        run: &NSString,
        delivery: bool,
    ) -> *mut TDCloudSession;
    fn todos_development_enroll(session: &TDCloudSession, authorize: &Authorization);
    fn todos_development_require_existing(session: &TDCloudSession);
    fn todos_development_delete(session: &TDCloudSession, run: &NSString, reply: &WriteReply);
    fn todos_development_check_asset(session: &TDCloudSession, reply: &WriteReply);
}

enum Zone {
    Create,
    Join,
    DeliveryEnrollment(PathBuf),
    DeliveryCleanup,
}

pub(crate) fn open(run: Uuid) -> Result<CloudKitTransport> {
    connect(run, Zone::Create)
}

pub(crate) fn join(run: Uuid) -> Result<CloudKitTransport> {
    connect(run, Zone::Join)
}

pub(crate) fn delivery_enrollment(run: Uuid, folder: &Path) -> Result<CloudKitTransport> {
    connect(run, Zone::DeliveryEnrollment(folder.to_owned()))
}

pub(crate) fn delivery_cleanup(run: Uuid) -> Result<CloudKitTransport> {
    connect(run, Zone::DeliveryCleanup)
}

fn connect(run: Uuid, mode: Zone) -> Result<CloudKitTransport> {
    let bundle = NSBundle::mainBundle();
    let container = bundle
        .objectForInfoDictionaryKey(&NSString::from_str("TodosCloudKitContainer"))
        .context("Missing signed test container")?;
    let identifier = container
        .downcast_ref::<NSString>()
        .context("Invalid test container")?;
    let delivery = matches!(mode, Zone::DeliveryCleanup | Zone::DeliveryEnrollment(_));
    let session = unsafe {
        Retained::from_raw(todos_development_create(
            identifier,
            &NSString::from_str(&run.to_string()),
            delivery,
        ))
    }
    .context("Requires an app signed for CloudKit Development")?;
    let cloud = open_session(session, &identifier.to_string(), mode, run)?;
    let (_, _, _, zone, _): (&str, &str, &str, &str, &str) = serde_json::from_str(cloud.scope())?;
    let expected = if delivery {
        format!("TodosDelivery-{}", run.to_string().to_uppercase())
    } else {
        format!("TodosDevelopment-{run}")
    };
    ensure!(zone == expected, "Refusing to use a different test zone");
    Ok(cloud)
}

fn open_session(
    session: Retained<TDCloudSession>,
    identifier: &str,
    mode: Zone,
    run: Uuid,
) -> Result<CloudKitTransport> {
    match mode {
        Zone::Create => {}
        Zone::Join | Zone::DeliveryCleanup => unsafe {
            todos_development_require_existing(&session)
        },
        Zone::DeliveryEnrollment(folder) => {
            let container = identifier.to_owned();
            let zone = format!("TodosDelivery-{}", run.to_string().to_uppercase());
            let authorize = RcBlock::new(move |account: *mut NSString, missing: i32| {
                let Some(account) = (unsafe { account.as_ref() }) else {
                    return 0;
                };
                let result = history_scope(
                    &container,
                    Environment::Development,
                    &zone,
                    &account.to_string(),
                )
                .and_then(|scope| reserve(&folder, run, &scope, missing != 0));
                if let Err(error) = result {
                    eprintln!("Delivery enrollment refused: {error}");
                    return 0;
                }
                1
            });
            unsafe { todos_development_enroll(&session, &authorize) };
        }
    }
    block_on(CloudKitTransport::open(
        session,
        identifier,
        Environment::Development,
    ))
}

// Publish the account-bound fingerprint before sending the zone creation
// request. Only an interrupted enrollment may reuse an existing zone.
fn reserve(folder: &Path, run: Uuid, scope: &str, missing: bool) -> Result<()> {
    let owner = folder.join(OWNER);
    let expected = crate::pairing::SyncKey::delivery_fixture(run).checkpoint_scope(scope);
    if owner.try_exists()? {
        ensure!(
            !owner.is_symlink() && fs::read(owner)? == expected,
            "Exchange owner mismatch"
        );
        return Ok(());
    }
    ensure!(missing, "The zone already exists. Use a fresh UUID.");
    fs::create_dir_all(folder)?;
    let mut pending = tempfile::NamedTempFile::new_in(folder)?;
    pending.write_all(&expected)?;
    pending.as_file().sync_all()?;
    pending.persist_noclobber(owner)?;
    fs::File::open(folder)?.sync_all()?;
    Ok(())
}

pub(crate) fn fake_delivery(
    fake: &tests::Fake,
    run: Uuid,
    enroll: Option<&Path>,
) -> Result<CloudKitTransport> {
    unsafe extern "C" {
        fn todos_cloud_fake_set_zone(session: &TDCloudSession, name: &NSString);
    }
    let session = fake.session();
    let zone = format!("TodosDelivery-{}", run.to_string().to_uppercase());
    unsafe { todos_cloud_fake_set_zone(&session, &NSString::from_str(&zone)) };
    if let Some(folder) = enroll {
        open_session(
            session,
            "iCloud.example.Tests",
            Zone::DeliveryEnrollment(folder.to_owned()),
            run,
        )
    } else {
        // Ordinary app path, with no test-only flags.
        block_on(CloudKitTransport::open(
            session,
            "iCloud.example.Tests",
            Environment::Development,
        ))
    }
}

#[test]
fn joining_or_cleaning_up_a_missing_zone_never_creates_it() -> Result<()> {
    let fake = tests::Fake::new();
    let open = |mode| open_session(fake.session(), "iCloud.example.Tests", mode, Uuid::new_v4());
    for mode in [Zone::DeliveryCleanup, Zone::Join, Zone::DeliveryCleanup] {
        ensure!(open(mode).is_err());
    }
    let owner = open(Zone::Create)?;
    ensure!(open(Zone::DeliveryCleanup)?.scope() == owner.scope());
    Ok(())
}

fn request(
    session: &TDCloudSession,
    start: impl FnOnce(&TDCloudSession, &WriteReply),
) -> Result<()> {
    let (send, receive) = channel();
    let reply = RcBlock::new(move |success: i32, error| {
        send(unsafe { check(error) }.and_then(|_| {
            ensure!(success == 1, "Development CloudKit check failed");
            Ok(())
        }));
    });
    start(session, &reply);
    block_on(response(session, receive, REQUEST_TIMEOUT))
}

pub(crate) fn check_asset(cloud: &CloudKitTransport) -> Result<()> {
    request(&cloud.session, |session, reply| unsafe {
        todos_development_check_asset(session, reply)
    })
}

pub(crate) fn delete(cloud: &CloudKitTransport, run: Uuid) -> Result<()> {
    request(&cloud.session, |session, reply| unsafe {
        todos_development_delete(session, &NSString::from_str(&run.to_string()), reply)
    })
}

#[test]
fn test_helpers_reject_the_normal_zone_and_inline_payloads() -> Result<()> {
    let mut cloud = tests::Fake::new().open()?;
    let bytes = b"inline";
    block_on(cloud.append(0, bytes))?;
    ensure!(delete(&cloud, Uuid::new_v4()).is_err());
    ensure!(check_asset(&cloud).is_err());
    ensure!(block_on(cloud.fetch(0))?.batches == [bytes.to_vec()]);
    Ok(())
}

// Keep an independent account-checked session so cancelling a test request
// cannot poison cleanup. Clean up on ordinary errors and assertion failures.
pub(crate) fn disposable(run: Uuid, scenario: impl FnOnce() -> Result<()>) -> Result<()> {
    let cleanup = open(run)?;
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(scenario));
    let removed = delete(&cleanup, run);
    if let Err(error) = &removed {
        eprintln!("Could not remove TodosDevelopment-{run} in CloudKit. {error:#}");
    } else {
        eprintln!("Removed TodosDevelopment-{run}");
    }
    match result {
        Ok(test) => test.and(removed),
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

#[test]
#[ignore = "requires signed Development CloudKit access and a disposable Keychain item"]
fn replacement_device() -> Result<()> {
    let run = Uuid::new_v4();
    disposable(run, || {
        crate::sync::SyncEngine::test_replacement_device(&mut join(run)?)?;
        println!("RESTORE_CONVERGED cursor=3 pending=0 drafts=1 tombstones=1");
        Ok(())
    })?;
    let run = Uuid::new_v4();
    disposable(run, || {
        crate::sync::SyncEngine::test_restored_first_upload(&mut join(run)?)?;
        println!("FIRST_UPLOAD_REPAIRED cursor=2 pending=0");
        Ok(())
    })
}

// Slot zero holds the snapshot. Prove every preceding retired batch is
// physically absent, even if a production page read returned that snapshot.
pub(crate) fn check_deleted(cloud: &CloudKitTransport, end: usize) -> Result<()> {
    unsafe extern "C" {
        fn todos_development_check_deleted(
            session: &TDCloudSession,
            first: i64,
            end: i64,
            reply: &WriteReply,
        );
    }
    let end = i64::try_from(end)?;
    ensure!(end > 1, "Empty retirement range");
    for first in (1..end).step_by(128) {
        let until = end.min(first.saturating_add(128));
        request(&cloud.session, |session, reply| unsafe {
            todos_development_check_deleted(session, first, until, reply)
        })?;
    }
    eprintln!(
        "Verified CKErrorUnknownItem for all retired slots 1 through {}",
        end - 1
    );
    Ok(())
}

#[test]
fn raw_deletion_check_rejects_partial_cleanup_and_unrelated_errors() -> Result<()> {
    for fault in [
        "partial-delete",
        "wrong-error",
        "wrong-domain",
        "missing-error",
        "",
    ] {
        let fake = tests::Fake::new();
        let mut cloud = fake.open()?;
        for cursor in 0..3 {
            block_on(cloud.append(cursor, b"batch"))?;
        }
        let root = block_on(cloud.fetch(0))?;
        let snapshot = b"TDsnap01-test";
        fake.fault(fault);
        block_on(cloud.replace_prefix(&root.batches[0], snapshot, 1, 3, 3))?;
        // A missing second record masks a surviving first record on a page read.
        ensure!(block_on(cloud.fetch(1))?.batches == [snapshot.to_vec()]);
        let check = check_deleted(&cloud, 3);
        if fault.is_empty() {
            check?;
        } else {
            ensure!(
                check.unwrap_err().to_string().contains("batch-1"),
                "{fault}"
            );
        }
    }
    Ok(())
}
