//! Test-only transport. The relay can compare and append opaque batches. It
//! never sees SQLite receipts, interprets a todo or decides which edit wins.
use super::*;
use crate::model::portable::{Placement, PortableSnapshot, PortableTodo};
use tempfile::TempDir;

mod checkpoint;
mod crypto;
mod resolution;

use checkpoint::Checkpoint;
use crypto::BatchKey;
use rusqlite::Transaction;

#[derive(Default)]
pub(super) struct Relay {
    pub batches: Vec<Vec<u8>>,
}

impl Relay {
    pub fn append(&mut self, cursor: usize, bytes: &[u8]) -> Result<()> {
        if cursor == self.batches.len() {
            self.batches.push(bytes.to_vec());
        } else {
            // A retry after a lost response must match the original write.
            ensure!(
                self.batches.get(cursor).map(Vec::as_slice) == Some(bytes),
                "pull first"
            );
        }
        Ok(())
    }
}

#[derive(Debug, PartialEq)]
pub(super) struct Upload {
    pub cursor: usize,
    pub bytes: Vec<u8>,
    receipts: Vec<ChangeReceipt>,
}

pub(super) struct Device {
    pub store: Store,
    dir: TempDir,
    key: BatchKey,
}

impl Device {
    pub fn pair() -> Result<(Self, Self, Relay)> {
        let key = BatchKey::from_key(&crate::pairing::SyncKey::generate()?);
        Ok((Self::new(key.clone())?, Self::new(key)?, Relay::default()))
    }

    fn new(key: BatchKey) -> Result<Self> {
        let dir = tempdir()?;
        let mut store = Store::open(dir.path())?;
        Checkpoint::init(&mut store.db)?;
        Ok(Self { store, dir, key })
    }

    // Model a key provisioned outside the app database surviving a restart.
    pub fn restart(self) -> Result<Self> {
        let Self { store, dir, key } = self;
        drop(store);
        let store = Store::open(dir.path())?;
        Ok(Self { store, dir, key })
    }

    pub fn cursor(&self) -> Result<usize> {
        let n: i64 = self.store.db.query_row(
            "SELECT cursor FROM sync_checkpoint WHERE singleton=1",
            [],
            |r| r.get(0),
        )?;
        Ok(usize::try_from(n)?)
    }

    // Seal test fixtures at this position without advancing the checkpoint.
    pub fn seal_fixture(&self, changes: &[Change]) -> Result<Vec<u8>> {
        self.key
            .seal(Checkpoint::read(&self.store.db)?.position, changes)
    }

