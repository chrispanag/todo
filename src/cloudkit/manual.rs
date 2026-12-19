//! Both manual and foreground sync use one exclusive worker per process.
//! Only a manual request can enroll a new store.
#[cfg(all(test, target_os = "macos"))]
mod delivery;

use super::{CloudKitTransport, Environment};
use crate::{
    pairing::{SavedPairing, SyncKey},
    storage::Store,
    sync::{SyncEngine, SyncReport, Transport},
};
use anyhow::{Context, Result, ensure};
use objc2_foundation::{NSBundle, NSString};
use std::{
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

pub(crate) fn pairing_context() -> [u8; 32] {
    context_for(settings())
}

fn context_for(settings: Option<&Settings>) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let (mode, container) = match settings {
        Some(settings) => (
            match settings.environment {
                Environment::Production => "production",
                Environment::Development => "development",
            },
            settings.container.as_str(),
        ),
        None => ("local", ""),
    };
    Sha256::new()
        .chain_update(mode)
        .chain_update([0])
        .chain_update(container)
        .finalize()
        .into()
}

struct Settings {
    environment: Environment,
    container: String,
}

impl Settings {
    fn parse(mode: &str, container: String) -> Option<Self> {
        let environment = match mode {
            "Development" => Environment::Development,
            "Production" => Environment::Production,
            _ => return None,
        };
        if !container.starts_with("iCloud.") || container.len() <= 7 {
            return None;
        }
        Some(Self {
            environment,
            container,
        })
    }
}

fn settings() -> Option<&'static Settings> {
    static SETTINGS: OnceLock<Option<Settings>> = OnceLock::new();
    SETTINGS
        .get_or_init(|| {
            if std::env::var_os("TODOS_EXCHANGE_ID").is_some() && delivery_zone().is_none() {
                return None;
            }
            let bundle = NSBundle::mainBundle();
            let value = |key| {
                let item = bundle.objectForInfoDictionaryKey(&NSString::from_str(key))?;
                Some(item.downcast_ref::<NSString>()?.to_string())
            };
            Settings::parse(
                &value("TodosCloudKitEnvironment")?,
                value("TodosCloudKitContainer")?,
            )
        })
        .as_ref()
}

/// None for ordinary local builds.
pub fn environment() -> Option<Environment> {
    settings().map(|settings| settings.environment)
}

/// A separate SQLite store and private zone for a development push test.
pub fn delivery_zone() -> Option<String> {
    unsafe extern "C" {
        fn todos_delivery_zone() -> *const NSString;
    }
    // The native bridge retains the validated identifier for process lifetime.
    unsafe { todos_delivery_zone().as_ref() }.map(ToString::to_string)
}

