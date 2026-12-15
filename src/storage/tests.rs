use super::*;
use crate::model::Deadline;
use std::{collections::HashSet, sync::Barrier, thread};
use tempfile::tempdir;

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
