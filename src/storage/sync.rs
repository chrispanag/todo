//! Opt-in sync for a paired device. The engine owns a dedicated connection.
//! Only the transport needs to know how the remote history is stored.
mod checkpoint;
pub(crate) mod compaction;
mod crypto;
mod install;
mod migration;
mod resolution;
mod transport;

use super::{Change, ChangeReceipt, Store};
use crate::model::portable::{Placement, PortableSnapshot, PortableTodo};
use crate::pairing::SyncKey;
use anyhow::{Result, ensure};
use checkpoint::Checkpoint;
use crypto::BatchKey;
use install::install;
use rusqlite::{Connection, TransactionBehavior};
use std::collections::{HashMap, HashSet};
pub use transport::{AppendOutcome, Page, Transport};
use uuid::Uuid;

pub(super) fn enrolled(db: &Connection) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='sync_checkpoint')",
        [],
        |row| row.get(0),
    )?)
}

#[derive(Debug, PartialEq)]
pub(super) struct Upload {
    pub cursor: usize,
    pub bytes: Vec<u8>,
    receipts: Vec<ChangeReceipt>,
}

/// One worker per local database. Drop the worker when the account changes.
pub struct SyncEngine {
    pub(super) store: Store,
    key: BatchKey,
    fingerprint: [u8; 32],
    provisional: bool,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct SyncReport {
    /// Next unread position in the history.
    pub cursor: usize,
    /// Number of this worker's append requests confirmed by reading them back.
    pub accepted: usize,
    /// Number of competing appends encountered during this pass.
    pub conflicts: usize,
}

#[derive(PartialEq, Eq)]
enum SyncMode {
    Standard,
    Batched,
    ManualImport,
}

impl BatchKey {
    async fn check_tip(&self, transport: &impl Transport, at: crypto::Position) -> Result<Page> {
        ensure!(at.cursor > 0, "missing checkpoint");
        let page = fetch(transport, &self.scope, at.cursor - 1).await?;
        ensure!(page.head >= at.cursor, "relay lost history");
        let previous = &page.batches[0];
        let matches = match compaction::Snapshot::read(self, previous, at.cursor - 1, page.head)? {
            Some(snapshot) => snapshot.contains(at),
            None => at.matches_tip(previous),
        };
        ensure!(
            matches,
            "iCloud history differs from this device’s checkpoint. Sync stopped."
        );

        Ok(page)
    }

    fn confirms_slot(&self, at: crypto::Position, bytes: &[u8], page: &Page) -> Result<bool> {
        let actual = page
            .batches
            .first()
            .ok_or_else(|| anyhow::anyhow!("append is not visible"))?;
        match compaction::Snapshot::read(self, actual, at.cursor, page.head)? {
            Some(snapshot) => {
                ensure!(
                    page.batches.len() == 1 && snapshot.contains(at),
                    "snapshot differs from checkpoint"
                );
                Ok(snapshot.accepted(at.cursor, bytes))
            }
            None => Ok(actual == bytes),
        }
    }

    // Comparing cursors alone cannot distinguish a recreated zone at the
    // same length. Check the chain tip immediately before every write,
    // including migration markers. CloudKit saves with this read's change tag.
    async fn append_at(
        &self,
        transport: &mut impl Transport,
        at: crypto::Position,
        bytes: &[u8],
    ) -> Result<AppendOutcome> {
        if at.cursor > 0 {
            let page = self.check_tip(transport, at).await?;
            if page.head > at.cursor {
                // A competing append or a retry after a lost response.
                let occupied = fetch(transport, &self.scope, at.cursor).await?;
                ensure!(occupied.head >= page.head, "relay lost history");
                let accepted = self.confirms_slot(at, bytes, &occupied)?;
                return Ok(if accepted {
                    AppendOutcome::Accepted
                } else {
                    AppendOutcome::Conflict
                });
            }
        }
        ensure!(transport.scope() == self.scope, "sync scope changed");
        let outcome = transport.append(at.cursor, bytes).await?;
        ensure!(transport.scope() == self.scope, "sync scope changed");
        Ok(outcome)
    }
}

impl SyncEngine {
    /// Enroll or resume after explicit opt-in. Pass a dedicated Store and
    /// the stable scope from the authenticated transport. Requires an existing
    /// pairing key in Keychain. Only this worker should acknowledge changes.
    pub fn open(store: Store, scope: &str) -> Result<Self> {
        let key = SyncKey::load()?;
        #[cfg(any(feature = "ios", test))]
        let key = key.for_history(scope)?;
        Self::with_key(store, scope, &key)
    }

