use super::*;
use crate::model::Deadline;
use std::{collections::HashSet, sync::Barrier, thread};
use tempfile::tempdir;

mod changes;
mod portable;
mod sync;

fn todo(title: &str) -> Todo {
    Todo {
        title: title.into(),
        ..Todo::default()
    }
}

fn pending(store: &Store, id: Uuid) -> i64 {
    store
        .db
        .query_row(
            "SELECT revision FROM pending_changes WHERE todo_id=?1",
            [id],
            |r| r.get(0),
        )
        .unwrap()
}

#[test]
fn sqlite_round_trip_and_export_preserve_duplicates_order_and_deadlines() -> Result<()> {
    let dir = tempdir()?;
    let timed = Todo {
        title: "Αγορά καφέ".into(),
        parent: None,
        description: "First line\nSecond line".into(),
        deadline: Some(Deadline::At("2026-12-31T12:05:00".parse()?)),
        done: true,
    };
    let day = Todo {
        deadline: Some(Deadline::Day("2027-01-01".parse()?)),
        ..todo("day")
    };
    let data = [timed.clone(), day, timed, todo("no deadline")];
    let mut store = Store::open(dir.path())?;
    assert!(store.load()?.is_empty());
    for todo in &data {
        store.write(None, Some(todo))?;
    }
    let rows = store.load()?;
    assert!(rows.iter().map(|r| &r.todo).eq(&data));
    assert_ne!(rows[0].key.id, rows[2].key.id);
    for row in &rows {
        assert_eq!(pending(&store, row.key.id), 1);
    }
    drop(store);
    let mut reopened = Store::open(dir.path())?;
    assert_eq!(reopened.load()?, rows);
    let mut export = Vec::new();
    reopened.export(&mut export)?;
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&export)?,
        serde_json::to_value(&data)?
    );
    for row in rows {
        reopened.write(Some(row.key), None)?;
    }
    drop(reopened);
    assert!(Store::open(dir.path())?.load()?.is_empty());
    Ok(())
}

#[test]
fn v1_todos_keep_their_keys_and_pending_revisions_in_personal() -> Result<()> {
    let dir = tempdir()?;
    let db = Connection::open(dir.path().join("todos.sqlite3"))?;
    db.execute_batch(include_str!("../schema.sql"))?;
    let id = Uuid::new_v4();
    db.execute(
        "INSERT INTO todos(position, id, revision, title, description, done)
         VALUES(8, ?1, 3, 'Tickets', 'Evening train', 1)",
        [id],
    )?;
    drop(db);

    let mut store = Store::open(dir.path())?;
    assert_eq!(store.view(), TodoView::Personal);
    let mut list = List::new(store.load()?);
    assert_eq!(list.items.len(), 1);
    assert_eq!(
        list.items[0].key,
        Key {
            id,
            position: 8,
            revision: 3
        }
    );
    assert!(list.items[0].todo.done);
    assert_eq!(list.items[0].todo.description, "Evening train");
    assert_eq!(pending(&store, id), 3);
    let mut other = List::default();
    store.switch_view(TodoView::Work, &mut list, &mut other)?;
    assert!(list.items.is_empty());
    assert_eq!(Store::open(dir.path())?.view(), TodoView::Work);
    Ok(())
}

#[test]
fn v2_migration_keeps_work_todos_and_preferences() -> Result<()> {
    let dir = tempdir()?;
    let db = Connection::open(dir.path().join("todos.sqlite3"))?;
    db.execute_batch(include_str!("../schema.sql"))?;
    db.execute_batch(include_str!("../views.sql"))?;
    db.execute("UPDATE preferences SET last_view='Work'", [])?;
    let id = Uuid::new_v4();
    db.execute(
        "INSERT INTO todos (id, revision, title, description, done, view_name)
         VALUES (?1, 5, 'Notes', 'From the client', 0, 'Work')",
        [id],
    )?;
    drop(db);
    let mut store = Store::open(dir.path())?;
    assert_eq!(store.view(), TodoView::Work);
    let items = store.load()?;
    assert_eq!(items[0].key.id, id);
    assert_eq!(items[0].todo.parent, None);
    assert_eq!(items[0].todo.description, "From the client");
    assert_eq!(pending(&store, id), 5);
    Ok(())
}

