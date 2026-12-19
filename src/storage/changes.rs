use super::{Store, parse_view, portable::portable_todo, read_todo};
use crate::model::portable::{Placement, PortableTodo};
use anyhow::{Result, ensure};
use rusqlite::{Transaction, TransactionBehavior, params};
use uuid::Uuid;

/// Creation, editing and undoing a deletion all send the current value
/// under the same UUID. Repeated writes collapse into a single change.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Change {
    Upsert(PortableTodo),
    Delete(Uuid),
    /// Full saved order across both lists. An empty outline clears the last item.
    Outline(Vec<Placement>),
}

/// Opaque local acknowledgement key. A restored copy of the same todo can
/// have the same UUID and revision, so receipts are scoped to one database.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ChangeReceipt {
    store_id: Uuid,
    todo_id: Option<Uuid>,
    revision: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PendingChange {
    pub change: Change,
    pub receipt: ChangeReceipt,
}

impl Store {
    // A device preference, independent of the encrypted history and queue.
    // Older enrolled databases default to automatic sync until first paused.
    pub(crate) fn sync_paused(&self) -> Result<bool> {
        if !self.db.table_exists(None, "sync_preferences")? {
            return Ok(false);
        }
        Ok(self.db.query_row(
            "SELECT paused FROM sync_preferences WHERE singleton=1",
            [],
            |row| row.get(0),
        )?)
    }

    pub fn set_sync_paused(&self, paused: bool) -> Result<()> {
        ensure!(super::sync::enrolled(&self.db)?, "Sync this device first.");
        let tx = self.db.unchecked_transaction()?;
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS sync_preferences (
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            paused INTEGER NOT NULL CHECK(paused IN (0,1))
        ) STRICT;",
        )?;
        tx.execute(
            "INSERT INTO sync_preferences VALUES(1,?1)
            ON CONFLICT(singleton) DO UPDATE SET paused=excluded.paused",
            [paused],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn automatic_pending(&self) -> Result<Option<bool>> {
        match self.sync_pending()? {
            Some(pending) if !self.sync_paused()? => Ok(Some(pending)),
            _ => Ok(None),
        }
    }

    // Install only for enrolled stores. Existing v5 databases can add the
    // counter without rewriting the queue or changing receipt revisions.
    pub(super) fn track_sync_queue(tx: &Transaction<'_>) -> Result<()> {
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS sync_queue_generation (
                singleton INTEGER PRIMARY KEY CHECK(singleton=1),
                generation INTEGER NOT NULL
             ) STRICT;
             INSERT OR IGNORE INTO sync_queue_generation VALUES(1,0);
             CREATE TRIGGER IF NOT EXISTS queue_insert AFTER INSERT ON pending_changes BEGIN
                UPDATE sync_queue_generation SET generation=generation+1;
             END;
             CREATE TRIGGER IF NOT EXISTS queue_revision AFTER UPDATE ON pending_changes BEGIN
                UPDATE sync_queue_generation SET generation=generation+1;
             END;
             CREATE TRIGGER IF NOT EXISTS queue_delete AFTER DELETE ON pending_changes BEGIN
                UPDATE sync_queue_generation SET generation=generation+1;
             END;",
        )?;
        Ok(())
    }

