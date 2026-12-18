use super::*;
use crate::model::portable::PortableSnapshot;
use serde_json::json;

fn pending_count(store: &Store) -> Result<i64> {
    Ok(store
        .db
        .query_row("SELECT count(*) FROM pending_changes", [], |row| row.get(0))?)
}

#[test]
fn empty_and_deleted_only_snapshots_are_distinct() -> Result<()> {
    let dir = tempdir()?;
    let mut store = Store::open(dir.path())?;
    let empty = store.portable_snapshot()?;
    assert_eq!(empty, PortableSnapshot::new(vec![], vec![], vec![])?);
    let (key, _) = store.add_title(TodoView::Personal, "Removed")?;
    store.write(Some(key), None)?;
    let bytes = serde_json::to_vec(&store.portable_snapshot()?)?;
    let decoded: PortableSnapshot = serde_json::from_slice(&bytes)?;
    assert_eq!(decoded.deleted(), &[key.id]);
    assert!(decoded.todos().is_empty() && decoded.outline().is_empty());

    let other = tempdir()?;
    let mut target = Store::open(other.path())?;
    target.load()?;
    target.restore_portable_snapshot(empty)?;
    assert!(!target.changed()?);
    target.restore_portable_snapshot(decoded)?;
    assert!(target.load()?.is_empty());
    assert_eq!(target.portable_snapshot()?, store.portable_snapshot()?);
    assert_eq!(pending_count(&target)?, 0);
    assert!(
        target
            .restore_portable_snapshot(store.portable_snapshot()?)
            .is_err()
    );
    assert_eq!(target.portable_snapshot()?.deleted(), &[key.id]);
    Ok(())
}

#[test]
fn snapshot_reads_both_lists_without_publishing_drafts_or_consuming_changes() -> Result<()> {
    let dir = tempdir()?;
    let mut store = Store::open(dir.path())?;
    let list = List::new(store.load()?);
    let draft = TodoDraft {
        title: "Unfinished".into(),
        ..TodoDraft::default()
    };
    store.protect_draft(&list, &draft)?;
    let mut writer = Store::open(dir.path())?;
    let (a, _) = writer.add_title(TodoView::Personal, "Coffee")?;
    let (b, _) = writer.add_title(TodoView::Work, "Coffee")?;
    let (removed, _) = writer.add_title(TodoView::Personal, "Deleted text")?;
    let removed = writer.write(Some(removed), None)?;

    let snapshot = store.portable_snapshot()?;
    let mut ids = [a.id, b.id];
    ids.sort();
    assert_eq!(
        serde_json::to_value(&snapshot)?,
        json!({
            "version": 1,
            "todos": ids.map(|id| json!({
                "id": id, "title": "Coffee", "description": "", "deadline": null, "done": false
            })),
            "outline": [
                {"id": a.id, "view": "Personal", "parent": null},
                {"id": b.id, "view": "Work", "parent": null}
            ],
            "deleted": [removed.id]
        })
    );
    assert!(store.changed()?);
    assert_eq!(store.view(), TodoView::Personal);
    assert_eq!(store.load_drafts(TodoView::Personal)?, [draft]);
    for key in [a, b, removed] {
        assert_eq!(pending(&store, key.id), key.revision);
    }
    Ok(())
}