// Poll on the notification worker itself. Dropping the future here releases
// Pass and cancels native I/O before returning to the system callback.
#[cfg(any(feature = "ios", test))]
pub(crate) fn until<T>(
    deadline: std::time::Instant,
    work: impl Future<Output = Result<T>>,
) -> Result<T> {
    use std::{
        sync::Arc,
        task::{Context, Poll, Wake, Waker},
        thread,
        time::Instant,
    };
    struct Worker(thread::Thread);
    impl Wake for Worker {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(Worker(thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut work = std::pin::pin!(work);
    loop {
        ensure!(Instant::now() < deadline, "Background sync timed out.");
        if let Poll::Ready(result) = work.as_mut().poll(&mut cx) {
            return result;
        }
        thread::park_timeout(deadline.saturating_duration_since(Instant::now()));
    }
}

struct Pass;
static RUNNING: AtomicBool = AtomicBool::new(false);

impl Pass {
    fn begin() -> Result<Self> {
        ensure!(
            !RUNNING.swap(true, Ordering::Acquire),
            "Sync is already running."
        );
        Ok(Self)
    }
}

impl Drop for Pass {
    fn drop(&mut self) {
        RUNNING.store(false, Ordering::Release);
    }
}

pub fn local_sync_available() -> bool {
    eligible(environment(), std::env::var_os("TODOLIST_DATA_DIR"))
}

fn eligible(mode: Option<Environment>, custom: Option<std::ffi::OsString>) -> bool {
    mode.is_some() && custom.is_none()
}

pub(super) fn check_local_sync() -> Result<()> {
    ensure!(
        local_sync_available(),
        "Sync requires a configured build and the default data directory."
    );
    Ok(())
}

/// Run off the UI thread. The UI observes committed edits through its usual
/// SQLite refresh, including when a later network operation fails.
pub async fn sync_now() -> Result<SyncReport> {
    check_local_sync()?;
    run(Store::local).await
}

pub(super) fn busy() -> bool {
    RUNNING.load(Ordering::Acquire)
}

unsafe extern "C" {
    fn todos_cloud_retry_after() -> f64;
}

fn retry_after() -> Duration {
    Duration::from_secs_f64(unsafe { todos_cloud_retry_after() }.clamp(0.0, 86400.0))
}

pub(crate) async fn run(open: impl FnOnce() -> Result<Store>) -> Result<SyncReport> {
    execute(open, false, false).await.map(|(report, _)| report)
}

pub(crate) async fn automatic(open: impl FnOnce() -> Result<Store>) -> Result<bool> {
    execute(open, true, false).await.map(|(_, changed)| changed)
}

#[cfg(any(feature = "ios", test))]
pub(crate) async fn notification(store: Store) -> Result<bool> {
    execute(|| Ok(store), true, true)
        .await
        .map(|(_, changed)| changed)
}

async fn execute(
    open: impl FnOnce() -> Result<Store>,
    automatic: bool,
    background: bool,
) -> Result<(SyncReport, bool)> {
    let settings = settings().context("CloudKit is not configured in this build.")?;
    let _pass = Pass::begin()?;
    let trigger = automatic.then(|| super::automatic::started(background));
    let result = exchange(settings, open, automatic, background)
        .await
        .map(|(report, before)| {
            if let Some(trigger) = trigger {
                trigger.record(before, &report);
            }
            let changed = before != report.cursor;
            (report, changed)
        });
    super::automatic::completed(
        result.as_ref().ok().map(|(_, changed)| *changed),
        retry_after(),
    );
    result
}

// Independent of the transport cache and foreground polling. Reconnecting
// after an error must not immediately replay the same history again.
struct CompactionRetry {
    history: [u8; 32],
    next: Instant,
    failures: u32,
}

impl CompactionRetry {
    fn due(previous: Option<&Self>, history: [u8; 32], now: Instant) -> bool {
        previous.is_none_or(|retry| retry.history != history || retry.next <= now)
    }

    fn failed(previous: Option<&Self>, history: [u8; 32], now: Instant, server: Duration) -> Self {
        let failures = previous
            .filter(|r| r.history == history)
            .map_or(1, |r| (r.failures + 1).min(7));
        let delay = Duration::from_secs((60 << (failures - 1)).min(3600));
        Self {
            history,
            next: now + delay.max(server),
            failures,
        }
    }
}

// A disposable exchange must work with any existing pairing state, including
// a restored key that belongs exclusively to a different checkpoint.
enum ExchangeKey {
    Saved(SavedPairing),
    Delivery { zone: String, run: uuid::Uuid },
}

impl ExchangeKey {
    fn load(
        environment: Environment,
        zone: Option<String>,
        saved: impl FnOnce() -> Result<SavedPairing>,
        probe: impl FnOnce(uuid::Uuid) -> Result<()>,
    ) -> Result<Self> {
        let Some(zone) = zone else {
            return saved().map(Self::Saved);
        };
        ensure!(
            matches!(environment, Environment::Development),
            "Invalid delivery environment."
        );
        let id = zone
            .strip_prefix("TodosDelivery-")
            .context("Invalid delivery zone.")?;
        let run = uuid::Uuid::parse_str(id)?;
        ensure!(
            id == run.to_string().to_uppercase(),
            "Invalid delivery UUID."
        );
        probe(run)?;
        Ok(Self::Delivery { zone, run })
    }

    fn for_history(self, scope: &str) -> Result<SyncKey> {
        match self {
            Self::Saved(saved) => saved.for_history(scope),
            Self::Delivery { zone, run } => {
                // Check the actual session, including a cached connection, before
                // allowing a public test identifier to stand in for a secret.
                let [provider, _, mode, actual, _]: [String; 5] = serde_json::from_str(scope)?;
                ensure!(
                    provider == "CloudKit" && mode == "development" && actual == zone,
                    "Delivery history mismatch."
                );
                Ok(SyncKey::delivery_fixture(run))
            }
        }
    }
}

async fn exchange(
    settings: &Settings,
    open: impl FnOnce() -> Result<Store>,
    automatic: bool,
    background: bool,
) -> Result<(SyncReport, usize)> {
    ensure!(
        retry_after().is_zero(),
        "iCloud is busy. Please retry later."
    );
    let store = open()?;
    if automatic {
        ensure!(
            store.automatic_pending()?.is_some(),
            "Automatic sync is not enabled."
        );
    }
    let key = ExchangeKey::load(
        settings.environment,
        delivery_zone(),
        || SavedPairing::load(&store),
        |_run| {
            #[cfg(target_os = "ios")]
            crate::pairing::probe_delivery_keychain(_run)?;
            Ok(())
        },
    )?;
    // Keep an authenticated transport warm between foreground checks. It
    // verifies the account around each operation. Discard it on any error.
    static SESSION: Mutex<Option<CloudKitTransport>> = Mutex::new(None);
    let cached = SESSION.lock().unwrap().take();
    let mut transport = match cached {
        Some(transport) if automatic => transport,
        _ => CloudKitTransport::connect(&settings.container, settings.environment).await?,
    };
    let key = key.for_history(transport.scope())?;
    let mut engine = SyncEngine::with_key(store, transport.scope(), &key)?;
    let before = engine.cursor()?;
    let report = if automatic && !background {
        engine.sync_batched(&mut transport).await?
    } else if automatic {
        engine.sync(&mut transport).await?
    } else {
        engine.sync_with_legacy_import(&mut transport).await?
    };
    transport.subscribe();
    // Maintenance must never consume the background notification budget.
    // The edits are already durable. Discard a failed maintenance session
    // and let a later foreground pass retry with fresh change tags.
    static RETRY: Mutex<Option<CompactionRetry>> = Mutex::new(None);
    if !background && report.cursor >= transport.next_compaction {
        let history = key.checkpoint_scope(transport.scope());
        let due = CompactionRetry::due(RETRY.lock().unwrap().as_ref(), history, Instant::now());
        if due && retry_after().is_zero() {
            let result = engine.compact(&mut transport).await;
            let mut retry = RETRY.lock().unwrap();
            if let Err(error) = result {
                *retry = Some(CompactionRetry::failed(
                    retry.as_ref(),
                    history,
                    Instant::now(),
                    retry_after(),
                ));
                eprintln!("CloudKit compaction deferred: {error}");
                return Ok((report, before));
            }
            *retry = None;
        }
    }
    *SESSION.lock().unwrap() = Some(transport);
    Ok((report, before))
}

#[cfg(any(feature = "ios", test))]
pub(crate) async fn recover(
    store: Store,
    candidate: SyncKey,
) -> Result<crate::pairing::PairingOutcome> {
    let settings = settings().context("CloudKit is not configured in this build.")?;
    let _pass = Pass::begin()?;
    ensure!(
        retry_after().is_zero(),
        "iCloud is busy. Please retry later."
    );
    let transport = CloudKitTransport::connect(&settings.container, settings.environment).await?;
    crate::pairing::recover(store, &transport, &candidate).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delivery_avoids_missing_and_stale_device_pairings() -> Result<()> {
        let run = uuid::Uuid::new_v4();
        let zone = format!("TodosDelivery-{}", run.to_string().to_uppercase());
        let scope = serde_json::to_string(&[
            "CloudKit",
            "iCloud.example",
            "development",
            &zone,
            "account",
        ])?;
        let expected = SyncKey::delivery_fixture(run).checkpoint_scope(&scope);
        for existing in [None, Some(SyncKey::generate()?)] {
            let mut consulted = false;
            let mut probed = None;
            let key = ExchangeKey::load(
                Environment::Development,
                Some(zone.clone()),
                || {
                    consulted = true;
                    Ok(SavedPairing::Primary(
                        existing.context("No primary pairing")?,
                    ))
                },
                |id| {
                    probed = Some(id);
                    Ok(())
                },
            )?;
            assert!(!consulted);
            assert_eq!(probed, Some(run));
            assert_eq!(key.for_history(&scope)?.checkpoint_scope(&scope), expected);
        }
        assert_ne!(
            SyncKey::delivery_fixture(uuid::Uuid::new_v4()).checkpoint_scope(&scope),
            expected
        );
        Ok(())
    }

    #[test]
    fn delivery_keys_require_matching_development_history_and_available_probe() {
        let zone = format!(
            "TodosDelivery-{}",
            uuid::Uuid::new_v4().to_string().to_uppercase()
        );
        let load = |mode, name: &str| {
            ExchangeKey::load(
                mode,
                Some(name.to_owned()),
                || panic!("invalid delivery must never fall back to a real key"),
                |_| Ok(()),
            )
        };
        assert!(load(Environment::Production, &zone).is_err());
        assert!(load(Environment::Development, "TodosSyncV1").is_err());
        assert!(load(Environment::Development, "TodosDelivery-bad").is_err());
        for (mode, actual) in [
            ("development", "TodosSyncV1"),
            ("production", zone.as_str()),
        ] {
            let scope =
                serde_json::to_string(&["CloudKit", "iCloud.example", mode, actual, "account"])
                    .unwrap();
            assert!(
                load(Environment::Development, &zone)
                    .unwrap()
                    .for_history(&scope)
                    .is_err()
            );
        }
        assert!(
            ExchangeKey::load(
                Environment::Development,
                Some(zone),
                || panic!("a failed probe must not read the normal pairing"),
                |_| anyhow::bail!("Keychain unavailable"),
            )
            .is_err()
        );
        for mode in [Environment::Production, Environment::Development] {
            assert!(
                ExchangeKey::load(
                    mode,
                    None,
                    || anyhow::bail!("Keychain unavailable"),
                    |_| panic!("regular sync must not use a probe")
                )
                .is_err()
            );
        }
    }

    #[test]
    fn compaction_retries_are_scoped_and_respect_server_delays() {
        let now = Instant::now();
        let a = [1; 32];
        let first = CompactionRetry::failed(None, a, now, Duration::ZERO);
        assert!(!CompactionRetry::due(
            Some(&first),
            a,
            now + Duration::from_secs(59)
        ));
        assert!(CompactionRetry::due(Some(&first), [2; 32], now));
        assert!(CompactionRetry::due(Some(&first), a, first.next));
        let second = CompactionRetry::failed(Some(&first), a, first.next, Duration::ZERO);
        assert_eq!(second.next - first.next, Duration::from_secs(120));
        let third =
            CompactionRetry::failed(Some(&second), a, second.next, Duration::from_secs(900));
        assert_eq!(third.next - second.next, Duration::from_secs(900));
    }

    #[test]
    fn only_explicit_build_modes_enable_sync() {
        for mode in ["", "Off", "Release", "$(TODOS_CLOUDKIT)"] {
            assert!(Settings::parse(mode, "iCloud.example".into()).is_none());
        }
        for mode in ["Development", "Production"] {
            assert!(Settings::parse(mode, "iCloud.example".into()).is_some());
            assert!(Settings::parse(mode, "".into()).is_none());
        }
    }

    #[test]
    fn invitations_distinguish_every_environment_and_container() {
        let context = |mode, name: &str| context_for(Settings::parse(mode, name.into()).as_ref());
        let production = context("Production", "iCloud.example");
        assert_ne!(production, context("Development", "iCloud.example"));
        assert_ne!(production, context("Production", "iCloud.other"));
        assert_ne!(production, context_for(None));
    }

    #[test]
    fn custom_directories_never_sync() {
        for mode in [Environment::Development, Environment::Production] {
            assert!(eligible(Some(mode), None));
            assert!(!eligible(Some(mode), Some("/tmp/test".into())));
            assert!(!eligible(Some(mode), Some("".into())));
        }
        assert!(!eligible(None, None));
    }

    #[test]
    fn local_build_never_opens_a_sync_connection() {
        let result = pollster::block_on(run(|| panic!("must stay local")));
        assert!(result.unwrap_err().to_string().contains("not configured"));
    }

    #[test]
    fn timed_out_pass_releases_the_worker_and_retries_durable_changes() -> Result<()> {
        let pass = Pass::begin().unwrap();
        assert!(Pass::begin().is_err());
        assert!(Pass::begin().is_err());
        drop(pass);
        assert!(Pass::begin().is_ok());

        let fake = crate::cloudkit::tests::Fake::new();
        let mut transport = fake.open()?;
        let dir = tempfile::tempdir()?;
        let key = SyncKey::generate()?;
        let mut store = Store::open(dir.path())?;
        store.add_title(crate::model::TodoView::Personal, "pending")?;
        let mut engine = SyncEngine::with_key(store, transport.scope(), &key)?;
        fake.fault("stall-save");
        let result = until(
            std::time::Instant::now() + Duration::from_millis(200),
            async {
                let _guard = Pass::begin()?;
                engine.sync(&mut transport).await
            },
        );
        assert!(result.unwrap_err().to_string().contains("timed out"));
        let _foreground = Pass::begin().unwrap();
        assert!(fake.finish_cancelled());
        fake.fault("");
        drop(engine);
        let mut fresh = fake.open()?;
        let store = Store::open(dir.path())?;
        assert_eq!(store.sync_pending()?, Some(true));
        let mut retry = SyncEngine::with_key(store, fresh.scope(), &key)?;
        assert_eq!(pollster::block_on(retry.sync(&mut fresh))?.cursor, 1);
        assert_eq!(Store::open(dir.path())?.sync_pending()?, Some(false));
        Ok(())
    }
}