#[test]
fn v3_migration_and_relaunch_keep_drafts_separate_from_saved_data() -> Result<()> {
    let dir = tempdir()?;
    let db = Connection::open(dir.path().join("todos.sqlite3"))?;
    db.execute_batch(include_str!("../schema.sql"))?;
    db.execute_batch(include_str!("../views.sql"))?;
    db.execute_batch(include_str!("../subtasks.sql"))?;
    let id = Uuid::new_v4();
    db.execute(
        "INSERT INTO todos(id, revision, title, description, done) VALUES (?1, 7, 'Trip', '', 0)",
        [id],
    )?;
    drop(db);

    let mut store = Store::open(dir.path())?;
    let mut list = List::new(store.load()?);
    let mut other = List::default();
    let quick = TodoDraft {
        quick: true,
        title: "  Αγορά καφέ ☕️ ".into(),
        ..TodoDraft::default()
    };
    store.protect_draft(&list, &quick)?;
    let mut edit = TodoDraft::edit(&list, &list.items[0]);
    edit.title.clear();
    edit.description = " First line\nSecond line ".into();
    edit.deadline = "tomor".into();
    edit.subtasks.push(Subtask {
        done: true,
        ..subtask("Pack")
    });
    edit.new_subtask = " Book hotel ".into();
    store.protect_draft(&list, &edit)?;
    assert!(list.history.is_empty());
    store.switch_view(TodoView::Work, &mut list, &mut other)?;
    let work = TodoDraft {
        description: "Notes without a title".into(),
        ..TodoDraft::default()
    };
    store.protect_draft(&list, &work)?;
    drop(store);

    let mut store = Store::open(dir.path())?;
    assert_eq!(store.view(), TodoView::Work);
    assert!(store.load()?.is_empty());
    assert_eq!(store.load_drafts(TodoView::Work)?, [work]);
    store.discard_draft(false)?;
    store.switch_view(TodoView::Personal, &mut list, &mut other)?;
    assert_eq!(
        store.load_drafts(TodoView::Personal)?,
        [edit.clone(), quick.clone()]
    );
    assert_eq!(list.open_count(), 1);
    assert!(
        crate::model::SearchResults::new(&list, "Second line", None)
            .hits
            .is_empty()
    );
    assert_eq!(pending(&store, id), 7);
    assert_eq!(
        store
            .db
            .query_row("SELECT count(*) FROM pending_changes", [], |r| r
                .get::<_, i64>(0))?,
        1
    );
    let mut export = Vec::new();
    store.export(&mut export)?;
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&export)?,
        serde_json::json!([todo("Trip")])
    );

    let now = "2026-12-16T12:00:00".parse()?;
    assert!(store.save_draft(&mut list, &edit, false, now).is_err());
    edit.title = "Holiday".into();
    assert!(store.save_draft(&mut list, &edit, false, now).is_err());
    edit.deadline.clear();
    store.save_draft(&mut list, &edit, false, now)?;
    assert_eq!(list.items[0].key.id, id);
    assert_eq!(list.items[0].todo.description, "First line\nSecond line");
    assert!(list.items[1].todo.done);
    assert_eq!(list.items[2].todo.title, "Book hotel");
    assert_eq!(list.history.len(), 1);
    store.undo(&mut list)?;
    assert_eq!(list.items[0].todo, todo("Trip"));
    let mut reopened = Store::open(dir.path())?;
    assert_eq!(reopened.load_drafts(TodoView::Personal)?, [quick]);
    assert!(reopened.load_drafts(TodoView::Work)?.is_empty());
    Ok(())
}

#[test]
fn draft_cleanup_and_publication_are_atomic_even_on_failure() -> Result<()> {
    let dir = tempdir()?;
    let mut store = Store::open(dir.path())?;
    let mut list = List::default();
    let now = "2026-12-16T12:00:00".parse()?;
    let draft = TodoDraft {
        title: "Trip".into(),
        quick: true,
        ..TodoDraft::default()
    };
    store.protect_draft(&list, &draft)?;
    store.db.execute_batch(
        "CREATE TEMP TRIGGER fail BEFORE DELETE ON drafts BEGIN SELECT RAISE(ABORT, 'disk full'); END;"
    )?;
    assert!(store.save_draft(&mut list, &draft, false, now).is_err());
    assert!(list.history.is_empty() && list.items.is_empty());
    drop(store);

    let mut store = Store::open(dir.path())?;
    assert!(store.load()?.is_empty());
    let restored = store.load_drafts(store.view())?;
    assert_eq!(restored[0], draft);
    store.save_draft(&mut list, &restored[0], false, now)?;
    assert_eq!(list.items.len(), 1);
    assert!(store.load_drafts(store.view())?.is_empty());
    store.protect_draft(&list, &draft)?;
    store.protect_draft(&list, &TodoDraft::default())?;
    let original = TodoDraft::edit(&list, &list.items[0]);
    let mut edit = original.clone();
    edit.title.push(' ');
    store.protect_draft(&list, &edit)?;
    store.save_draft(&mut list, &edit, false, now)?;
    assert_eq!(list.history.len(), 1);
    assert!(store.load_drafts(store.view())?.is_empty());
    edit.title.clear();
    store.protect_draft(&list, &edit)?;
    store.protect_draft(&list, &original)?;
    assert!(
        Store::open(dir.path())?
            .load_drafts(store.view())?
            .is_empty()
    );
    Ok(())
}

#[test]
fn a_recovered_edit_cannot_overwrite_a_changed_checklist() -> Result<()> {
    let dir = tempdir()?;
    let mut store = Store::open(dir.path())?;
    let mut list = List::default();
    store.save_details(&mut list, None, Some(todo("Trip")), &[subtask("Pack")])?;
    let mut draft = TodoDraft::edit(&list, &list.items[0]);
    draft.subtasks[0].title = "Pack bags".into();
    store.protect_draft(&list, &draft)?;
    let child = &list.items[1];
    store.write(
        Some(child.key),
        Some(&Todo {
            done: true,
            ..child.todo.clone()
        }),
    )?;
    drop(store);

    let mut store = Store::open(dir.path())?;
    let mut list = List::new(store.load()?);
    let draft = store.load_drafts(store.view())?.remove(0);
    let now = "2026-12-16T12:00:00".parse()?;
    assert!(store.save_draft(&mut list, &draft, false, now).is_err());
    assert_eq!(store.load_drafts(store.view())?[0], draft);
    store.save_draft(&mut list, &draft, true, now)?;
    assert!(list.items[1].todo.done);
    assert_eq!(list.items[1].todo.title, "Pack");
    assert_eq!(list.items[3].todo.title, "Pack bags");
    assert_eq!(list.items[3].todo.parent, Some(list.items[2].key.id));
    assert!(store.load_drafts(store.view())?.is_empty());
    Ok(())
}

