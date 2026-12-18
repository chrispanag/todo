//! Test-only transport. The relay can compare and append opaque batches. It
//! never sees SQLite receipts, interprets a todo or decides which edit wins.
use super::*;
use crate::model::portable::{Placement, PortableSnapshot, PortableTodo};
use tempfile::TempDir;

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

pub(super) struct Upload {
    pub cursor: usize,
    pub bytes: Vec<u8>,
    receipts: Vec<ChangeReceipt>,
}

pub(super) struct Device {
    pub store: Store,
    pub dir: TempDir,
    pub cursor: usize,
    base: State,
}

impl Device {
    pub fn new() -> Result<Self> {
        let dir = tempdir()?;
        Ok(Self {
            store: Store::open(dir.path())?,
            dir,
            cursor: 0,
            base: State::default(),
        })
    }

    pub fn prepare(&self) -> Result<Option<Upload>> {
        let (changes, receipts): (Vec<_>, Vec<_>) = self
            .store
            .pending_changes()?
            .into_iter()
            .map(|p| (p.change, p.receipt))
            .unzip();
        if changes.is_empty() {
            return Ok(None);
        }
        Ok(Some(Upload {
            cursor: self.cursor,
            bytes: serde_json::to_vec(&changes)?,
            receipts,
        }))
    }

    pub fn send(&mut self, relay: &mut Relay, upload: &Upload) -> Result<usize> {
        ensure!(upload.cursor == self.cursor, "stale upload");
        let next = self.base.replay(&upload.bytes)?;
        // Both devices may have made exactly the same edit while offline.
        if next == self.base {
            return self.store.acknowledge_changes(&upload.receipts);
        }
        relay.append(self.cursor, &upload.bytes)?;
        let cleared = self.store.acknowledge_changes(&upload.receipts)?;
        self.base = next;
        self.cursor += 1;
        Ok(cleared)
    }

    pub fn pull(&mut self, relay: &Relay) -> Result<()> {
        let batches = relay
            .batches
            .get(self.cursor..)
            .context("relay lost history")?;
        if batches.is_empty() {
            return Ok(());
        }
        let mut remote = self.base.clone();
        for bytes in batches {
            remote = remote.replay(bytes)?;
        }
        let version = self.store.version()?;
        let pending = self.store.pending_changes()?;
        let mut merged = remote.clone();
        for p in &pending {
            merged.merge(&self.base, p.change.clone())?;
        }
        if self.cursor == 0 && pending.is_empty() {
            self.store.restore_portable_snapshot(merged.snapshot()?)?;
        } else {
            install(&mut self.store, version, merged.snapshot()?, &pending)?;
        }
        self.cursor = relay.batches.len();
        self.base = remote;
        Ok(())
    }

    pub fn sync(&mut self, relay: &mut Relay) -> Result<()> {
        self.pull(relay)?;
        if let Some(upload) = self.prepare()? {
            self.send(relay, &upload)?;
        }
        assert_eq!(self.store.portable_snapshot()?, self.base.snapshot()?);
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

    fn replay(&self, bytes: &[u8]) -> Result<Self> {
        let mut next = self.clone();
        for change in serde_json::from_slice::<Vec<Change>>(bytes)? {
            next.merge(self, change)?;
        }
        // Validate content and placement together, at the batch boundary.
        next.snapshot()?;
        Ok(next)
    }

    fn merge(&mut self, base: &Self, change: Change) -> Result<()> {
        let (id, value) = match change {
            Change::Upsert(todo) => (todo.id, Some(todo)),
            Change::Delete(id) => (id, None),
            Change::Outline(local) => {
                if self.outline == base.outline || self.outline == local {
                    self.outline = local;
                } else {
                    // Independent appends keep relay order, then local order.
                    ensure!(
                        self.outline.starts_with(&base.outline) && local.starts_with(&base.outline),
                        "outline conflict"
                    );
                    self.outline.extend_from_slice(&local[base.outline.len()..]);
                }
                return Ok(());
            }
        };
        let current = self.rows.get(&id);
        ensure!(
            current == base.rows.get(&id) || current == Some(&value),
            "todo conflict: {id}"
        );
        self.rows.insert(id, value);
        Ok(())
    }
}

// Exercise real SQLite triggers. Keep local drafts, preferences, revisions and
// queued edits intact. Suppress only the queue entries created by this pull.
fn install(
    store: &mut Store,
    version: i64,
    snapshot: PortableSnapshot,
    pending: &[PendingChange],
) -> Result<()> {
    let tx = rusqlite::Transaction::new_unchecked(&store.db, TransactionBehavior::Immediate)?;
    ensure!(store.version()? == version, "local writer raced pull");
    let mut dirty = HashSet::new();
    let mut outline_pending = false;
    for p in pending {
        match &p.change {
            Change::Upsert(t) => {
                dirty.insert(t.id);
            }
            Change::Delete(id) => {
                dirty.insert(*id);
            }
            Change::Outline(_) => outline_pending = true,
        }
    }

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
            insert(&tx, view, id, &todo)?;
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
    check_hierarchy(&tx)?;
    ensure!(
        store.portable_snapshot()? == snapshot,
        "pull did not reproduce snapshot"
    );
    for id in snapshot
        .deleted()
        .iter()
        .copied()
        .chain(snapshot.todos().iter().map(|t| t.id))
    {
        if !dirty.contains(&id) {
            tx.execute("DELETE FROM pending_changes WHERE todo_id=?1", [id])?;
        }
    }
    if !outline_pending {
        tx.execute("UPDATE change_tracking SET outline_pending=0", [])?;
    }
    tx.commit()?;
    store.data_version = 0;
    Ok(())
}
