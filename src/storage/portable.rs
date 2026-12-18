use super::{Store, check_hierarchy, insert, parse_view, read_todo};
use crate::model::{
    Todo,
    portable::{Placement, PortableSnapshot, PortableTodo},
};
use anyhow::{Result, ensure};
use rusqlite::{Transaction, TransactionBehavior};
use uuid::Uuid;

pub(super) fn portable_todo(id: Uuid, todo: Todo) -> PortableTodo {
    PortableTodo {
        id,
        title: todo.title,
        description: todo.description,
        deadline: todo.deadline,
        done: todo.done,
    }
}

impl Store {
    /// Read both lists and tombstones in one SQLite snapshot, without switching
    /// views or advancing the window's change cursor.
    pub fn portable_snapshot(&self) -> Result<PortableSnapshot> {
        let mut stmt = self.db.prepare(
            "SELECT title, description, deadline, done, parent_id, id, view_name, deleted
             FROM todos ORDER BY position",
        )?;
        let mut rows = stmt.query([])?;
        let mut todos = Vec::new();
        let mut outline = Vec::new();
        let mut deleted = Vec::new();
        while let Some(row) = rows.next()? {
            let id = row.get(5)?;
            if row.get::<_, bool>(7)? {
                deleted.push(id);
                continue;
            }
            let todo = read_todo(row)?;
            outline.push(Placement {
                id,
                view: parse_view(row.get_ref(6)?.as_str()?)?,
                parent: todo.parent,
            });
            todos.push(portable_todo(id, todo));
        }
        PortableSnapshot::new(todos, outline, deleted)
    }

    /// Install a validated baseline in an empty store before sync enrollment. Existing drafts and
    /// preferences stay local. Restored rows start at revision 1 with no edits
    /// pending upload. Callers with an open list can use refresh_if_changed.
    pub fn restore_portable_snapshot(&mut self, snapshot: PortableSnapshot) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure!(!super::sync::enrolled(&tx)?, "Sync owns this baseline.");
        let changed = Self::restore_in(&tx, snapshot)?;
        tx.commit()?;
        // PRAGMA data_version only observes commits from other connections.
        if changed {
            self.data_version = 0;
        }
        Ok(())
    }

    pub(super) fn restore_in(tx: &Transaction<'_>, snapshot: PortableSnapshot) -> Result<bool> {
        // Check both lists and tombstones under the same lock as the inserts.
        // A window or shortcut could have added a todo since the last poll.
        let occupied: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM todos) OR EXISTS(SELECT 1 FROM pending_changes)
                    OR outline_pending FROM change_tracking",
            [],
            |row| row.get(0),
        )?;
        ensure!(
            !occupied,
            "Restoring a snapshot requires an empty todo database."
        );
        if snapshot.todos().is_empty() && snapshot.deleted().is_empty() {
            return Ok(false);
        }

        // Tombstones carry only an ID. The default view is immaterial for
        // these hidden rows, which have no local undo history.
        {
            let mut tombstone = tx.prepare(
                "INSERT INTO todos(id, title, description, done, deleted) VALUES (?1, '', '', 0, 1)",
            )?;
            for id in snapshot.deleted() {
                tombstone.insert([id])?;
            }
        }

        // Insert in saved order even when a child precedes its parent. SQLite
        // re-enables immediate checking at the end of this transaction.
        tx.execute_batch("PRAGMA defer_foreign_keys=ON;")?;
        for (view, id, todo) in snapshot.into_live_rows() {
            insert(tx, view, id, &todo)?;
        }
        check_hierarchy(tx)?;
        // The queue was empty under the write lock. These entries all came
        // from the insert trigger above and belong to the restored baseline.
        tx.execute("DELETE FROM pending_changes", [])?;
        tx.execute("UPDATE change_tracking SET outline_pending = 0", [])?;
        Ok(true)
    }
}