#[test]
fn a_stale_window_cannot_replace_or_discard_newer_input() -> Result<()> {
    let dir = tempdir()?;
    let mut first = Store::open(dir.path())?;
    let mut second = Store::open(dir.path())?;
    let list = List::default();
    let mut draft = TodoDraft {
        title: "Buy".into(),
        ..TodoDraft::default()
    };
    first.protect_draft(&list, &draft)?;
    second.load_drafts(second.view())?;
    draft.title = "Buy coffee".into();
    first.protect_draft(&list, &draft)?;
    let other = TodoDraft {
        title: "Buy milk".into(),
        ..TodoDraft::default()
    };
    assert!(second.protect_draft(&list, &other).is_err());
    second.discard_draft(false)?;
    assert_eq!(first.load_drafts(first.view())?, [draft]);
    Ok(())
}

#[test]
fn switching_isolates_writes_moves_exports_and_history_across_refreshes() -> Result<()> {
    let dir = tempdir()?;
    let mut store = Store::open(dir.path())?;
    let mut personal_writer = Store::open(dir.path())?;
    let mut list = List::default();
    let mut other = List::default();
    let home = store.write(None, Some(&todo("Home")))?;
    list.apply(home, Some(todo("Home")));
    store.switch_view(TodoView::Work, &mut list, &mut other)?;
    assert!(list.history.is_empty());
    let work = store.write(None, Some(&todo("Invoice")))?;
    list.apply(work, Some(todo("Invoice")));
    assert!(store.write(Some(home), None).is_err());
    assert!(store.write(Some(home), Some(&todo("Mistake"))).is_err());
    assert!(store.reorder(&[work, home]).is_err());
    assert_eq!(store.load()?, list.items);
    let mut json = Vec::new();
    store.export(&mut json)?;
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&json)?,
        serde_json::to_value([todo("Invoice")])?
    );

    // Another running window remains on its own view and can update it.
    let new = personal_writer.write(None, Some(&todo("Coffee")))?;
    store.switch_view(TodoView::Personal, &mut list, &mut other)?;
    assert_eq!(list.items, personal_writer.load()?);
    assert_eq!(list.selected_id(), Some(home.id));
    list.apply_move(store.reorder(&list.move_path(0, 1).unwrap())?, false);
    store.switch_view(TodoView::Work, &mut list, &mut other)?;
    assert_eq!(list.items[0].key, work);
    store.undo(&mut list)?;
    assert!(store.load()?.is_empty());
    store.switch_view(TodoView::Personal, &mut list, &mut other)?;
    assert_eq!(list.items[0].key.id, new.id);
    store.undo(&mut list)?;
    store.undo(&mut list)?;
    assert_eq!(list.items.len(), 1);
    assert_eq!(list.items[0].key.id, new.id);
    assert_eq!(store.load()?, list.items);
    Ok(())
}

#[test]
fn transfers_preserve_the_row_append_and_undo_to_the_original_slot() -> Result<()> {
    let dir = tempdir()?;
    let mut store = Store::open(dir.path())?;
    let mut list = List::default();
    let mut other = List::default();
    let first = store.write(None, Some(&todo("First")))?;
    let value = Todo {
        done: true,
        description: "Remember the receipt".into(),
        deadline: Some(Deadline::At("2027-01-02T09:30:00".parse()?)),
        ..todo("Tickets")
    };
    let key = store.write(None, Some(&value))?;
    let last = store.write(None, Some(&todo("Last")))?;
    list.refresh(store.load()?);
    store.switch_view(TodoView::Work, &mut list, &mut other)?;
    let existing = store.write(None, Some(&todo("Tickets")))?;
    store.switch_view(TodoView::Personal, &mut list, &mut other)?;

    // Search can start a drag on a completed item while its section is closed.
    assert!(!list.completed_expanded);
    store.transfer(&mut list, key, TodoView::Work)?;
    assert_eq!(store.view(), TodoView::Personal);
    assert_eq!(list.selected_id(), Some(first.id));
    assert_eq!(list.items, store.load()?);
    assert_eq!(list.items.len(), 2);
    assert_eq!(list.items[1].key, last);
    assert_eq!(pending(&store, key.id), 2);
    assert_eq!(
        store.switch_view(TodoView::Work, &mut list, &mut other)?,
        Some(key.id)
    );
    assert_eq!(list.items.len(), 2);
    assert_eq!(list.items[0].key, existing);
    assert_eq!(list.items[1].key.id, key.id);
    assert_eq!(list.items[1].todo, value);
    assert!(list.history.is_empty());
    assert_eq!(Store::open(dir.path())?.load()?, list.items);

    store.switch_view(TodoView::Personal, &mut list, &mut other)?;
    store.undo(&mut list)?;
    assert_eq!(list.items[1].key, Key { revision: 3, ..key });
    assert_eq!(list.items[1].todo, value);
    assert_eq!(list.selected_id(), Some(key.id));
    assert!(list.completed_expanded);
    assert_eq!(pending(&store, key.id), 3);
    assert_eq!(
        store.switch_view(TodoView::Work, &mut list, &mut other)?,
        None
    );
    assert_eq!(list.items.len(), 1);
    assert_eq!(list.items[0].key, existing);
    Ok(())
}

