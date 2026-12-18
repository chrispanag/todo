//! Both manual and foreground sync use one exclusive worker per process.
//! Only a manual request can enroll a new store.
use super::{CloudKitTransport, Environment};
use crate::{
    pairing::SyncKey,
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
    time::Duration,
};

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

/// Run off the UI thread. The UI observes committed edits through its usual
/// SQLite refresh, including when a later network operation fails.
pub async fn sync_now() -> Result<SyncReport> {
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
    execute(open, false).await.map(|(report, _)| report)
}

pub(crate) async fn automatic(open: impl FnOnce() -> Result<Store>) -> Result<bool> {
    execute(open, true).await.map(|(_, changed)| changed)
}

async fn execute(
    open: impl FnOnce() -> Result<Store>,
    automatic: bool,
) -> Result<(SyncReport, bool)> {
    let settings = settings().context("CloudKit is not configured in this build.")?;
    let _pass = Pass::begin()?;
    let result = exchange(settings, open, automatic).await;
    super::automatic::completed(
        result.as_ref().ok().map(|(_, changed)| *changed),
        retry_after(),
    );
    result
}

async fn exchange(
    settings: &Settings,
    open: impl FnOnce() -> Result<Store>,
    automatic: bool,
) -> Result<(SyncReport, bool)> {
    ensure!(
        retry_after().is_zero(),
        "iCloud is busy. Please retry later."
    );
    let store = open()?;
    if automatic {
        ensure!(
            store.sync_pending()?.is_some(),
            "Automatic sync is not enabled."
        );
    }
    let key = SyncKey::load()?;
    // Keep an authenticated transport warm between foreground checks. It
    // verifies the account around each operation. Discard it on any error.
    static SESSION: Mutex<Option<CloudKitTransport>> = Mutex::new(None);
    let cached = SESSION.lock().unwrap().take();
    let mut transport = match cached {
        Some(transport) if automatic => transport,
        _ => CloudKitTransport::connect(&settings.container, settings.environment).await?,
    };
    let mut engine = SyncEngine::with_key(store, transport.scope(), &key)?;
    let before = engine.cursor()?;
    let report = engine.sync(&mut transport).await?;
    transport.subscribe();
    let changed = before != report.cursor;
    *SESSION.lock().unwrap() = Some(transport);
    Ok((report, changed))
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn local_build_never_opens_a_sync_connection() {
        let result = pollster::block_on(run(|| panic!("must stay local")));
        assert!(result.unwrap_err().to_string().contains("not configured"));
    }

    #[test]
    fn overlapping_passes_are_rejected_until_the_worker_exits() {
        let pass = Pass::begin().unwrap();
        assert!(Pass::begin().is_err());
        assert!(Pass::begin().is_err());
        drop(pass);
        assert!(Pass::begin().is_ok());
    }
}
