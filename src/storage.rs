use crate::model::{Key, List, Record, Subtask, Todo, TodoDraft, TodoView, Undo, trim_title};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, ErrorCode, OptionalExtension, TransactionBehavior, params};
use std::{
    collections::{HashMap, HashSet},
    env, fs,
    io::{self, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

mod changes;
mod sky;
pub use sky::{SkyDay, Star};
mod portable;
pub mod sync;

pub use changes::{Change, ChangeReceipt, PendingChange};

const SCHEMA_VERSION: i64 = 6;

pub struct Store {
    db: Connection,
    data_version: i64,
    view: TodoView,
    last_transfer: Option<Uuid>,
    // Compare against the last body this window read or wrote. A stale
    // window must never replace or clear another window's newer input.
    known_drafts: HashMap<(TodoView, bool), String>,
}

pub fn is_busy(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<rusqlite::Error>()
        .and_then(|e| e.sqlite_error_code())
        == Some(ErrorCode::DatabaseBusy)
}

pub(crate) fn data_dir() -> Result<PathBuf> {
    use crate::cloudkit::{Environment, manual};
    let delivery = env::var_os("TODOS_EXCHANGE_ID").is_some();
    if let Some(custom) = env::var_os("TODOLIST_DATA_DIR") {
        ensure!(
            !delivery,
            "Delivery tests require their own data directory."
        );
        return Ok(custom.into());
    }
    let support = env::home_dir()
        .context("No home directory")?
        .join("Library/Application Support");
    if delivery {
        let zone =
            manual::delivery_zone().context("Expected a development build and exchange UUID.")?;
        return Ok(support.join("Todos Development").join(zone));
    }
    Ok(support.join(
        if matches!(manual::environment(), Some(Environment::Development)) {
            "Todos Development"
        } else {
            "Todos"
        },
    ))
}

impl Store {
    pub fn local() -> Result<Self> {
        Self::open(&data_dir()?)
    }

    /// Script invocations target one list without changing the app's preference.
    pub fn local_for(view: TodoView) -> Result<Self> {
        let mut store = Self::local()?;
        store.view = view;
        Ok(store)
    }

    /// Use a separate worker connection to wait for the current writer.
    /// The window retries its own revision-checked transaction afterwards.
    pub fn wait_for_writer(mut self) -> Result<()> {
        self.db
            .transaction_with_behavior(TransactionBehavior::Immediate)?
            .rollback()?;
        Ok(())
    }

    pub fn local_window() -> Result<Self> {
        Self::open_window(&data_dir()?)
    }

    // Window callbacks are synchronous. Never spend the worker's five-second
    // retry budget waiting for another writer on the event loop.
    pub(crate) fn open_window(folder: &Path) -> Result<Self> {
        Self::open_with_timeout(folder, Duration::from_millis(15))
    }

    pub(crate) fn open(folder: &Path) -> Result<Self> {
        Self::open_with_timeout(folder, Duration::from_secs(5))
    }

    fn open_with_timeout(folder: &Path, lock_wait: Duration) -> Result<Self> {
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
        // A burst of durable commits from other connections can keep the
        // writer slot busy for several seconds during startup or sync.
        db.busy_timeout(lock_wait)?;
        // Two first launches may both hold read locks while switching to WAL.
        // SQLite can return BUSY immediately instead of calling the busy handler.
        let start = Instant::now();
        let mode: String = loop {
            match db.query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0)) {
                Err(e)
                    if e.sqlite_error_code() == Some(ErrorCode::DatabaseBusy)
                        && start.elapsed() < lock_wait =>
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
        if schema_version(&db)? != SCHEMA_VERSION {
            // Another process may have created the schema while we waited for the lock.
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let version = schema_version(&tx)?;
            ensure!(
                (0..=SCHEMA_VERSION).contains(&version),
                "Unsupported Todos database version {version}."
            );
            if version == 0 {
                tx.execute_batch(include_str!("schema.sql"))?;
            }
            if version < 2 {
                tx.execute_batch(include_str!("views.sql"))?;
            }
            if version < 3 {
                tx.execute_batch(include_str!("subtasks.sql"))?;
            }
            if version < 4 {
                tx.execute_batch(include_str!("drafts.sql"))?;
            }
            if version < 5 {
                tx.execute_batch(include_str!("changes.sql"))?;
            }
            if version < 6 {
                tx.execute_batch(
                    "CREATE TABLE stars (
                    view_name TEXT NOT NULL, day TEXT NOT NULL, todo_id BLOB NOT NULL,
                    PRIMARY KEY(view_name, day, todo_id)
                ) STRICT, WITHOUT ROWID;
                PRAGMA user_version=6;",
                )?;
            }
            tx.commit()?;
        }
        if sync::enrolled(&db)? && !db.table_exists(None, "sync_queue_generation")? {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            Self::track_sync_queue(&tx)?;
            tx.commit()?;
        }
        let last: String =
            db.query_row("SELECT last_view FROM preferences", [], |row| row.get(0))?;
        let view = parse_view(&last)?;
        Ok(Self {
            db,
            data_version: 0,
            view,
            last_transfer: None,
            known_drafts: HashMap::new(),
        })
    }

    pub fn view(&self) -> TodoView {
        self.view
    }

    pub fn load_drafts(&mut self, view: TodoView) -> Result<Vec<TodoDraft>> {
        let mut stmt = self
            .db
            .prepare("SELECT editing, body FROM drafts WHERE view_name=?1 ORDER BY editing DESC")?;
        let mut rows = stmt.query([view.name()])?;
        let mut drafts = Vec::new();
        self.known_drafts.retain(|&(v, _), _| v != view);
        while let Some(row) = rows.next()? {
            let editing: bool = row.get(0)?;
            let body: String = row.get(1)?;
            let draft: TodoDraft = serde_json::from_str(&body)?;
            ensure!(draft.original.is_some() == editing, "Invalid draft.");
            self.known_drafts.insert((view, editing), body);
            drafts.push(draft);
        }
        Ok(drafts)
    }

    pub fn protect_draft(&mut self, list: &List, draft: &TodoDraft) -> Result<()> {
        let editing = draft.original.is_some();
        if !draft.has_changes(list) {
            return self.discard_draft(editing);
        }
        let body = serde_json::to_string(draft)?;
        let slot = (self.view, editing);
        let changed = if let Some(previous) = self.known_drafts.get(&slot) {
            if previous == &body {
                return Ok(());
            }
            self.db.execute(
                "UPDATE drafts SET body=?3 WHERE view_name=?1 AND editing=?2 AND body=?4",
                params![self.view.name(), editing, body, previous],
            )?
        } else {
            self.db.execute(
                "INSERT INTO drafts VALUES (?1, ?2, ?3) ON CONFLICT DO NOTHING",
                params![self.view.name(), editing, body],
            )?
        };
        ensure!(
            changed == 1,
            "Another window changed this draft. Save before closing."
        );
        self.known_drafts.insert(slot, body);
        Ok(())
    }

    pub fn discard_draft(&mut self, editing: bool) -> Result<()> {
        let slot = (self.view, editing);
        if let Some(body) = self.known_drafts.get(&slot) {
            clear_draft(&self.db, self.view, editing, body)?;
            self.known_drafts.remove(&slot);
        }
        Ok(())
    }

    /// Preview a swipe without writing the preference, consuming a transfer,
    /// advancing the polling cursor, or touching either list's undo history.
    #[cfg(any(feature = "ios", test))]
    pub(crate) fn preview_other(&self, other: &List) -> Result<List> {
        let mut preview = List::new(self.read_view(self.view.other())?);
        preview.completed_expanded = other.completed_expanded;
        if let Some(id) = self.last_transfer.or_else(|| other.selected_id()) {
            preview.select_result(id);
        }
        Ok(preview)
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
            if let Undo::Transfer { keys, .. } = entry {
                for key in keys {
                    let unchanged = self.db.prepare_cached(
                        "SELECT 1 FROM todos WHERE id=?1 AND revision=?2 AND view_name=?3 AND deleted=0",
                    )?.exists(params![key.id, key.revision, view.other().name()])?;
                    if !unchanged {
                        stale.insert(key.id);
                    }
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
            "SELECT title, description, deadline, done, parent_id, position, id, revision
             FROM todos WHERE view_name = ?1 AND deleted = 0 ORDER BY position",
        )?;
        let mut rows = stmt.query([view.name()])?;
        let mut items = Vec::new();
        while let Some(row) = rows.next()? {
            items.push(Record {
                key: Key {
                    position: row.get(5)?,
                    id: row.get(6)?,
                    revision: row.get(7)?,
                },
                todo: read_todo(row)?,
            });
        }
        Ok(items)
    }

    /// The caller publishes this revision only once the transaction commits.
    pub fn write(&mut self, expected: Option<Key>, value: Option<&Todo>) -> Result<Key> {
        self.write_for(self.view, expected, value)
    }

    pub(crate) fn write_for(
        &mut self,
        view: TodoView,
        expected: Option<Key>,
        value: Option<&Todo>,
    ) -> Result<Key> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let key = write_row(&tx, view, expected, value)?;
        if value.is_none_or(|t| t.parent.is_some()) {
            check_hierarchy(&tx)?;
        }
        tx.commit()?;
        Ok(key)
    }

    pub fn nest(&mut self, list: &mut List, source: Key, parent: Key) -> Result<()> {
        let index = |key: Key| {
            list.index(key.id)
                .filter(|&i| list.items[i].key == key)
                .context("This todo changed. Try moving it again.")
        };
        let (from, to) = (index(source)?, index(parent)?);
        ensure!(
            list.can_nest(from, to),
            "Choose a different parent outside this todo’s subtasks."
        );
        let mut todo = list.items[from].todo.clone();
        todo.parent = Some(parent.id);
        // Check both ends of a drop. The parent's new revision also invalidates
        // an old transfer undo that would leave its new child in the other list.
        let target = list.items[to].todo.clone();
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let child = write_row(&tx, self.view, Some(source), Some(&todo))?;
        let parent = write_row(&tx, self.view, Some(parent), Some(&target))?;
        check_hierarchy(&tx)?;
        tx.commit()?;
        list.apply_batch(vec![(child, Some(todo)), (parent, Some(target))]);
        Ok(())
    }

    pub fn save_draft(
        &mut self,
        list: &mut List,
        draft: &TodoDraft,
        as_new: bool,
        now: chrono::NaiveDateTime,
    ) -> Result<()> {
        let original = draft
            .original
            .as_ref()
            .filter(|_| !as_new)
            .map(|origin| {
                origin
                    .unchanged(list)
                    .context("This todo changed elsewhere.")
            })
            .transpose()?;
        let deadline = draft
            .validate(now)
            .map_err(|issue| anyhow::Error::msg(issue.message()))?;
        let title = trim_title(&draft.title);
        let todo = Todo {
            title: title.into(),
            description: draft.description.trim().into(),
            deadline,
            done: original.is_some_and(|row| row.todo.done),
            parent: original
                .and_then(|row| row.todo.parent)
                .filter(|_| !draft.promote),
        };
        let mut children = draft.subtasks.clone();
        for child in &mut children {
            child.title = trim_title(&child.title).into();
            if as_new {
                child.id = None;
            }
        }
        children.extend(Subtask::pending(&draft.new_subtask));
        self.commit_details(
            list,
            original.map(|row| row.key),
            Some(todo),
            &children,
            Some(draft.original.is_some()),
        )
    }

    /// Save a todo and its direct children together. Removing a link in
    /// Details promotes the child. Deleting a todo lifts children one level.
    pub fn save_details(
        &mut self,
        list: &mut List,
        expected: Option<Key>,
        value: Option<Todo>,
        subtasks: &[Subtask],
    ) -> Result<()> {
        self.commit_details(list, expected, value, subtasks, None)
    }

    fn commit_details(
        &mut self,
        list: &mut List,
        expected: Option<Key>,
        value: Option<Todo>,
        subtasks: &[Subtask],
        draft: Option<bool>,
    ) -> Result<()> {
        let original = expected
            .map(|key| {
                list.index(key.id)
                    .map(|i| &list.items[i])
                    .filter(|r| r.key == key)
                    .context("This todo changed elsewhere.")
            })
            .transpose()?;
        let previous = original
            .map(|r| list.subtasks(r.key.id))
            .unwrap_or_default();
        if original.map(|r| &r.todo) == value.as_ref() && previous == subtasks {
            if let Some(editing) = draft {
                self.discard_draft(editing)?;
            }
            return Ok(());
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let key = write_row(&tx, self.view, expected, value.as_ref())?;
        let deleting = value.is_none();
        let mut changes = vec![(key, value)];
        let mut retained = HashSet::new();
        for draft in subtasks {
            let title = trim_title(&draft.title);
            ensure!(!title.is_empty(), "Enter a subtask title.");
            let existing = if let Some(id) = draft.id {
                ensure!(retained.insert(id), "Duplicate subtask.");
                Some(
                    list.index(id)
                        .map(|i| &list.items[i])
                        .filter(|r| r.todo.parent == Some(key.id))
                        .context("This subtask changed elsewhere.")?,
                )
            } else {
                None
            };
            let todo = Todo {
                parent: Some(key.id),
                title: title.into(),
                done: draft.done,
                ..existing.map(|r| r.todo.clone()).unwrap_or_default()
            };
            if existing.is_none_or(|r| r.todo != todo) {
                let saved = write_row(&tx, self.view, existing.map(|r| r.key), Some(&todo))?;
                changes.push((saved, Some(todo)));
            }
        }
        for child in list
            .items
            .iter()
            .filter(|r| r.todo.parent == Some(key.id) && !retained.contains(&r.key.id))
        {
            let mut todo = child.todo.clone();
            todo.parent = if deleting {
                original.and_then(|r| r.todo.parent)
            } else {
                None
            };
            let saved = write_row(&tx, self.view, Some(child.key), Some(&todo))?;
            changes.push((saved, Some(todo)));
        }
        check_hierarchy(&tx)?;
        // A crash cannot leave both the saved todo and its recovery copy.
        if let Some(editing) = draft
            && let Some(body) = self.known_drafts.get(&(self.view, editing))
        {
            clear_draft(&tx, self.view, editing, body)?;
        }
        tx.commit()?;
        if let Some(editing) = draft {
            self.known_drafts.remove(&(self.view, editing));
        }
        list.apply_batch(changes);
        Ok(())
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
        let keys: Vec<_> = list
            .branch(index)
            .iter()
            .map(|&i| list.items[i].key)
            .collect();
        let saved = self.change_view(&keys, to, None)?;
        list.apply_transfer(saved);
        self.last_transfer = Some(key.id);
        Ok(())
    }

    fn change_view(
        &mut self,
        keys: &[Key],
        to: TodoView,
        restore: Option<&[Record]>,
    ) -> Result<Vec<Key>> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut saved = Vec::new();
        for (i, key) in keys.iter().enumerate() {
            // Only the branch root is appended and detached. Descendants can
            // keep their slots since positions are global to both views.
            let position = if let Some(rows) = restore {
                Some(rows[i].key.position)
            } else {
                (i != 0).then_some(key.position)
            };
            let position = tx
                .query_row(
                    "UPDATE todos SET view_name=?1, revision=revision+1,
                 position=coalesce(?2, (SELECT max(position) + 1 FROM todos)),
                 parent_id=CASE WHEN ?7 THEN ?8 ELSE parent_id END
                 WHERE id=?3 AND revision=?4 AND position=?5 AND view_name=?6 AND deleted=0
                 RETURNING position",
                    params![
                        to.name(),
                        position,
                        key.id,
                        key.revision,
                        key.position,
                        to.other().name(),
                        i == 0,
                        restore.and_then(|rows| rows[0].todo.parent)
                    ],
                    |row| row.get(0),
                )
                .optional()?
                .context("This todo changed elsewhere. Check the latest list.")?;
            saved.push(Key {
                position,
                revision: key.revision + 1,
                ..*key
            });
        }
        check_hierarchy(&tx)?;
        tx.commit()?;
        Ok(saved)
    }

    pub fn undo(&mut self, list: &mut List) -> Result<()> {
        match list.history.last() {
            Some(Undo::Transfer { keys, before }) => {
                let saved = self.change_view(keys, self.view, Some(before))?;
                list.apply_undo(saved);
            }
            Some(Undo::Write {
                keys,
                before,
                star_day,
                ..
            }) => {
                let tx = self
                    .db
                    .transaction_with_behavior(TransactionBehavior::Immediate)?;
                let saved = keys
                    .iter()
                    .zip(before)
                    .map(|(&key, todo)| write_row(&tx, self.view, Some(key), todo.as_ref()))
                    .collect::<Result<_>>()?;
                check_hierarchy(&tx)?;
                if let Some(day) = star_day {
                    sky::set_star(
                        &tx,
                        self.view,
                        *day,
                        keys[0].id,
                        before[0].as_ref().unwrap().done,
                    )?;
                }
                tx.commit()?;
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

    pub fn export(&self, writer: impl Write) -> Result<()> {
        self.export_for(self.view, writer)
    }

    pub(crate) fn export_for(&self, view: TodoView, mut writer: impl Write) -> Result<()> {
        #[derive(serde::Serialize)]
        struct Export<'a> {
            #[serde(flatten)]
            todo: &'a Todo,
            #[serde(skip_serializing_if = "Vec::is_empty")]
            subtasks: Vec<Export<'a>>,
        }
        // A snapshot must not advance the open window's data_version cursor.
        let list = List::new(self.read_view(view)?);
        let mut branches = std::collections::HashMap::<_, Vec<Export>>::new();
        for row in list.outline().into_iter().rev() {
            let item = &list.items[row.index];
            let mut subtasks = branches.remove(&Some(item.key.id)).unwrap_or_default();
            subtasks.reverse();
            branches.entry(item.todo.parent).or_default().push(Export {
                todo: &item.todo,
                subtasks,
            });
        }
        let mut todos = branches.remove(&None).unwrap_or_default();
        todos.reverse();
        serde_json::to_writer_pretty(&mut writer, &todos)?;
        writeln!(writer)?;
        writer.flush()?;
        Ok(())
    }
}

fn parse_view(name: &str) -> Result<TodoView> {
    match name {
        "Personal" => Ok(TodoView::Personal),
        "Work" => Ok(TodoView::Work),
        _ => bail!("Unknown todo view."),
    }
}

fn read_todo(row: &rusqlite::Row<'_>) -> Result<Todo> {
    let deadline: Option<String> = row.get(2)?;
    Ok(Todo {
        title: row.get(0)?,
        description: row.get(1)?,
        deadline: deadline.as_deref().map(serde_json::from_str).transpose()?,
        done: row.get(3)?,
        parent: row.get(4)?,
    })
}

fn clear_draft(db: &Connection, view: TodoView, editing: bool, body: &str) -> Result<()> {
    db.execute(
        "DELETE FROM drafts WHERE view_name=?1 AND editing=?2 AND body=?3",
        params![view.name(), editing, body],
    )?;
    Ok(())
}

// A foreign key alone would allow tombstones, parents in the other list
// and cycles. Check the final tree under the write lock, including undo and
// changes from other windows that haven't reached the local list yet.
fn check_hierarchy(db: &Connection) -> Result<()> {
    let valid: bool = db.query_row(
        "WITH RECURSIVE visible(id, view_name) AS (
           SELECT id, view_name FROM todos WHERE deleted=0 AND parent_id IS NULL
           UNION ALL
           SELECT t.id, t.view_name FROM todos t JOIN visible p
             ON t.parent_id=p.id AND t.view_name=p.view_name WHERE t.deleted=0
         )
         SELECT (SELECT count(*) FROM visible) = (SELECT count(*) FROM todos WHERE deleted=0)",
        [],
        |row| row.get(0),
    )?;
    ensure!(
        valid,
        "The subtask hierarchy changed. Check the latest list."
    );
    Ok(())
}

fn write_row(
    db: &Connection,
    view: TodoView,
    expected: Option<Key>,
    value: Option<&Todo>,
) -> Result<Key> {
    let key = match (expected, value) {
        (None, Some(todo)) => insert(db, view, Uuid::new_v4(), todo)?,
        (None, None) => bail!("Missing todo to delete."),
        (Some(key), value) => {
            // A tombstone retains identity and ordering. The old text is
            // needed only by the in-memory undo stack.
            let empty = Todo::default();
            let todo = value.unwrap_or(&empty);
            let changed = db.execute(
                "UPDATE todos SET title=?1, description=?2, deadline=?3, done=?4,
                                      deleted=?5, parent_id=?9, revision=revision+1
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
                    view.name(),
                    todo.parent,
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
    Ok(key)
}

fn insert(db: &Connection, view: TodoView, id: Uuid, todo: &Todo) -> Result<Key> {
    let position = db.prepare_cached(
        "INSERT INTO todos (id, title, description, deadline, done, view_name, parent_id) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?.insert(params![
        id, todo.title, todo.description,
        todo.deadline.map(|d| serde_json::to_string(&d)).transpose()?, todo.done, view.name(), todo.parent,
    ])?;
    Ok(Key {
        id,
        position,
        revision: 1,
    })
}

#[cfg(test)]
mod tests;