#[test]
fn undo_transfer_rebases_earlier_reorders_and_edits() -> Result<()> {
    let dir = tempdir()?;
    let mut store = Store::open(dir.path())?;
    let mut list = List::default();
    for title in ["first", "second"] {
        list.apply(store.write(None, Some(&todo(title)))?, Some(todo(title)));
    }
    let path = list.step_path(-1).unwrap();
    list.apply_move(store.reorder(&path)?, false);
    let key = list.items[0].key;
    store.transfer(&mut list, key, TodoView::Work)?;
    for expected in [2, 2, 1, 0] {
        store.undo(&mut list)?;
        assert_eq!(list.items.len(), expected);
        assert_eq!(store.load()?, list.items);
    }
    assert!(list.history.is_empty());
    assert!(store.read_view(TodoView::Work)?.is_empty());
    Ok(())
}

#[test]
fn stale_transfers_cannot_overwrite_edits_or_block_unrelated_undo() -> Result<()> {
    let dir = tempdir()?;
    let mut store = Store::open(dir.path())?;
    let mut writer = Store::open(dir.path())?;
    let mut list = List::default();
    list.apply(store.write(None, Some(&todo("Keep")))?, Some(todo("Keep")));
    let key = store.write(None, Some(&todo("Original")))?;
    list.apply(key, Some(todo("Original")));
    assert!(store.transfer(&mut list, key, TodoView::Personal).is_err());
    let latest = writer.write(Some(key), Some(&todo("Updated")))?;
    assert!(store.transfer(&mut list, key, TodoView::Work).is_err());
    assert_eq!(list.items.len(), 2);
    assert!(store.refresh_if_changed(&mut list)?);
    store.transfer(&mut list, latest, TodoView::Work)?;
    writer.switch_view(TodoView::Work, &mut List::default(), &mut List::default())?;
    let moved = writer.load()?[0].key;
    writer.write(Some(moved), Some(&todo("Edited in Work")))?;
    assert!(store.undo(&mut list).is_err());
    assert!(store.refresh_if_changed(&mut list)?);
    assert_eq!(list.history.len(), 1);
    store.undo(&mut list)?;
    assert!(store.load()?.is_empty());
    assert_eq!(writer.load()?[0].todo.title, "Edited in Work");
    Ok(())
}

#[test]
fn failed_switch_keeps_the_current_list_and_destination_intact() -> Result<()> {
    let dir = tempdir()?;
    let mut store = Store::open(dir.path())?;
    let mut list = List::default();
    let mut other = List::default();
    list.apply(store.write(None, Some(&todo("Home")))?, Some(todo("Home")));
    store.db.execute_batch("PRAGMA query_only=ON")?;
    assert!(
        store
            .switch_view(TodoView::Work, &mut list, &mut other)
            .is_err()
    );
    assert_eq!(store.view(), TodoView::Personal);
    assert_eq!(list.history.len(), 1);
    assert_eq!(list.items, store.load()?);
    assert!(other.items.is_empty());
    Ok(())
}

#[test]
fn newer_databases_are_rejected_without_changing_todos() -> Result<()> {
    let dir = tempdir()?;
    let mut store = Store::open(dir.path())?;
    store.write(None, Some(&todo("existing")))?;
    let before = store.load()?;
    store.db.execute_batch("PRAGMA user_version=9")?;
    assert!(Store::open(dir.path()).is_err());
    assert_eq!(store.load()?, before);
    Ok(())
}

#[test]
fn concurrent_launches_initialize_once_and_keep_all_additions() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path();
    let start = Barrier::new(4);
    thread::scope(|scope| {
        for worker in 0..4 {
            let start = &start;
            scope.spawn(move || {
                start.wait();
                let mut store = Store::open(path).unwrap();
                for n in 0..20 {
                    store
                        .write(None, Some(&todo(&format!("{worker}-{n}"))))
                        .unwrap();
                }
            });
        }
    });
    let rows = Store::open(path)?.load()?;
    assert_eq!(rows.len(), 80);
    assert_eq!(
        rows.iter()
            .map(|r| &r.todo.title)
            .collect::<HashSet<_>>()
            .len(),
        80
    );
    assert_eq!(
        rows.iter().map(|r| r.key.id).collect::<HashSet<_>>().len(),
        80
    );
    Ok(())
}