    pub(crate) fn with_key(store: Store, scope: &str, key: &SyncKey) -> Result<Self> {
        ensure!(!scope.trim().is_empty(), "missing sync scope");
        let fingerprint = key.checkpoint_scope(scope);
        let provisional = !enrolled(&store.db)?;
        if !provisional {
            #[cfg(any(feature = "ios", test))]
            Self::finish_recovery(&store, &fingerprint)?;
            Checkpoint::check_scope(&store.db, &fingerprint)?;
            Checkpoint::read(&store.db)?;
        }
        Ok(Self {
            store,
            key: BatchKey::from_key(key, scope),
            fingerprint,
            provisional,
        })
    }

    /// The next position to fetch, persisted together with the local baseline.
    pub fn cursor(&self) -> Result<usize> {
        if self.provisional {
            return Ok(0);
        }
        Checkpoint::cursor(&self.store.db)
    }

    fn enroll_empty(&mut self) -> Result<()> {
        if self.provisional {
            let tx = self
                .store
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            Checkpoint::init(&tx, &self.fingerprint)?;
            tx.commit()?;
            self.provisional = false;
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn enroll_fixture(&mut self) -> Result<()> {
        self.enroll_empty()
    }

    #[cfg(test)]
    pub(super) fn legacy_fixture(&self, changes: &[Change]) -> Result<Vec<u8>> {
        self.key
            .legacy_fixture(Checkpoint::read(&self.store.db)?.position, changes)
    }

    #[cfg(test)]
    pub(super) fn baseline(&self) -> Result<PortableSnapshot> {
        Checkpoint::read(&self.store.db)?.base.snapshot()
    }

    /// Pull, then publish pending changes. A competing write triggers a
    /// pull and rebase. Bound work under continuous contention or local edits.
    /// On error or cancellation, a later pass resumes from durable state.
    pub async fn sync(&mut self, transport: &mut impl Transport) -> Result<SyncReport> {
        self.exchange(transport, SyncMode::Standard).await
    }

    // Leave concurrent edits unstaged so they can coalesce with later saves.
    pub(crate) async fn sync_batched(
        &mut self,
        transport: &mut impl Transport,
    ) -> Result<SyncReport> {
        self.exchange(transport, SyncMode::Batched).await
    }

    async fn exchange(
        &mut self,
        transport: &mut impl Transport,
        mode: SyncMode,
    ) -> Result<SyncReport> {
        const MAX_APPENDS: usize = 8;
        let before = self.cursor()?;
        let mut report = SyncReport::default();
        self.pull(transport, None).await?;
        while let Some(upload) = retry_busy(|| self.prepare())? {
            ensure!(
                report.accepted + report.conflicts < MAX_APPENDS,
                "sync is still busy, retry later"
            );
            let outcome = self.append(transport, &upload).await?;
            // A response alone never clears receipts. Observe the actual slot.
            self.pull(transport, Some((&upload, outcome))).await?;
            match outcome {
                AppendOutcome::Accepted => {
                    report.accepted += 1;
                    if mode == SyncMode::Batched {
                        break;
                    }
                }
                AppendOutcome::Conflict => report.conflicts += 1,
            }
        }
        report.cursor = self.cursor()?;
        // Equal lengths do not establish that this is the same history.
        // Manual sync always verifies, even on a previously used session.
        if before > 0 && before == report.cursor {
            let at = Checkpoint::position(&self.store.db)?;
            ensure!(at.cursor == before, "another worker advanced the cursor");
            let manual = mode == SyncMode::ManualImport;
            if manual || !transport.tip_verified(before, at.previous) {
                let last = self.key.check_tip(transport, at).await?;
                if manual && crypto::legacy(&last.batches[0]) {
                    if self
                        .key
                        .verify_legacy_prefix(transport, at)
                        .await?
                        .is_none()
                    {
                        return Err(migration::NeedsBinding(at).into());
                    }
                    // A concurrent compaction has already bound the history.
                    self.pull(transport, None).await?;
                    report.cursor = self.cursor()?;
                } else if last.head == before {
                    transport.remember_tip(before, at.previous);
                }
            }
        }
        Ok(report)
    }

    #[cfg(test)]
    // Seal test fixtures at this position without advancing the checkpoint.
    pub(super) fn seal_fixture(&self, changes: &[Change]) -> Result<Vec<u8>> {
        self.key
            .seal(Checkpoint::read(&self.store.db)?.position, changes)
    }

    pub(super) fn prepare(&mut self) -> Result<Option<Upload>> {
        if self.store.sync_pending()? == Some(false) {
            return Ok(None);
        }
        let tx = self.store.db.transaction()?;
        Checkpoint::check_scope(&tx, &self.fingerprint)?;
        let checkpoint = Checkpoint::read(&tx)?;
        if let Some(mut upload) = checkpoint.upload {
            // The initial pull found no occupied slot. Authenticate the old
            // outbox and persist a scoped replacement before any transmission.
            if crypto::legacy(&upload.bytes) {
                let mut pos = checkpoint.position;
                let changes = self.key.open_history(&mut pos, &upload.bytes)?;
                checkpoint.base.apply(changes.iter().cloned())?;
                upload.bytes = self.key.seal(checkpoint.position, &changes)?;
                tx.execute("UPDATE sync_checkpoint SET batch=?1", [&upload.bytes])?;
                tx.commit()?;
            }
            return Ok(Some(upload));
        }
        let (changes, receipts): (Vec<_>, Vec<_>) = Store::pending_in(&tx)?
            .into_iter()
            .map(|p| (p.change, p.receipt))
            .unzip();
        if changes.is_empty() {
            return Ok(None);
        }
        if checkpoint.base.apply(changes.iter().cloned())? == checkpoint.base {
            // An offline edit followed by undo can leave a revision pending.
            Store::acknowledge_in(&tx, &receipts)?;
            tx.commit()?;
            return Ok(None);
        }
        let upload = Upload {
            cursor: checkpoint.position.cursor,
            bytes: self.key.seal(checkpoint.position, &changes)?,
            receipts,
        };
        Checkpoint::stage(&tx, &upload)?;
        tx.commit()?;
        Ok(Some(upload))
    }

    pub(super) async fn append(
        &mut self,
        transport: &mut impl Transport,
        upload: &Upload,
    ) -> Result<AppendOutcome> {
        let checkpoint = Checkpoint::read(&self.store.db)?;
        ensure!(checkpoint.upload.as_ref() == Some(upload), "stale upload");
        // Authenticate a recovered outbox entry before forwarding it.
        let mut position = checkpoint.position;
        checkpoint
            .base
            .apply(self.key.open(&mut position, &upload.bytes)?)?;
        self.key
            .append_at(transport, checkpoint.position, &upload.bytes)
            .await
    }

    pub(super) async fn pull(
        &mut self,
        transport: &impl Transport,
        expected: Option<(&Upload, AppendOutcome)>,
    ) -> Result<usize> {
        let cursor = self.cursor()?;
        let mut page = fetch(transport, &self.key.scope, cursor).await?;
        // During bounded cleanup a legacy slot may still exist even
        // though its prefix has already been replaced by a scoped snapshot.
        if cursor > 0 && page.batches.first().is_some_and(|b| crypto::legacy(b)) {
            let position = Checkpoint::read(&self.store.db)?.position;
            if let Some(root) = self.key.verify_legacy_prefix(transport, position).await? {
                ensure!(root.head >= page.head, "relay lost history");
                page = root;
            }
        }
        let snapshot = match page.batches.first() {
            Some(bytes) => compaction::Snapshot::read(&self.key, bytes, cursor, page.head)?,
            None => None,
        };
        if let Some((upload, outcome)) = expected {
            ensure!(
                upload.cursor == cursor && !page.batches.is_empty(),
                "append is not visible"
            );
            ensure!(
                snapshot.as_ref().map_or_else(
                    || page.batches[0] == upload.bytes,
                    |s| s.accepted(cursor, &upload.bytes)
                ) == (outcome == AppendOutcome::Accepted),
                "append result disagrees with history"
            );
        }
        if page.batches.is_empty() {
            self.enroll_empty()?;
            return Ok(0);
        }

        // Pin the first observed head so a busy writer cannot keep this pull
        // running forever. Authenticate pages without holding a SQLite lock.
        let head = page.head;
        let checkpoint = if self.provisional {
            Checkpoint::default()
        } else {
            Checkpoint::read(&self.store.db)?
        };
        let mut position = checkpoint.position;
        let mut legacy = crypto::legacy(&page.batches[0]);
        ensure!(
            position.cursor == cursor,
            "another worker advanced the cursor"
        );
        if let Some(snapshot) = &snapshot {
            ensure!(
                snapshot.contains(position),
                "snapshot differs from checkpoint"
            );
        }
        let mut base = checkpoint.base;
        let accepted = checkpoint.upload.filter(|upload| {
            snapshot.as_ref().map_or_else(
                || upload.bytes == page.batches[0],
                |s| s.accepted(cursor, &upload.bytes),
            )
        });
        if let Some(upload) = &accepted {
            base = base.apply(self.key.open_history(&mut position, &upload.bytes)?)?;
        }
        let has_remote = position.cursor < head;
        let (mut remote, mut skip) = if let Some(snapshot) = snapshot {
            ensure!(page.batches.len() == 1, "invalid snapshot page");
            position = snapshot.position();
            (snapshot.state, 1)
        } else {
            (base.clone(), usize::from(accepted.is_some()))
        };
        loop {
            for bytes in page.batches.iter().skip(skip).take(head - position.cursor) {
                ensure!(
                    legacy || !crypto::legacy(bytes),
                    "legacy batch after scoped history"
                );
                legacy = crypto::legacy(bytes);
                remote = remote.apply(self.key.open_history(&mut position, bytes)?)?;
            }
            if position.cursor == head {
                break;
            }
            skip = 0;
            let previous_head = page.head;
            page = fetch(transport, &self.key.scope, position.cursor).await?;
            ensure!(page.head >= previous_head, "relay lost history");
            // Another device may compact while we are paging. Resume from
            // the covering snapshot only if it includes our verified prefix.
            if let Some(snapshot) =
                compaction::Snapshot::read(&self.key, &page.batches[0], position.cursor, page.head)?
            {
                ensure!(
                    page.batches.len() == 1 && snapshot.contains(position),
                    "snapshot differs from downloaded history"
                );
                position = snapshot.position();
                remote = snapshot.state;
                legacy = false;
                if position.cursor >= head {
                    break;
                }
                skip = 1;
            }
        }

        if legacy {
            return Err(migration::NeedsBinding(position).into());
        }
        let baseline = serde_json::to_vec(&remote.snapshot()?)?;
        let cleared = retry_busy(|| {
            // WAL readers do not block writers. If an edit commits while we
            // plan the merge, restart from a fresh snapshot on this worker.
            let tx = self.store.db.unchecked_transaction()?;
            if self.provisional {
                Checkpoint::init(&tx, &self.fingerprint)?;
            } else {
                Checkpoint::check_scope(&tx, &self.fingerprint)?;
            }
            ensure!(
                Checkpoint::cursor(&tx)? == cursor,
                "another worker advanced the cursor"
            );
            let cleared = match &accepted {
                Some(upload) => Store::acknowledge_in(&tx, &upload.receipts)?,
                None => 0,
            };
            if has_remote {
                let pending = Store::pending_in(&tx)?;
                if cursor == 0 && pending.is_empty() && base.rows.is_empty() {
                    Store::restore_in(&tx, remote.snapshot()?)?;
                } else {
                    let local = base.apply(pending.into_iter().map(|p| p.change))?;
                    let merged = base.resolve(&local, &remote);
                    install(&self.store, &tx, &local, &merged, &remote)?;
                }
            }
            Checkpoint::advance(&tx, position, &baseline)?;
            tx.commit()?;
            Ok(cleared)
        })?;
        self.provisional = false;
        if has_remote {
            self.store.data_version = 0;
        }
        Ok(cleared)
    }
}

fn retry_busy<T>(mut work: impl FnMut() -> Result<T>) -> Result<T> {
    for delay in [2, 5, 10, 20, 40] {
        match work() {
            Err(e) if super::is_busy(&e) => {
                std::thread::sleep(std::time::Duration::from_millis(delay))
            }
            result => return result,
        }
    }
    work()
}

async fn fetch(transport: &impl Transport, scope: &str, cursor: usize) -> Result<Page> {
    ensure!(transport.scope() == scope, "sync scope changed");
    let page = transport.fetch(cursor).await?;
    ensure!(transport.scope() == scope, "sync scope changed");
    ensure!(page.head >= cursor, "relay lost history");
    ensure!(
        i64::try_from(page.head).is_ok() && page.batches.len() <= page.head - cursor,
        "invalid sync page"
    );
    ensure!(
        page.head == cursor || !page.batches.is_empty(),
        "missing sync batches"
    );
    Ok(page)
}

// None denotes a tombstone. An absent key has never been observed.
#[derive(Clone, Default, PartialEq)]
struct State {
    rows: HashMap<Uuid, Option<PortableTodo>>,
    outline: Vec<Placement>,
}

impl State {
    fn from_snapshot(snapshot: &PortableSnapshot) -> Self {
        let mut state = Self::default();
        for t in snapshot.todos() {
            state.rows.insert(t.id, Some(t.clone()));
        }
        for &id in snapshot.deleted() {
            state.rows.insert(id, None);
        }
        state.outline = snapshot.outline().to_vec();
        state
    }

    fn snapshot(&self) -> Result<PortableSnapshot> {
        let mut todos = Vec::new();
        let mut deleted = Vec::new();
        for (&id, value) in &self.rows {
            match value {
                Some(todo) => todos.push(todo.clone()),
                None => deleted.push(id),
            }
        }
        PortableSnapshot::new(todos, self.outline.clone(), deleted)
    }

    // Only reconcile competing histories after validating each one on its own.
    fn apply(&self, changes: impl IntoIterator<Item = Change>) -> Result<Self> {
        let mut next = self.clone();
        let mut seen = HashSet::new();
        for change in changes {
            let (id, value) = match change {
                Change::Upsert(t) => (t.id, Some(t)),
                Change::Delete(id) => (id, None),
                Change::Outline(outline) => {
                    ensure!(seen.insert(None), "repeated outline in batch");
                    next.outline = outline;
                    continue;
                }
            };
            ensure!(seen.insert(Some(id)), "repeated todo in batch");
            next.rows.insert(id, value);
        }
        next.snapshot()?;
        Ok(next)
    }
}
