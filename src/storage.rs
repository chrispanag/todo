use crate::model::{Key, List, Record, Todo, TodoView, Undo};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, ErrorCode, OptionalExtension, TransactionBehavior, params};
use std::{
    collections::HashSet,
    env, fs,
    io::{self, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

pub struct Store {
    db: Connection,
    data_version: i64,
    view: TodoView,
    last_transfer: Option<Uuid>,
}

fn data_dir() -> PathBuf {
    env::var_os("TODOLIST_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            env::home_dir()
                .expect("No home directory")
                .join("Library/Application Support/Todos")
        })
}

impl Store {
    pub fn local() -> Result<Self> {
        Self::open(&data_dir())
    }

    /// Script invocations target one list without changing the app's preference.
    pub fn local_for(view: TodoView) -> Result<Self> {
        let mut store = Self::local()?;
        store.view = view;
        Ok(store)
    }

    pub(crate) fn open(folder: &Path) -> Result<Self> {
        fs::create_dir_all(folder)?;
        let path = folder.join("todos.sqlite3");
        // SQLite derives WAL and shared-memory permissions from the database.
        if let Err(error) = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            && error.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(error.into());
        }
        let mut db = Connection::open(path)?;
        db.busy_timeout(Duration::from_secs(2))?;
        // Two first launches may both hold read locks while switching to WAL.
        // SQLite can return BUSY immediately instead of calling the busy handler.
        let start = Instant::now();
        let mode: String = loop {
            match db.query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0)) {
                Err(e)
                    if e.sqlite_error_code() == Some(ErrorCode::DatabaseBusy)
                        && start.elapsed() < Duration::from_secs(2) =>
                {
                    thread::sleep(Duration::from_millis(10));
                }
                result => break result?,
            }
        };
        ensure!(
            mode == "wal",
            "Could not enable SQLite write-ahead logging."
        );
        db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL; PRAGMA fullfsync=ON;")?;
        let schema_version =
            |db: &Connection| db.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0));
        if schema_version(&db)? != 2 {
            // Another process may have created the schema while we waited for the lock.
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let version = schema_version(&tx)?;
            ensure!(
                (0..=2).contains(&version),
                "Unsupported Todos database version {version}."
            );
            if version == 0 {
                tx.execute_batch(include_str!("schema.sql"))?;
            }
            if version < 2 {
                tx.execute_batch(include_str!("views.sql"))?;
            }
            tx.commit()?;
        }
        db.busy_timeout(Duration::from_millis(500))?;
        let last: String =
            db.query_row("SELECT last_view FROM preferences", [], |row| row.get(0))?;
        let view = match last.as_str() {
            "Personal" => TodoView::Personal,
            "Work" => TodoView::Work,
            _ => bail!("Unknown todo view."),
        };
        Ok(Self {
            db,
            data_version: 0,
            view,
            last_transfer: None,
        })
    }

    pub fn view(&self) -> TodoView {
        self.view
    }

    /// Refresh the destination before exposing it. A failed read or preference
    /// write leaves the current list, undo history and polling cursor intact.
    /// Return the last arrival to reveal on the first visit after a transfer.
    pub fn switch_view(
        &mut self,
        view: TodoView,
        current: &mut List,
        other: &mut List,
    ) -> Result<Option<Uuid>> {
        if view == self.view {
            return Ok(None);
        }
        self.reload(view, other)?;
        std::mem::swap(current, other);
        Ok(self
            .last_transfer
            .take()
            .filter(|&id| current.index(id).is_some()))
    }

    pub fn refresh_if_changed(&mut self, list: &mut List) -> Result<bool> {
        if !self.changed()? {
            return Ok(false);
        }
        self.reload(self.view, list)?;
        Ok(true)
    }

    fn reload(&mut self, view: TodoView, list: &mut List) -> Result<()> {
        let version = self.version()?;
        let items = self.read_view(view)?;
        // Transferred rows are absent from this list. Check just their keys so
        // an edit in the destination invalidates the old undo chain here.
        let mut stale = HashSet::new();
        for entry in &list.history {
            if let Undo::Transfer { key, .. } = entry {
                let unchanged = self.db.prepare_cached(
                    "SELECT 1 FROM todos WHERE id=?1 AND revision=?2 AND view_name=?3 AND deleted=0",
                )?.exists(params![key.id, key.revision, view.other().name()])?;
                if !unchanged {
                    stale.insert(key.id);
                }
            }
        }
        if view != self.view {
            self.db
                .execute("UPDATE preferences SET last_view=?1", [view.name()])?;
        }
        list.refresh_with_stale_transfers(items, &stale);
        self.view = view;
        self.data_version = version;
        Ok(())
    }

    fn version(&self) -> Result<i64> {
        Ok(self
            .db
            .query_row("PRAGMA data_version", [], |row| row.get(0))?)
    }

    pub fn changed(&self) -> Result<bool> {
        Ok(self.version()? != self.data_version)
    }

    pub fn load(&mut self) -> Result<Vec<Record>> {
        // Sample before reading so a commit racing the SELECT is seen on the next poll.
        let version = self.version()?;
        let items = self.read_view(self.view)?;
        self.data_version = version;
        Ok(items)
    }

    fn read_view(&self, view: TodoView) -> Result<Vec<Record>> {
        let mut stmt = self.db.prepare(
            "SELECT position, id, revision, title, description, deadline, done
             FROM todos WHERE view_name = ?1 AND deleted = 0 ORDER BY position",
        )?;
        let mut rows = stmt.query([view.name()])?;
        let mut items = Vec::new();
        while let Some(row) = rows.next()? {
            let deadline: Option<String> = row.get(5)?;
            items.push(Record {
                key: Key {
                    position: row.get(0)?,
                    id: row.get(1)?,
                    revision: row.get(2)?,
                },
                todo: Todo {
                    title: row.get(3)?,
                    description: row.get(4)?,
                    deadline: deadline.as_deref().map(serde_json::from_str).transpose()?,
                    done: row.get(6)?,
                },
            });
        }
        Ok(items)
    }

    /// The caller publishes this revision only once the transaction commits.
    pub fn write(&mut self, expected: Option<Key>, value: Option<&Todo>) -> Result<Key> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let key = match (expected, value) {
            (None, Some(todo)) => insert(&tx, self.view, todo)?,
            (None, None) => bail!("Missing todo to delete."),
            (Some(key), value) => {
                // A tombstone retains identity and ordering. The old text is
                // needed only by the in-memory undo stack.
                let empty = Todo::default();
                let todo = value.unwrap_or(&empty);
                let changed = tx.execute(
                    "UPDATE todos SET title=?1, description=?2, deadline=?3, done=?4,
                                      deleted=?5, revision=revision+1
                     WHERE id=?6 AND revision=?7 AND view_name=?8",
                    params![
                        todo.title,
                        todo.description,
                        todo.deadline
                            .map(|d| serde_json::to_string(&d))
                            .transpose()?,
                        todo.done,
                        value.is_none(),
                        key.id,
                        key.revision,
                        self.view.name(),
                    ],
                )?;
                ensure!(
                    changed == 1,
                    "This todo changed elsewhere. Reopen it to see the latest version."
                );
                Key {
                    revision: key.revision + 1,
                    ..key
                }
            }
        };
        tx.commit()?;
        Ok(key)
    }

    /// Rotate only the affected slots. SQLite allocates positive rowids for
    /// additions, so slot zero can hold the source while its neighbors shift.
    pub fn reorder(&mut self, path: &[Key]) -> Result<Vec<Key>> {
        ensure!(path.len() >= 2, "A move needs two different rows.");
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let source = path[0];
        let conflict = "The list changed elsewhere. Try moving the todo again.";
        let reserved = tx.execute(
            "UPDATE todos SET position=0 WHERE id=?1 AND position=?2 AND revision=?3
             AND view_name=?4 AND deleted=0",
            params![
                source.id,
                source.position,
                source.revision,
                self.view.name()
            ],
        )?;
        ensure!(reserved == 1, conflict);
        let mut slot = source.position;
        let mut inverse = Vec::with_capacity(path.len());
        {
            let mut shift = tx.prepare(
                "UPDATE todos SET position=?1, revision=revision+1
                 WHERE id=?2 AND position=?3 AND revision=?4 AND view_name=?5 AND deleted=0",
            )?;
            let parked = Key {
                position: 0,
                ..source
            };
            for &key in path[1..].iter().chain([&parked]) {
                let changed = shift.execute(params![
                    slot,
                    key.id,
                    key.position,
                    key.revision,
                    self.view.name()
                ])?;
                ensure!(changed == 1, conflict);
                inverse.push(Key {
                    position: slot,
                    revision: key.revision + 1,
                    ..key
                });
                slot = key.position;
            }
        }
        tx.commit()?;
        inverse.reverse();
        Ok(inverse)
    }

    /// Move the existing row, retaining its UUID, details and completion state.
    pub fn transfer(&mut self, list: &mut List, key: Key, to: TodoView) -> Result<()> {
        ensure!(to != self.view, "This todo is already in that list.");
        let index = list
            .index(key.id)
            .filter(|&i| list.items[i].key == key)
            .context("This todo changed. Try moving it again.")?;
        let saved = self.change_view(key, to, None)?;
        list.apply_transfer(index, saved);
        self.last_transfer = Some(saved.id);
        Ok(())
    }

    fn change_view(
        &mut self,
        key: Key,
        to: TodoView,
        restore_position: Option<i64>,
    ) -> Result<Key> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Append after all occupied slots. Undo restores the original gap.
        let position = tx
            .query_row(
                "UPDATE todos SET view_name=?1, revision=revision+1,
                 position=coalesce(?2, (SELECT max(position) + 1 FROM todos))
             WHERE id=?3 AND revision=?4 AND position=?5 AND view_name=?6 AND deleted=0
             RETURNING position",
                params![
                    to.name(),
                    restore_position,
                    key.id,
                    key.revision,
                    key.position,
                    to.other().name()
                ],
                |row| row.get(0),
            )
            .optional()?
            .context("This todo changed elsewhere. Check the latest list.")?;
        tx.commit()?;
        Ok(Key {
            position,
            revision: key.revision + 1,
            ..key
        })
    }

    pub fn undo(&mut self, list: &mut List) -> Result<()> {
        match list.history.last() {
            Some(Undo::Transfer {
                key,
                original_position,
                ..
            }) => {
                let saved = self.change_view(*key, self.view, Some(*original_position))?;
                list.apply_undo(saved);
            }
            Some(Undo::Write { key, before, .. }) => {
                let saved = self.write(Some(*key), before.as_ref())?;
                list.apply_undo(saved);
            }
            Some(Undo::Move(path)) => {
                let inverse = self.reorder(path)?;
                list.apply_move(inverse, true);
            }
            None => {}
        }
        Ok(())
    }

    pub fn export(&mut self, mut writer: impl Write) -> Result<()> {
        let items = self.load()?;
        let todos: Vec<_> = items.iter().map(|record| &record.todo).collect();
        serde_json::to_writer_pretty(&mut writer, &todos)?;
        writeln!(writer)?;
        writer.flush()?;
        Ok(())
    }
}

fn insert(db: &Connection, view: TodoView, todo: &Todo) -> Result<Key> {
    let id = Uuid::new_v4();
    let position = db.prepare_cached(
        "INSERT INTO todos (id, title, description, deadline, done, view_name) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )?.insert(params![
        id, todo.title, todo.description,
        todo.deadline.map(|d| serde_json::to_string(&d)).transpose()?, todo.done, view.name(),
    ])?;
    Ok(Key {
        id,
        position,
        revision: 1,
    })
}

#[cfg(test)]
mod tests;