#[test]
fn stale_writes_fail_and_deletion_cannot_be_undone_by_an_old_edit() -> Result<()> {
    let dir = tempdir()?;
    let mut a = Store::open(dir.path())?;
    let mut b = Store::open(dir.path())?;
    let key = a.write(None, Some(&todo("original")))?;
    let original = b.load()?;
    assert_eq!(original[0].key, key);
    assert!(!b.changed()?);
    let edited = a.write(Some(key), Some(&todo("new")))?;
    assert!(b.changed()?);
    assert!(b.write(Some(key), Some(&todo("stale"))).is_err());
    assert!(b.write(Some(key), None).is_err());
    assert_eq!(b.load()?[0].todo.title, "new");
    let deleted = a.write(Some(edited), None)?;
    assert!(b.write(Some(edited), Some(&todo("stale"))).is_err());
    assert_eq!(pending(&b, key.id), 3);
    let mut export = Vec::new();
    b.export(&mut export)?;
    assert_eq!(export, b"[]\n");
    let restored = b.write(Some(deleted), Some(&todo("new")))?;
    assert_eq!(restored.position, key.position);
    assert_eq!(restored.id, key.id);
    assert_eq!(pending(&a, key.id), 4);
    assert_eq!(a.load()?[0].key, restored);
    Ok(())
}

#[test]
fn failing_to_queue_a_change_rolls_back_the_todo() -> Result<()> {
    let dir = tempdir()?;
    let mut store = Store::open(dir.path())?;
    let key = store.write(None, Some(&todo("safe")))?;
    store.db.execute_batch(
        "CREATE TRIGGER reject_change BEFORE INSERT ON pending_changes
        BEGIN SELECT RAISE(ABORT, 'queue failed'); END;",
    )?;
    assert!(store.write(Some(key), None).is_err());
    assert!(store.write(None, Some(&todo("partial"))).is_err());
    let mut reopened = Store::open(dir.path())?;
    assert_eq!(
        reopened.load()?,
        [Record {
            key,
            todo: todo("safe")
        }]
    );
    assert_eq!(pending(&reopened, key.id), 1);
    Ok(())
}

#[test]
fn undo_survives_other_additions_and_skips_externally_edited_rows() -> Result<()> {
    let dir = tempdir()?;
    let mut a = Store::open(dir.path())?;
    let mut b = Store::open(dir.path())?;
    let mut list = List::new(a.load()?);
    let original = a.write(None, Some(&todo("one")))?;
    list.apply(original, Some(todo("one")));
    let revised = a.write(Some(original), Some(&todo("two")))?;
    list.apply(revised, Some(todo("two")));
    let theirs = b.write(None, Some(&todo("three")))?;
    list.refresh(a.load()?);
    for _ in 0..2 {
        a.undo(&mut list)?;
        assert_eq!(a.load()?, list.items);
    }
    assert_eq!(list.items[0].key, theirs);
    let local = a.write(Some(theirs), Some(&todo("local")))?;
    list.apply(local, Some(todo("local")));
    b.write(Some(local), Some(&todo("remote")))?;
    list.refresh(a.load()?);
    assert!(list.history.is_empty());
    assert_eq!(list.items[0].todo.title, "remote");
    Ok(())
}

#[test]
fn drag_reuses_section_slots_and_survives_reopen_export_and_undo() -> Result<()> {
    let dir = tempdir()?;
    let mut store = Store::open(dir.path())?;
    let done = Todo {
        done: true,
        ..todo("finished")
    };
    for item in [
        todo("same"),
        done.clone(),
        todo("same"),
        todo("deleted"),
        done,
        todo("last"),
    ] {
        store.write(None, Some(&item))?;
    }
    let removed = store.load()?[3].key;
    let deleted = store.write(Some(removed), None)?;
    let original = store.load()?;
    let mut list = List::new(original.clone());
    let path = list.move_path(0, 4).unwrap();
    assert_eq!(path.len(), 3);
    list.apply_move(store.reorder(&path)?, false);
    assert_eq!(list.selected, Some(4));
    assert_eq!(list.history.len(), 1);
    for (i, old) in [2, 1, 4, 3, 0].into_iter().enumerate() {
        let row = &list.items[i];
        assert_eq!(row.key.id, original[old].key.id);
        assert_eq!(row.todo, original[old].todo);
        assert_eq!(row.key.position, original[i].key.position);
        assert_eq!(row.key.revision, if row.todo.done { 1 } else { 2 });
        assert_eq!(pending(&store, row.key.id), row.key.revision);
    }
    drop(store);
    let mut store = Store::open(dir.path())?;
    assert_eq!(store.load()?, list.items);
    let mut json = Vec::new();
    store.export(&mut json)?;
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&json)?[2]["title"],
        "last"
    );
    list.toggle_completed();
    list.apply_move(store.reorder(&list.move_path(3, 1).unwrap())?, false);
    assert_eq!(list.selected, Some(1));
    assert_eq!(list.items[1].key.id, original[3].key.id);
    list.toggle_completed();
    store.undo(&mut list)?;
    assert!(list.completed_expanded);
    assert_eq!(list.selected, Some(3));
    store.undo(&mut list)?;
    assert_eq!(list.selected, Some(0));
    assert!(list.history.is_empty());
    assert_eq!(store.load()?, list.items);
    for (a, b) in list.items.iter().zip(original) {
        assert_eq!((a.key.id, a.key.position), (b.key.id, b.key.position));
    }
    let restored = store.write(Some(deleted), Some(&todo("restored")))?;
    assert_eq!(restored.position, deleted.position);
    Ok(())
}