#[test]
fn saved_order_and_content_round_trip_with_different_local_keys() -> Result<()> {
    let dir = tempdir()?;
    let mut source = Store::open(dir.path())?;
    let parent = source.write(None, Some(&todo("Trip")))?;
    let first = source.write(
        None,
        Some(&Todo {
            parent: Some(parent.id),
            deadline: Some(Deadline::At("2027-01-15T17:30:00".parse()?)),
            description: "Αθήνα\nTrain".into(),
            ..todo("Tickets")
        }),
    )?;
    let second = source.write(
        None,
        Some(&Todo {
            parent: Some(parent.id),
            deadline: Some(Deadline::Day("2027-01-14".parse()?)),
            ..todo("Hotel")
        }),
    )?;
    let mut list = List::new(source.load()?);
    source.move_todo(&mut list, &[first, second])?;
    let reordered = source.portable_snapshot()?;
    source.toggle(&mut list, 1, |_| {})?;
    let checked = source.portable_snapshot()?;
    assert_eq!(checked.outline(), reordered.outline());
    assert_eq!(list.order(), [0, 2, 1]); // Display order diverges from saved order.
    source.transfer(&mut list, parent, TodoView::Work)?;
    let moved = source.portable_snapshot()?;
    assert_eq!(checked.todos(), moved.todos());
    assert_eq!(
        moved.outline().iter().map(|p| p.id).collect::<Vec<_>>(),
        [second.id, first.id, parent.id]
    );

    let bytes = serde_json::to_vec(&moved)?;
    let decoded: PortableSnapshot = serde_json::from_slice(&bytes)?;
    assert_eq!(decoded, moved);
    let other = tempdir()?;
    Store::open(other.path())?.restore_portable_snapshot(decoded)?;
    let mut target = Store::open(other.path())?;
    assert_eq!(target.portable_snapshot()?, moved);
    assert_eq!(pending_count(&target)?, 0);
    let mut work = List::new(target.load()?);
    target.switch_view(TodoView::Work, &mut work, &mut List::default())?;
    assert_eq!(work.order(), [2, 1, 0]);
    assert_eq!(work.subtasks(parent.id)[0].id, Some(second.id));
    assert!(work.items.iter().all(|row| row.key.revision == 1));
    assert_ne!(
        work.items[2].key.position,
        source.read_view(TodoView::Work)?[2].key.position
    );
    target.toggle(&mut work, 0, |_| {})?;
    assert_eq!(work.order(), [2, 0, 1]);
    assert_eq!(pending_count(&target)?, 1);
    assert_eq!(pending(&target, second.id), 2);
    Ok(())
}

#[test]
fn restore_preserves_local_drafts_preferences_and_refreshes_open_windows() -> Result<()> {
    let dir = tempdir()?;
    let mut source = Store::open(dir.path())?;
    let (a, _) = source.add_title(TodoView::Personal, "Coffee")?;
    let (b, _) = source.add_title(TodoView::Work, "Coffee")?;
    let child = source.write(
        None,
        Some(&Todo {
            parent: Some(a.id),
            ..todo("Supplies")
        }),
    )?;
    source.write(
        None,
        Some(&Todo {
            parent: Some(child.id),
            ..todo("Filters")
        }),
    )?;
    let (removed, _) = source.add_title(TodoView::Work, "Old")?;
    source.write_for(TodoView::Work, Some(removed), None)?;
    let snapshot = source.portable_snapshot()?;

    let other = tempdir()?;
    let mut observer = Store::open(other.path())?;
    let mut target = Store::open(other.path())?;
    let mut work = List::default();
    target.switch_view(TodoView::Work, &mut work, &mut List::default())?;
    let draft = TodoDraft {
        title: "Work in progress".into(),
        ..TodoDraft::default()
    };
    target.protect_draft(&work, &draft)?;
    let mut personal = List::new(observer.load()?);
    assert!(!target.changed()?);
    target.restore_portable_snapshot(snapshot.clone())?;
    assert!(target.refresh_if_changed(&mut work)?);
    assert!(!target.refresh_if_changed(&mut work)?);
    assert!(observer.refresh_if_changed(&mut personal)?);
    assert_eq!(personal.items[0].key.id, a.id);
    assert_eq!(personal.outline()[2].depth, 2);
    assert_eq!(work.items[0].key.id, b.id);
    assert!(work.history.is_empty() && personal.history.is_empty());
    let mut reopened = Store::open(other.path())?;
    assert_eq!(reopened.view(), TodoView::Work);
    assert_eq!(reopened.load_drafts(TodoView::Work)?, [draft]);
    assert_eq!(reopened.portable_snapshot()?, snapshot);
    assert_eq!(pending_count(&reopened)?, 0);
    Ok(())
}

