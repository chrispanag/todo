use super::*;
use crate::model::{Deadline, List};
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
        let undo = list.history.last().unwrap();
        let key = a.write(Some(undo.key), undo.before.as_ref())?;
        list.apply_undo(key);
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