#[test]
fn moves_interleave_with_content_edits_and_undo_in_one_history() -> Result<()> {
    let dir = tempdir()?;
    let mut store = Store::open(dir.path())?;
    let mut list = List::default();
    for title in ["a", "b", "c"] {
        let value = todo(title);
        list.apply(store.write(None, Some(&value))?, Some(value));
    }
    list.apply_move(store.reorder(&list.step_path(-1).unwrap())?, false);
    list.apply_move(store.reorder(&list.step_path(-1).unwrap())?, false);
    let updated = todo("revised");
    let edited = store.write(Some(list.items[0].key), Some(&updated))?;
    list.apply(edited, Some(updated));
    list.apply_move(store.reorder(&list.move_path(0, 2).unwrap())?, false);
    list.apply(store.write(Some(list.items[1].key), None)?, None);
    for expected in [
        "a,b,revised",
        "revised,a,b",
        "c,a,b",
        "a,c,b",
        "a,b,c",
        "a,b",
        "a",
        "",
    ] {
        store.undo(&mut list)?;
        assert_eq!(store.load()?, list.items);
        assert_eq!(
            list.items
                .iter()
                .map(|r| r.todo.title.as_str())
                .collect::<Vec<_>>()
                .join(","),
            expected
        );
    }
    assert!(list.history.is_empty());
    Ok(())
}

#[test]
fn stale_drag_rolls_back_partial_shifts_and_undo_respects_other_writers() -> Result<()> {
    let dir = tempdir()?;
    let mut a = Store::open(dir.path())?;
    let mut b = Store::open(dir.path())?;
    for title in ["a", "b", "c", "d"] {
        a.write(None, Some(&todo(title)))?;
    }
    let mut list = List::new(a.load()?);
    let path = list.move_path(0, 2).unwrap();
    b.write(Some(path[2]), Some(&todo("remote")))?;
    let before = b.load()?;
    assert!(a.reorder(&path).is_err());
    assert_eq!(b.load()?, before);
    for record in &before {
        assert_eq!(pending(&a, record.key.id), record.key.revision);
    }
    list.refresh(a.load()?);
    list.apply_move(a.reorder(&list.move_path(0, 1).unwrap())?, false);
    list.apply_move(a.reorder(&list.move_path(1, 2).unwrap())?, false);
    b.write(None, Some(&todo("another")))?;
    list.refresh(a.load()?);
    assert_eq!(list.history.len(), 2);
    b.write(Some(list.items[1].key), Some(&todo("changed again")))?;
    assert!(a.undo(&mut list).is_err());
    assert_eq!(list.history.len(), 2);
    list.refresh(a.load()?);
    assert!(list.history.is_empty());
    assert_eq!(list.items[1].todo.title, "changed again");
    Ok(())
}

fn subtask(title: &str) -> Subtask {
    Subtask {
        id: None,
        title: title.into(),
        done: false,
    }
}

#[test]
fn editor_saves_children_atomically_and_undo_restores_the_whole_draft() -> Result<()> {
    let dir = tempdir()?;
    let mut store = Store::open(dir.path())?;
    let mut list = List::default();
    let children = [subtask("  Tickets "), subtask("Tickets")];
    store.save_details(&mut list, None, Some(todo("Trip")), &children)?;
    let parent = list.items[0].key;
    assert_eq!(list.selected_id(), Some(parent.id));
    assert_eq!(list.open_count(), 1);
    assert_eq!(list.order(), [0, 1, 2]);
    assert_eq!(list.items, Store::open(dir.path())?.load()?);
    let initial = list.subtasks(parent.id);
    assert_ne!(initial[0].id, initial[1].id);
    assert_eq!(initial[0].title, "Tickets");
    store.save_details(&mut list, Some(parent), Some(todo("Trip")), &initial)?;
    assert_eq!(list.history.len(), 1);

    let mut edits = vec![initial[1].clone(), subtask("Hotel")];
    edits[0].title = "Train".into();
    edits[0].done = true;
    store.save_details(&mut list, Some(parent), Some(todo("Holiday")), &edits)?;
    assert_eq!(list.open_count(), 2);
    assert_eq!(list.completed_count(), 0);
    assert_eq!(list.outline()[0].children_done, 1);
    assert_eq!(list.order(), [0, 3, 2, 1]);
    assert_eq!(list.items[1].todo.parent, None);
    assert_eq!(list.items[2].todo.title, "Train");
    assert_eq!(list.history.len(), 2);
    store.undo(&mut list)?;
    assert_eq!(list.items, store.load()?);
    assert_eq!(list.subtasks(parent.id), initial);
    assert_eq!(list.items[0].todo.title, "Trip");
    store.undo(&mut list)?;
    assert!(list.items.is_empty() && store.load()?.is_empty());
    assert!(list.history.is_empty());
    Ok(())
}