#[test]
fn restore_refuses_an_unseen_addition_in_the_other_list() -> Result<()> {
    let other = tempdir()?;
    let mut source = Store::open(other.path())?;
    source.add_title(TodoView::Personal, "Incoming")?;
    let dir = tempdir()?;
    let mut target = Store::open(dir.path())?;
    let mut list = List::new(target.load()?);
    let mut writer = Store::open(dir.path())?;
    let (key, _) = writer.add_title(TodoView::Work, "Local")?;
    let before = writer.portable_snapshot()?;
    assert!(
        target
            .restore_portable_snapshot(source.portable_snapshot()?)
            .is_err()
    );
    assert_eq!(target.portable_snapshot()?, before);
    assert_eq!(pending(&target, key.id), key.revision);
    assert!(target.refresh_if_changed(&mut list)?);
    Ok(())
}

#[test]
fn failed_restore_rolls_back_rows_and_queue_and_can_be_retried() -> Result<()> {
    let dir = tempdir()?;
    let mut source = Store::open(dir.path())?;
    let (removed, _) = source.add_title(TodoView::Personal, "Deleted")?;
    source.write(Some(removed), None)?;
    source.add_title(TodoView::Personal, "Keep")?;
    source.add_title(TodoView::Work, "Work")?;
    let snapshot = source.portable_snapshot()?;

    let other = tempdir()?;
    let mut target = Store::open(other.path())?;
    target.db.execute_batch(
        "CREATE TEMP TRIGGER fail_restore BEFORE DELETE ON pending_changes
         BEGIN SELECT RAISE(ABORT, 'queue cleanup failed'); END;",
    )?;
    target.load()?;
    let error = target
        .restore_portable_snapshot(snapshot.clone())
        .unwrap_err();
    assert!(error.to_string().contains("queue cleanup failed"));
    assert!(!target.changed()?);
    let reopened = Store::open(other.path())?;
    assert_eq!(
        reopened.portable_snapshot()?,
        PortableSnapshot::new(vec![], vec![], vec![])?
    );
    assert_eq!(pending_count(&reopened)?, 0);
    let deferred: bool = target
        .db
        .query_row("PRAGMA defer_foreign_keys", [], |row| row.get(0))?;
    assert!(!deferred);
    target.db.execute_batch("DROP TRIGGER fail_restore;")?;
    target.restore_portable_snapshot(snapshot.clone())?;
    assert_eq!(reopened.portable_snapshot()?, snapshot);
    assert_eq!(pending_count(&reopened)?, 0);
    Ok(())
}

#[test]
fn invalid_portable_data_is_rejected_when_decoded() -> Result<()> {
    let dir = tempdir()?;
    let mut store = Store::open(dir.path())?;
    let mut list = List::default();
    store.save_details(&mut list, None, Some(todo("a")), &[subtask("b")])?;
    let a = list.items[0].key.id;
    let b = list.items[1].key.id;
    let snapshot = store.portable_snapshot()?;
    let valid = serde_json::to_value(snapshot)?;
    let bad_id = Uuid::new_v4();
    for (path, value) in [
        ("/version", json!(2)),
        ("/todos/1/id", valid["todos"][0]["id"].clone()),
        ("/outline/1/id", json!(a)),
        ("/outline/1/id", json!(bad_id)),
        ("/outline", json!([valid["outline"][0]])),
        ("/outline/0/parent", json!(b)),
        ("/outline/1/parent", json!(b)),
        ("/outline/1/parent", json!(bad_id)),
        ("/outline/1/view", json!("Work")),
        ("/deleted", json!([b])),
        ("/deleted", json!([Uuid::nil()])),
        ("/deleted", json!([bad_id, bad_id])),
    ] {
        let mut invalid = valid.clone();
        *invalid.pointer_mut(path).unwrap() = value;
        assert!(
            serde_json::from_value::<PortableSnapshot>(invalid).is_err(),
            "{path}"
        );
    }
    Ok(())
}