    // One row per table, regardless of queue size. Drafts and preferences
    // never touch either counter. Read both in the same SQLite snapshot.
    pub(crate) fn sync_stamp(&self) -> Result<(i64, i64)> {
        Ok(self.db.query_row(
            "SELECT CASE WHEN outline_pending THEN outline_revision ELSE 0 END, generation
             FROM change_tracking CROSS JOIN sync_queue_generation",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?)
    }

    pub(crate) fn sync_counts(&self) -> Result<(i64, i64)> {
        Ok(self.db.query_row(
            "SELECT (SELECT count(*) FROM pending_changes) + outline_pending,
                    (SELECT count(*) FROM todos WHERE deleted=0 AND title LIKE '% (conflict copy)')
             FROM change_tracking WHERE singleton=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?)
    }

    // None means there is no opted-in history. Check the durable queue
    // without materializing any titles, drafts or the baseline snapshot.
    pub(crate) fn sync_pending(&self) -> Result<Option<bool>> {
        if !super::sync::enrolled(&self.db)? {
            return Ok(None);
        }
        Ok(Some(self.db.query_row(
            "SELECT outline_pending OR EXISTS(SELECT 1 FROM pending_changes)
             OR EXISTS(SELECT 1 FROM sync_checkpoint WHERE batch IS NOT NULL)
             FROM change_tracking WHERE singleton=1",
            [],
            |r| r.get(0),
        )?))
    }

    /// Read content, deletion markers and the optional outline at the same
    /// point in time. No transaction stays open while a caller sends them.
    /// Reading does not consume any changes or advance the UI polling cursor.
    pub fn pending_changes(&self) -> Result<Vec<PendingChange>> {
        let tx = self.db.unchecked_transaction()?;
        let changes = Self::pending_in(&tx)?;
        tx.commit()?;
        Ok(changes)
    }

    pub(super) fn pending_in(tx: &Transaction<'_>) -> Result<Vec<PendingChange>> {
        let (store_id, revision, outline_pending): (Uuid, i64, bool) = tx.query_row(
            "SELECT store_id, outline_revision, outline_pending FROM change_tracking",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        let mut changes = Vec::new();
        {
            let mut stmt = tx.prepare(
                "SELECT t.title, t.description, t.deadline, t.done, t.parent_id,
                        p.todo_id, p.revision, t.deleted
                 FROM pending_changes p JOIN todos t ON t.id = p.todo_id
                 ORDER BY p.todo_id",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let id = row.get(5)?;
                let change = if row.get::<_, bool>(7)? {
                    Change::Delete(id)
                } else {
                    Change::Upsert(portable_todo(id, read_todo(row)?))
                };
                changes.push(PendingChange {
                    change,
                    receipt: ChangeReceipt {
                        store_id,
                        todo_id: Some(id),
                        revision: row.get(6)?,
                    },
                });
            }
        }
        if outline_pending {
            let mut stmt = tx.prepare(
                "SELECT id, view_name, parent_id FROM todos WHERE deleted = 0 ORDER BY position",
            )?;
            let mut rows = stmt.query([])?;
            let mut outline = Vec::new();
            while let Some(row) = rows.next()? {
                outline.push(Placement {
                    id: row.get(0)?,
                    view: parse_view(row.get_ref(1)?.as_str()?)?,
                    parent: row.get(2)?,
                });
            }
            changes.push(PendingChange {
                change: Change::Outline(outline),
                receipt: ChangeReceipt {
                    store_id,
                    todo_id: None,
                    revision,
                },
            });
        }
        Ok(changes)
    }

    /// Pass only receipts for successful writes. A stale or repeated receipt
    /// clears nothing. Return the number of pending records actually cleared.
    /// Once enrolled, the sync engine owns the queue and its acknowledgements.
    pub fn acknowledge_changes(&mut self, receipts: &[ChangeReceipt]) -> Result<usize> {
        if receipts.is_empty() {
            return Ok(0);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure!(!super::sync::enrolled(&tx)?, "Sync owns this change queue.");
        let cleared = Self::acknowledge_in(&tx, receipts)?;
        tx.commit()?;
        Ok(cleared)
    }

    pub(super) fn acknowledge_in(
        tx: &Transaction<'_>,
        receipts: &[ChangeReceipt],
    ) -> Result<usize> {
        let store_id: Uuid =
            tx.query_row("SELECT store_id FROM change_tracking", [], |row| row.get(0))?;
        let mut cleared = 0;
        {
            let mut clear_todo =
                tx.prepare("DELETE FROM pending_changes WHERE todo_id = ?1 AND revision = ?2")?;
            for receipt in receipts {
                ensure!(
                    receipt.store_id == store_id,
                    "Change receipt belongs to a different database."
                );
                cleared += match receipt.todo_id {
                    Some(id) => clear_todo.execute(params![id, receipt.revision])?,
                    None => tx.execute(
                        "UPDATE change_tracking SET outline_pending = 0
                         WHERE outline_pending = 1 AND outline_revision = ?1",
                        [receipt.revision],
                    )?,
                };
            }
        }
        Ok(cleared)
    }
}