    pub fn prepare(&mut self) -> Result<Option<Upload>> {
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

    pub fn send(&mut self, relay: &mut Relay, upload: &Upload) -> Result<usize> {
        let checkpoint = Checkpoint::read(&self.store.db)?;
        ensure!(checkpoint.upload.as_ref() == Some(upload), "stale upload");
        // Authenticate a recovered outbox entry before forwarding it.
        let mut position = checkpoint.position;
        checkpoint
            .base
            .apply(self.key.open(&mut position, &upload.bytes)?)?;
        // No SQLite transaction spans the network boundary. A successful
        // reply and recovery after a lost reply use the same pull path.
        relay.append(upload.cursor, &upload.bytes)?;
        self.pull(relay)
    }

    pub fn pull(&mut self, relay: &Relay) -> Result<usize> {
        let cursor = self.cursor()?;
        let mut batches = relay.batches.get(cursor..).context("relay lost history")?;
        if batches.is_empty() {
            return Ok(0);
        }
        let tx = Transaction::new_unchecked(&self.store.db, TransactionBehavior::Immediate)?;
        let checkpoint = Checkpoint::read(&tx)?;
        ensure!(
            checkpoint.position.cursor == cursor,
            "another worker advanced the cursor"
        );
        let mut position = checkpoint.position;
        let mut base = checkpoint.base;
        let mut cleared = 0;
        // The relay is append-only. A different batch at the reserved slot
        // proves this upload lost the race. Rebase the latest pending rows
        // without acknowledging any of the rejected receipts.
        if let Some(upload) = checkpoint.upload
            && upload.bytes == batches[0]
        {
            base = base.apply(self.key.open(&mut position, &upload.bytes)?)?;
            cleared = Store::acknowledge_in(&tx, &upload.receipts)?;
            batches = &batches[1..];
        }
        let mut remote = base.clone();
        for bytes in batches {
            remote = remote.apply(self.key.open(&mut position, bytes)?)?;
        }
        if !batches.is_empty() {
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
        if !batches.is_empty() {
            self.store.data_version = 0;
        }
        Ok(cleared)
    }

    pub fn sync(&mut self, relay: &mut Relay) -> Result<()> {
        self.pull(relay)?;
        // An older staged batch may be followed by edits made while offline.
        while let Some(upload) = self.prepare()? {
            self.send(relay, &upload)?;
        }
        let checkpoint = Checkpoint::read(&self.store.db)?;
        assert_eq!(self.store.portable_snapshot()?, checkpoint.base.snapshot()?);
        Ok(())
    }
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

// Keep exactly the changes still needed relative to the relay, including
// new conflict copies. Commit their receipts and the resolved rows together.
fn install(store: &Store, tx: &Transaction<'_>, merged: &State, remote: &State) -> Result<()> {
    let snapshot = merged.snapshot()?;
    tx.execute_batch("PRAGMA defer_foreign_keys=ON;")?;
    for id in snapshot.deleted() {
        tx.execute(
            "INSERT INTO todos(id,title,description,done,deleted) VALUES(?1,'','',0,1)
             ON CONFLICT(id) DO UPDATE SET title='',description='',done=0,deadline=NULL,
                parent_id=NULL,deleted=1,revision=revision+1 WHERE deleted=0",
            [id],
        )?;
    }
    // Keep an existing slot whenever it follows the preceding live row.
    // Append out-of-order rows above all occupied slots, including tombstones.
    let mut high: i64 = tx.query_row("SELECT coalesce(max(position),0) FROM todos", [], |r| {
        r.get(0)
    })?;
    let mut last = 0;
    for (view, id, todo) in snapshot.clone().into_live_rows() {
        let slot: Option<i64> = tx
            .query_row("SELECT position FROM todos WHERE id=?1", [id], |r| r.get(0))
            .optional()?;
        last = slot.filter(|&s| s > last).unwrap_or_else(|| {
            high += 1;
            high
        });
        if slot.is_none() {
            insert(tx, view, id, &todo)?;
        } else {
            tx.execute(
                "UPDATE todos SET position=?2,title=?3,description=?4,deadline=?5,done=?6,
                    view_name=?7,parent_id=?8,deleted=0,revision=revision+1
                 WHERE id=?1 AND (position,title,description,deadline,done,view_name,parent_id,deleted)
                    IS NOT (?2,?3,?4,?5,?6,?7,?8,0)",
                params![id,last,todo.title,todo.description,
                    todo.deadline.map(|d| serde_json::to_string(&d)).transpose()?,
                    todo.done,view.name(),todo.parent],
            )?;
        }
    }
    check_hierarchy(tx)?;
    ensure!(
        store.portable_snapshot()? == snapshot,
        "pull did not reproduce snapshot"
    );
    for (id, value) in &merged.rows {
        if remote.rows.get(id) == Some(value) {
            tx.execute("DELETE FROM pending_changes WHERE todo_id=?1", [id])?;
        }
    }
    tx.execute(
        "UPDATE change_tracking SET outline_pending=?1",
        [snapshot.outline() != remote.outline],
    )?;
    Ok(())
}

#[test]
fn paired_keys_exchange_encrypted_changes_both_ways() -> Result<()> {
    use crate::pairing::{SyncKey, unwrap_invitation, wrap};
    let mac_key = SyncKey::generate()?;
    let invite = wrap(&mac_key, 1000)?;
    let phone_key = unwrap_invitation(&invite.qr, &invite.code, 1001)?;
    let mut phone = Device::new(BatchKey::from_key(&phone_key))?;
    let mut mac = Device::new(BatchKey::from_key(&mac_key))?;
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
