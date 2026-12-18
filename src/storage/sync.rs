//! Opt-in sync for a paired device. The engine owns a dedicated connection.
//! Only the transport needs to know how the remote history is stored.
mod checkpoint;
mod crypto;
mod install;
mod resolution;
mod transport;

use super::{Change, ChangeReceipt, Store};
use crate::model::portable::{Placement, PortableSnapshot, PortableTodo};
use crate::pairing::SyncKey;
use anyhow::{Result, ensure};
use checkpoint::Checkpoint;
use crypto::BatchKey;
use install::install;
use rusqlite::{Connection, Transaction, TransactionBehavior};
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
    scope: String,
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

impl SyncEngine {
    /// Enroll or resume after explicit opt-in. Pass a dedicated Store and
    /// the stable scope from the authenticated transport. Requires an existing
    /// pairing key in Keychain. Only this worker should acknowledge changes.
    pub fn open(store: Store, scope: &str) -> Result<Self> {
        Self::with_key(store, scope, &SyncKey::load()?)
    }

    pub(super) fn with_key(mut store: Store, scope: &str, key: &SyncKey) -> Result<Self> {
        ensure!(!scope.trim().is_empty(), "missing sync scope");
        Checkpoint::init(&mut store.db, &key.checkpoint_scope(scope))?;
        Ok(Self {
            store,
            key: BatchKey::from_key(key),
            scope: scope.to_owned(),
        })
    }

    /// The next position to fetch, persisted together with the local baseline.
    pub fn cursor(&self) -> Result<usize> {
        Checkpoint::cursor(&self.store.db)
    }

    #[cfg(test)]
    pub(super) fn baseline(&self) -> Result<PortableSnapshot> {
        Checkpoint::read(&self.store.db)?.base.snapshot()
    }

    /// Pull, then publish pending changes. A competing write triggers a
    /// pull and rebase. Bound work under continuous contention or local edits.
    /// On error or cancellation, a later pass resumes from durable state.
    pub async fn sync(&mut self, transport: &mut impl Transport) -> Result<SyncReport> {
        const MAX_APPENDS: usize = 8;
        let mut report = SyncReport::default();
        self.pull(transport, None).await?;
        while let Some(upload) = self.prepare()? {
            ensure!(
                report.accepted + report.conflicts < MAX_APPENDS,
                "sync is still busy, retry later"
            );
            let outcome = self.append(transport, &upload).await?;
            // A response alone never clears receipts. Observe the actual slot.
            self.pull(transport, Some((&upload, outcome))).await?;
            match outcome {
                AppendOutcome::Accepted => report.accepted += 1,
                AppendOutcome::Conflict => report.conflicts += 1,
            }
        }
        report.cursor = self.cursor()?;
        Ok(report)
    }

    #[cfg(test)]
    // Seal test fixtures at this position without advancing the checkpoint.
    pub(super) fn seal_fixture(&self, changes: &[Change]) -> Result<Vec<u8>> {
        self.key
            .seal(Checkpoint::read(&self.store.db)?.position, changes)
    }

    pub(super) fn prepare(&mut self) -> Result<Option<Upload>> {
        let tx = self
            .store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let checkpoint = Checkpoint::read(&tx)?;
        if let Some(upload) = checkpoint.upload {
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
        ensure!(transport.scope() == self.scope, "sync scope changed");
        let outcome = transport.append(upload.cursor, &upload.bytes).await?;
        ensure!(transport.scope() == self.scope, "sync scope changed");
        Ok(outcome)
    }

    pub(super) async fn pull(
        &mut self,
        transport: &impl Transport,
        expected: Option<(&Upload, AppendOutcome)>,
    ) -> Result<usize> {
        let cursor = self.cursor()?;
        let mut page = fetch(transport, &self.scope, cursor).await?;
        if let Some((upload, outcome)) = expected {
            ensure!(
                upload.cursor == cursor && !page.batches.is_empty(),
                "append is not visible"
            );
            ensure!(
                (page.batches[0] == upload.bytes) == (outcome == AppendOutcome::Accepted),
                "append result disagrees with history"
            );
        }
        if page.batches.is_empty() {
            return Ok(0);
        }

        // Pin the first observed head so a busy writer cannot keep this pull
        // running forever. Authenticate pages without holding a SQLite lock.
        let head = page.head;
        let checkpoint = Checkpoint::read(&self.store.db)?;
        let mut position = checkpoint.position;
        ensure!(
            position.cursor == cursor,
            "another worker advanced the cursor"
        );
        let mut base = checkpoint.base;
        let accepted = checkpoint
            .upload
            .filter(|upload| upload.bytes == page.batches[0]);
        if let Some(upload) = &accepted {
            base = base.apply(self.key.open(&mut position, &upload.bytes)?)?;
        }
        let has_remote = position.cursor < head;
        let mut remote = base.clone();
        let mut skip = usize::from(accepted.is_some());
        loop {
            for bytes in page.batches.iter().skip(skip).take(head - position.cursor) {
                remote = remote.apply(self.key.open(&mut position, bytes)?)?;
            }
            if position.cursor == head {
                break;
            }
            skip = 0;
            let previous_head = page.head;
            page = fetch(transport, &self.scope, position.cursor).await?;
            ensure!(page.head >= previous_head, "relay lost history");
        }

        // Read pending edits under the writer lock so edits made during the
        // download participate in the merge. A lost race clears no receipts.
        let tx = Transaction::new_unchecked(&self.store.db, TransactionBehavior::Immediate)?;
        ensure!(
            Checkpoint::cursor(&tx)? == cursor,
            "another worker advanced the cursor"
        );
        let cleared = match accepted {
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
                install(&self.store, &tx, &merged, &remote)?;
            }
        }
        Checkpoint::advance(&tx, position, &remote)?;
        tx.commit()?;
        if has_remote {
            self.store.data_version = 0;
        }
        Ok(cleared)
    }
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