#[test]
fn nesting_preserves_details_groups_search_and_rejects_cycles() -> Result<()> {
    let dir = tempdir()?;
    let mut store = Store::open(dir.path())?;
    let ticket = Todo {
        description: "Morning train".into(),
        deadline: Some(Deadline::Day("2027-01-02".parse()?)),
        done: true,
        ..todo("Ticket")
    };
    let child = store.write(None, Some(&ticket))?;
    let root = store.write(None, Some(&todo("Trip")))?;
    let parent = store.write(None, Some(&todo("Transport")))?;
    let mut list = List::new(store.load()?);
    store.nest(&mut list, parent, root)?;
    let parent = list.items[2].key;
    store.nest(&mut list, child, parent)?;
    let child = list.items[0].key;
    let root = list.items[1].key;
    let parent = list.items[2].key;
    assert_eq!(list.order(), [1, 2, 0]);
    assert_eq!(
        list.items[0].todo,
        Todo {
            parent: Some(parent.id),
            ..ticket.clone()
        }
    );
    assert_eq!(list.items, Store::open(dir.path())?.load()?);
    assert_eq!(list.selected_id(), Some(child.id));
    assert_eq!(list.outline()[2].depth, 2);
    assert!(store.nest(&mut list, root, child).is_err());
    assert!(store.nest(&mut list, child, child).is_err());
    assert!(store.nest(&mut list, child, parent).is_err());
    assert_eq!(list.history.len(), 2);
    assert_eq!(list.items, store.load()?);
    let mut json = Vec::new();
    store.export(&mut json)?;
    let exported: serde_json::Value = serde_json::from_slice(&json)?;
    assert_eq!(exported.as_array().unwrap().len(), 1);
    assert_eq!(
        exported[0]["subtasks"][0]["subtasks"][0],
        serde_json::to_value(&ticket)?
    );

    let done = Todo {
        done: true,
        ..todo("Trip")
    };
    list.apply(store.write(Some(root), Some(&done))?, Some(done));
    assert!(list.order().is_empty());
    let found = crate::model::SearchResults::new(&list, "morning", None);
    list.select_result(found.selected_id().unwrap());
    assert!(list.completed_expanded);
    assert_eq!(list.order(), [1, 2, 0]);
    assert_eq!(list.selected_id(), Some(child.id));
    store.undo(&mut list)?;
    store.undo(&mut list)?;
    assert_eq!(list.items[0].todo, ticket);
    assert_eq!(list.items, store.load()?);
    Ok(())
}

#[test]
fn moving_and_deleting_branches_preserve_descendants_and_undo_order() -> Result<()> {
    let dir = tempdir()?;
    let mut store = Store::open(dir.path())?;
    let mut list = List::default();
    store.save_details(
        &mut list,
        None,
        Some(todo("a")),
        &[subtask("b"), subtask("c")],
    )?;
    let b = list.items[1].key;
    let child = list.items[1].todo.clone();
    store.save_details(&mut list, Some(b), Some(child), &[subtask("d")])?;
    assert_eq!(list.order(), [0, 1, 3, 2]);
    assert!(list.move_path(0, 1).is_none());
    let path = list.step_path(1).unwrap();
    list.apply_move(store.reorder(&path)?, false);
    assert_eq!(list.order(), [0, 1, 2, 3]);
    let b = list.items[2].key;
    store.save_details(&mut list, Some(b), None, &[])?;
    assert_eq!(list.subtasks(list.items[0].key.id).len(), 2);
    assert_eq!(list.items[2].todo.title, "d");
    store.undo(&mut list)?;
    let b = list.items[2].key;
    store.transfer(&mut list, b, TodoView::Work)?;
    assert_eq!(list.items.len(), 2);
    let work = List::new(store.read_view(TodoView::Work)?);
    assert_eq!(work.order(), [1, 0]);
    assert_eq!(work.items[0].todo.parent, Some(b.id));
    assert_eq!(work.items[1].todo.parent, None);
    store.undo(&mut list)?;
    assert_eq!(list.items[2].todo.parent, Some(list.items[0].key.id));
    let root = list.items[0].key;
    store.transfer(&mut list, root, TodoView::Work)?;
    assert!(list.items.is_empty());
    assert_eq!(store.read_view(TodoView::Work)?.len(), 4);
    for expected in [4, 4, 3, 0] {
        store.undo(&mut list)?;
        assert_eq!(list.items.len(), expected);
        assert_eq!(list.items, store.load()?);
    }
    Ok(())
}

#[test]
fn invalid_or_stale_subtasks_roll_back_the_entire_edit() -> Result<()> {
    let dir = tempdir()?;
    let mut store = Store::open(dir.path())?;
    let mut other = Store::open(dir.path())?;
    let mut list = List::default();
    assert!(
        store
            .save_details(
                &mut list,
                None,
                Some(todo("Trip")),
                &[subtask("First"), subtask(" ")]
            )
            .is_err()
    );
    assert!(store.load()?.is_empty());
    store.save_details(&mut list, None, Some(todo("Trip")), &[subtask("Hotel")])?;
    let parent = list.items[0].key;
    let child = list.items[1].key;
    let mut edited = list.subtasks(parent.id);
    edited[0].done = true;
    other.write(
        Some(child),
        Some(&Todo {
            title: "Flight".into(),
            ..list.items[1].todo.clone()
        }),
    )?;
    assert!(
        store
            .save_details(&mut list, Some(parent), Some(todo("New title")), &edited)
            .is_err()
    );
    assert_eq!(other.load()?[0].key, parent);
    assert_eq!(list.items[1].key, child);
    assert!(store.transfer(&mut list, parent, TodoView::Work).is_err());
    assert!(store.read_view(TodoView::Work)?.is_empty());
    assert!(store.refresh_if_changed(&mut list)?);
    assert_eq!(list.items[1].todo.title, "Flight");
    assert!(list.history.is_empty());
    Ok(())
}

