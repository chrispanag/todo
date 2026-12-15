use crate::model::{Key, List, Record, Todo, Undo};
use anyhow::{Result, bail, ensure};
use rusqlite::{Connection, ErrorCode, TransactionBehavior, params};
use std::{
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
        if schema_version(&db)? != 1 {
            // Another process may have created the schema while we waited for the lock.
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            match schema_version(&tx)? {
                0 => tx.execute_batch(include_str!("schema.sql"))?,
                1 => {}
                other => bail!("Unsupported Todos database version {other}."),
            }
            tx.commit()?;
        }
        db.busy_timeout(Duration::from_millis(500))?;
        Ok(Self {
            db,
            data_version: 0,
        })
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
        let mut stmt = self.db.prepare(
            "SELECT position, id, revision, title, description, deadline, done
             FROM todos WHERE deleted = 0 ORDER BY position",
        )?;
        let mut rows = stmt.query([])?;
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
        self.data_version = version;
        Ok(items)
    }

    /// The caller publishes this revision only once the transaction commits.
    pub fn write(&mut self, expected: Option<Key>, value: Option<&Todo>) -> Result<Key> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let key = match (expected, value) {
            (None, Some(todo)) => insert(&tx, todo)?,
            (None, None) => bail!("Missing todo to delete."),
            (Some(key), value) => {
                // A tombstone retains identity and ordering. The old text is
                // needed only by the in-memory undo stack.
                let empty = Todo::default();
                let todo = value.unwrap_or(&empty);
                let changed = tx.execute(
                    "UPDATE todos SET title=?1, description=?2, deadline=?3, done=?4,
                                      deleted=?5, revision=revision+1
                     WHERE id=?6 AND revision=?7",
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
            "UPDATE todos SET position=0 WHERE id=?1 AND position=?2 AND revision=?3 AND deleted=0",
            params![source.id, source.position, source.revision],
        )?;
        ensure!(reserved == 1, conflict);
        let mut slot = source.position;
        let mut inverse = Vec::with_capacity(path.len());
        {
            let mut shift = tx.prepare(
                "UPDATE todos SET position=?1, revision=revision+1
                 WHERE id=?2 AND position=?3 AND revision=?4 AND deleted=0",
            )?;
            let parked = Key {
                position: 0,
                ..source
            };
            for &key in path[1..].iter().chain([&parked]) {
                let changed = shift.execute(params![slot, key.id, key.position, key.revision])?;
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

    pub fn undo(&mut self, list: &mut List) -> Result<()> {
        match list.history.last() {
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

fn insert(db: &Connection, todo: &Todo) -> Result<Key> {
    let id = Uuid::new_v4();
    let position = db.prepare_cached(
        "INSERT INTO todos (id, title, description, deadline, done) VALUES (?1, ?2, ?3, ?4, ?5)",
    )?.insert(params![
        id, todo.title, todo.description,
        todo.deadline.map(|d| serde_json::to_string(&d)).transpose()?, todo.done,
    ])?;
    Ok(Key {
        id,
        position,
        revision: 1,
    })
}

#[cfg(test)]
mod tests;
