//! In-memory transport plus two independent database and key lifetimes.
//! All sync decisions run through the production engine.
use super::*;
use crate::pairing::SyncKey;
use crate::sync::{AppendOutcome, Page, SyncEngine, Transport, Upload};
use pollster::block_on;
use std::ops::{Deref, DerefMut};
use tempfile::TempDir;

pub(super) const SCOPE: &str = "test-account/history";

#[derive(Default)]
pub(super) struct Relay {
    pub batches: Vec<Vec<u8>>,
}

impl Relay {
    pub fn append(&mut self, cursor: usize, bytes: &[u8]) -> Result<()> {
        ensure!(
            block_on(Transport::append(self, cursor, bytes))? == AppendOutcome::Accepted,
            "pull first"
        );
        Ok(())
    }
}

impl Transport for Relay {
    fn scope(&self) -> &str {
        SCOPE
    }

    async fn fetch(&self, cursor: usize) -> Result<Page> {
        Ok(Page {
            head: self.batches.len(),
            batches: self
                .batches
                .get(cursor..)
                .context("relay lost history")?
                .to_vec(),
        })
    }

    async fn append(&mut self, cursor: usize, bytes: &[u8]) -> Result<AppendOutcome> {
        ensure!(cursor <= self.batches.len(), "relay lost history");
        if cursor == self.batches.len() {
            self.batches.push(bytes.to_vec());
        } else if self.batches[cursor] != bytes {
            return Ok(AppendOutcome::Conflict);
        }
        Ok(AppendOutcome::Accepted)
    }
}

pub(super) struct Device {
    pub engine: SyncEngine,
    pub dir: TempDir,
    key: SyncKey,
}

impl Deref for Device {
    type Target = SyncEngine;
    fn deref(&self) -> &SyncEngine {
        &self.engine
    }
}

impl DerefMut for Device {
    fn deref_mut(&mut self) -> &mut SyncEngine {
        &mut self.engine
    }
}

impl Device {
    pub fn pair() -> Result<(Self, Self, Relay)> {
        let key = SyncKey::generate()?;
        Ok((Self::new(key.clone())?, Self::new(key)?, Relay::default()))
    }

    fn new(key: SyncKey) -> Result<Self> {
        Self::open(tempdir()?, key)
    }

    pub fn open(dir: TempDir, key: SyncKey) -> Result<Self> {
        let mut engine = SyncEngine::with_key(Store::open(dir.path())?, SCOPE, &key)?;
        engine.enroll_fixture()?;
        Ok(Self { engine, dir, key })
    }

    pub fn restart(self) -> Result<Self> {
        let Self { engine, dir, key } = self;
        drop(engine);
        Self::open(dir, key)
    }

    pub fn send(&mut self, relay: &mut Relay, upload: &Upload) -> Result<usize> {
        let outcome = block_on(self.engine.append(relay, upload))?;
        ensure!(outcome == AppendOutcome::Accepted, "pull first");
        block_on(self.engine.pull(relay, Some((upload, outcome))))
    }

    pub fn pull(&mut self, relay: &Relay) -> Result<usize> {
        block_on(self.engine.pull(relay, None))
    }

    pub fn sync(&mut self, relay: &mut Relay) -> Result<()> {
        block_on(self.engine.sync(relay))?;
        assert_eq!(self.store.portable_snapshot()?, self.baseline()?);
        Ok(())
    }
}

#[test]
fn paired_keys_exchange_encrypted_changes_both_ways() -> Result<()> {
    use crate::pairing::{SyncKey, unwrap_invitation, wrap};
    let mac_key = SyncKey::generate()?;
    let invite = wrap(&mac_key, 1000)?;
    let phone_key = unwrap_invitation(&invite.qr, &invite.code, 1001)?;
    let mut phone = Device::new(phone_key)?;
    let mut mac = Device::new(mac_key)?;
    let mut relay = Relay::default();
    mac.store.add_title(TodoView::Personal, "From Mac")?;
    phone.store.add_title(TodoView::Work, "From phone")?;
    super::converge(&mut mac, &mut phone, &mut relay)?;
    assert_eq!(phone.store.load()?[0].todo.title, "From Mac");
    assert_eq!(
        mac.store.read_view(TodoView::Work)?[0].todo.title,
        "From phone"
    );
    Ok(())
}

#[test]
fn three_offline_edits_converge_after_restart_without_duplicate_copies() -> Result<()> {
    let (mut mac, mut phone, mut relay) = Device::pair()?;
    let mut tablet = Device::new(mac.key.clone())?;
    mac.store.add_title(TodoView::Personal, "Original")?;
    mac.sync(&mut relay)?;
    for (device, title) in [
        (&mut mac, "Mac"),
        (&mut phone, "Phone"),
        (&mut tablet, "Tablet"),
    ] {
        device.sync(&mut relay)?;
        let key = device.store.load()?[0].key;
        device.store.write(Some(key), Some(&todo(title)))?;
        device.prepare()?.unwrap();
    }
    mac.sync(&mut relay)?;
    phone.sync(&mut relay)?;
    tablet = tablet.restart()?;
    tablet.sync(&mut relay)?;
    super::converge(&mut mac, &mut phone, &mut relay)?;
    super::converge(&mut phone, &mut tablet, &mut relay)?;
    assert_eq!(mac.store.sync_counts()?, (0, 2));
    assert_eq!(mac.store.load()?.len(), 3);
    Ok(())
}