#[test]
fn a_new_child_in_the_destination_invalidates_transfer_undo() -> Result<()> {
    let dir = tempdir()?;
    let mut store = Store::open(dir.path())?;
    let mut list = List::default();
    let mut other = List::default();
    let key = store.write(None, Some(&todo("Trip")))?;
    list.apply(key, Some(todo("Trip")));
    store.transfer(&mut list, key, TodoView::Work)?;
    store.switch_view(TodoView::Work, &mut list, &mut other)?;
    let parent = list.items[0].key;
    let child = store.write(None, Some(&todo("Tickets")))?;
    list.apply(child, Some(todo("Tickets")));
    store.nest(&mut list, child, parent)?;
    store.switch_view(TodoView::Personal, &mut list, &mut other)?;
    assert!(list.history.is_empty());
    assert_eq!(store.read_view(TodoView::Work)?.len(), 2);
    Ok(())
}

#[test]
fn database_rejects_cycles_and_cross_view_parents_even_with_fresh_keys() -> Result<()> {
    let dir = tempdir()?;
    let mut store = Store::open(dir.path())?;
    let root = store.write(None, Some(&todo("Parent")))?;
    let child = store.write(
        None,
        Some(&Todo {
            parent: Some(root.id),
            ..todo("Child")
        }),
    )?;
    let invalid = Todo {
        parent: Some(child.id),
        ..todo("Cycle")
    };
    assert!(store.write(Some(root), Some(&invalid)).is_err());
    assert_eq!(store.load()?[0].key, root);
    store.switch_view(TodoView::Work, &mut List::default(), &mut List::default())?;
    assert!(store.write(None, Some(&invalid)).is_err());
    assert!(store.load()?.is_empty());
    Ok(())
}

#[test]
fn window_writes_return_promptly_under_contention_and_can_retry() -> Result<()> {
    let dir = tempdir()?;
    let mut worker = Store::open(dir.path())?;
    let mut window = Store::open_window(dir.path())?;
    let mut list = List::new(window.load()?);
    let draft = TodoDraft {
        title: "Keep typing".into(),
        ..TodoDraft::default()
    };
    let lock = worker
        .db
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let start = Instant::now();
    for error in [
        window.protect_draft(&list, &draft).unwrap_err(),
        window
            .save_draft(&mut list, &draft, false, Default::default())
            .unwrap_err(),
    ] {
        assert_eq!(
            error
                .downcast_ref::<rusqlite::Error>()
                .unwrap()
                .sqlite_error_code(),
            Some(ErrorCode::DatabaseBusy)
        );
    }
    assert!(start.elapsed() < Duration::from_secs(1));
    assert!(list.items.is_empty());
    lock.rollback()?;
    window.protect_draft(&list, &draft)?;
    window.save_draft(&mut list, &draft, false, Default::default())?;
    assert_eq!(worker.load()?[0].todo.title, draft.title);
    assert!(worker.load_drafts(TodoView::Personal)?.is_empty());
    Ok(())
}

#[test]
fn stars_follow_local_completions_and_undo_across_midnight() -> Result<()> {
    let dir = tempdir()?;
    let mut store = Store::open(dir.path())?;
    let day = chrono::NaiveDate::from_ymd_opt(2026, 12, 31).unwrap();
    let tomorrow = day.succ_opt().unwrap();
    let personal = TodoView::Personal;
    store.add_title(personal, "Pack")?;
    let mut list = List::new(store.load()?);
    store.toggle_on(&mut list, 0, day, |_| {})?;
    let week = store.sky(personal, tomorrow)?;
    assert_eq!(week.len(), 7);
    assert_eq!(week[5].count, 1);
    assert_eq!(week[6].count, 0);
    assert_eq!(store.sky(TodoView::Work, day)?[6].count, 0);
    store.toggle_on(&mut list, 0, tomorrow, |_| {})?;
    store.undo(&mut list)?;
    assert_eq!(store.sky(personal, tomorrow)?[6].count, 0);
    store.undo(&mut list)?;
    assert_eq!(store.sky(personal, day)?[6].count, 0);
    store.toggle_on(&mut list, 0, day, |_| {})?;
    store.toggle_on(&mut list, 0, day, |_| {})?;
    assert_eq!(store.sky(personal, day)?[6].count, 0);
    store.undo(&mut list)?;
    assert_eq!(Store::open(dir.path())?.sky(personal, day)?[6].count, 1);
    Ok(())
}

#[test]
fn stars_ignore_subtasks_and_previously_completed_items() -> Result<()> {
    let dir = tempdir()?;
    let mut store = Store::open(dir.path())?;
    let parent = store.write(None, Some(&todo("Trip")))?;
    store.write(
        None,
        Some(&Todo {
            parent: Some(parent.id),
            ..todo("Pack")
        }),
    )?;
    store.write(
        None,
        Some(&Todo {
            done: true,
            ..todo("Old")
        }),
    )?;
    let mut list = List::new(store.load()?);
    store.toggle(&mut list, 1, |_| {})?;
    let day = chrono::Local::now().date_naive();
    assert_eq!(store.sky(store.view(), day)?[6].count, 0);
    store.toggle(&mut list, 0, |_| {})?;
    assert_eq!(store.sky(store.view(), day)?[6].count, 1);
    Ok(())
}
