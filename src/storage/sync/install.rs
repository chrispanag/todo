use super::State;
use crate::storage::{Store, check_hierarchy, insert};
use anyhow::{Result, ensure};
use rusqlite::{OptionalExtension, Transaction, params};

// Keep exactly the changes still needed relative to the relay, including
// new conflict copies. Commit their receipts and the resolved rows together.
pub(super) fn install(
    store: &Store,
    tx: &Transaction<'_>,
    merged: &State,
    remote: &State,
) -> Result<()> {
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
