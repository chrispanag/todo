use super::*;
use crate::model::portable::PortableTodo;

fn acknowledge_all(store: &mut Store) -> Result<()> {
    let receipts: Vec<_> = store.pending_changes()?.iter().map(|c| c.receipt).collect();
    assert_eq!(store.acknowledge_changes(&receipts)?, receipts.len());
    assert!(store.pending_changes()?.is_empty());
    Ok(())
}

fn only_outline(store: &Store) -> Result<ChangeReceipt> {
    let changes = store.pending_changes()?;
    assert_eq!(changes.len(), 1);
    assert_eq!(
        changes[0].change,
        Change::Outline(store.portable_snapshot()?.outline().to_vec())
    );
    Ok(changes[0].receipt)
}

#[test]
fn partial_acknowledgements_survive_restart_and_racing_edits() -> Result<()> {
    let dir = tempdir()?;
    let mut worker = Store::open(dir.path())?;
    let mut ui = Store::open(dir.path())?;
    worker.load()?;
    let (a, _) = ui.add_title(TodoView::Personal, "First")?;
    let (b, _) = ui.add_title(TodoView::Work, "Second")?;
    let sent = worker.pending_changes()?;
    assert!(worker.changed()?);
    assert_eq!(worker.pending_changes()?, sent);
    assert_eq!(sent.len(), 3);
    let receipt = |id| {
        sent.iter()
            .find(|c| matches!(&c.change, Change::Upsert(t) if t.id == id))
            .unwrap()
            .receipt
    };
    let outline = sent
        .iter()
        .find(|c| matches!(c.change, Change::Outline(_)))
        .unwrap()
        .receipt;

    // The Work write failed. The Personal write succeeded after a newer edit.
    let revised = ui.write(Some(a), Some(&todo("Revised")))?;
    assert_eq!(worker.acknowledge_changes(&[receipt(a.id), outline])?, 1);
    assert_eq!(worker.acknowledge_changes(&[outline])?, 0);
    assert_eq!(pending(&worker, a.id), revised.revision);
    assert_eq!(pending(&worker, b.id), b.revision);
    drop(worker);

    let mut worker = Store::open(dir.path())?;
    assert_eq!(
        worker.acknowledge_changes(&[receipt(b.id), receipt(b.id)])?,
        1
    );
    let remaining = worker.pending_changes()?;
    assert_eq!(remaining.len(), 1);
    assert!(
        matches!(&remaining[0].change, Change::Upsert(t) if t.id == a.id && t.title == "Revised")
    );
    assert_eq!(worker.acknowledge_changes(&[receipt(a.id)])?, 0);
    acknowledge_all(&mut worker)?;
    assert_eq!(worker.portable_snapshot()?.todos().len(), 2);
    Ok(())
}

#[test]
fn deletion_and_undo_supersede_in_flight_content_and_outline() -> Result<()> {
    let dir = tempdir()?;
    let mut store = Store::open(dir.path())?;
    let (key, _) = store.add_title(TodoView::Personal, "Secret")?;
    let mut list = List::new(store.load()?);
    let old = store.pending_changes()?;
    store.delete(&mut list, 0)?;
    for item in old {
        assert_eq!(store.acknowledge_changes(&[item.receipt])?, 0);
    }
    let deleted = store.pending_changes()?;
    assert_eq!(deleted.len(), 2);
    assert_eq!(deleted[0].change, Change::Delete(key.id));
    assert_eq!(deleted[1].change, Change::Outline(vec![]));
    store.undo(&mut list)?;
    assert_eq!(
        store.acknowledge_changes(&[deleted[0].receipt, deleted[1].receipt])?,
        0
    );
    let restored = store.pending_changes()?;
    assert!(
        matches!(&restored[0].change, Change::Upsert(t) if t.id == key.id && t.title == "Secret")
    );
    assert_eq!(restored.len(), 2);
    acknowledge_all(&mut store)?;
    store.delete(&mut list, 0)?;
    acknowledge_all(&mut store)?;
    assert_eq!(store.portable_snapshot()?.deleted(), &[key.id]);
    Ok(())
}

#[test]
fn reordering_nesting_and_transfers_only_queue_one_outline() -> Result<()> {
    let dir = tempdir()?;
    let mut store = Store::open(dir.path())?;
    let (a, _) = store.add_title(TodoView::Personal, "Parent")?;
    let (b, _) = store.add_title(TodoView::Personal, "Child")?;
    let mut list = List::new(store.load()?);
    acknowledge_all(&mut store)?;
    store.move_todo(&mut list, &[a, b])?;
    let moved = only_outline(&store)?;
    let (child, parent) = (list.items[0].key, list.items[1].key);
    store.nest(&mut list, child, parent)?;
    assert_eq!(store.acknowledge_changes(&[moved])?, 0);
    let nested = only_outline(&store)?;
    assert_eq!(store.acknowledge_changes(&[nested])?, 1);
    let parent = list.items[1].key;
    store.transfer(&mut list, parent, TodoView::Work)?;
    assert_eq!(store.acknowledge_changes(&[nested])?, 0);
    let transferred = only_outline(&store)?;
    store.undo(&mut list)?;
    assert_eq!(store.acknowledge_changes(&[transferred])?, 0);
    only_outline(&store)?;
    acknowledge_all(&mut store)?;
    Ok(())
}

#[test]
fn content_and_placement_coalesce_without_losing_either() -> Result<()> {
    let dir = tempdir()?;
    let mut store = Store::open(dir.path())?;
    let (a, _) = store.add_title(TodoView::Personal, "Title")?;
    let (b, _) = store.add_title(TodoView::Personal, "Other")?;
    acknowledge_all(&mut store)?;
    let draft = TodoDraft {
        title: "Unfinished".into(),
        ..TodoDraft::default()
    };
    store.protect_draft(&List::default(), &draft)?;
    let a = store.write(Some(a), Some(&todo("Title")))?;
    assert!(store.pending_changes()?.is_empty());

    let due = Deadline::Day("2027-01-15".parse()?);
    let a = store.write(
        Some(a),
        Some(&Todo {
            deadline: Some(due),
            ..todo("Title")
        }),
    )?;
    let content = store.pending_changes()?;
    assert_eq!(content.len(), 1);
    assert!(matches!(&content[0].change, Change::Upsert(t) if t.deadline == Some(due)));
    store.reorder(&[a, b])?;
    assert_eq!(store.acknowledge_changes(&[content[0].receipt])?, 0);
    let key = store.load()?[1].key;
    assert_eq!(pending(&store, a.id), key.revision);
    store.write(
        Some(key),
        Some(&Todo {
            done: true,
            description: "Notes".into(),
            ..todo("Renamed")
        }),
    )?;
    let merged = store.pending_changes()?;
    assert_eq!(merged.len(), 2);
    assert_eq!(
        merged[0].change,
        Change::Upsert(PortableTodo {
            id: a.id,
            title: "Renamed".into(),
            description: "Notes".into(),
            deadline: None,
            done: true,
        })
    );
    assert_eq!(store.acknowledge_changes(&[merged[0].receipt])?, 1);
    only_outline(&store)?;
    Ok(())
}

#[test]
fn failed_outline_write_rolls_back_both_the_edit_and_its_receipt() -> Result<()> {
    let dir = tempdir()?;
    let mut store = Store::open(dir.path())?;
    let (a, _) = store.add_title(TodoView::Personal, "Parent")?;
    let mut list = List::new(store.load()?);
    let before = store.pending_changes()?;
    let saved = store.portable_snapshot()?;
    store.db.execute_batch(
        "CREATE TEMP TRIGGER fail_outline BEFORE UPDATE ON change_tracking
         BEGIN SELECT RAISE(ABORT, 'outline failed'); END;",
    )?;
    let error = store
        .save_details(&mut list, Some(a), Some(todo("Edited")), &[subtask("New")])
        .unwrap_err();
    assert!(error.to_string().contains("outline failed"));
    assert_eq!(store.pending_changes()?, before);
    assert_eq!(store.portable_snapshot()?, saved);
    assert_eq!(list.items, store.load()?);
    Ok(())
}

#[test]
fn restored_databases_have_independent_receipts_and_no_echo() -> Result<()> {
    let source = tempdir()?;
    let target = tempdir()?;
    let mut a = Store::open(source.path())?;
    let mut b = Store::open(target.path())?;
    let (key, _) = a.add_title(TodoView::Personal, "Shared")?;
    b.restore_portable_snapshot(a.portable_snapshot()?)?;
    assert!(b.pending_changes()?.is_empty());
    acknowledge_all(&mut a)?;
    a.write(Some(key), Some(&todo("A")))?;
    b.write(Some(key), Some(&todo("B")))?;
    let local = a.pending_changes()?;
    let foreign = b.pending_changes()?;
    assert_eq!(pending(&a, key.id), pending(&b, key.id));
    // Failure on the second receipt must roll back the first acknowledgement.
    assert!(
        a.acknowledge_changes(&[local[0].receipt, foreign[0].receipt])
            .is_err()
    );
    assert_eq!(a.pending_changes()?, local);
    assert_eq!(b.pending_changes()?, foreign);
    Ok(())
}

#[test]
fn existing_enrollment_tracks_queue_changes_across_connections() -> Result<()> {
    use crate::{pairing::SyncKey, sync::SyncEngine};
    let dir = tempdir()?;
    let mut store = Store::open(dir.path())?;
    let (key, _) = store.add_title(TodoView::Personal, "Initial")?;
    SyncEngine::with_key(Store::open(dir.path())?, "test", &SyncKey::generate()?)?
        .enroll_fixture()?;
    let pending = store.pending_changes()?;
    // Reproduce an already enrolled v5 database from before queue tracking.
    store.db.execute_batch(
        "DROP TRIGGER queue_insert; DROP TRIGGER queue_revision; DROP TRIGGER queue_delete;
         DROP TABLE sync_queue_generation;",
    )?;
    let observer = Store::open(dir.path())?;
    assert_eq!(observer.pending_changes()?, pending);
    let initial = observer.sync_stamp()?;
    store.set_sync_paused(true)?;
    assert_eq!(observer.sync_stamp()?, initial);
    store.write(Some(key), Some(&todo("Edited")))?;
    let edited = observer.sync_stamp()?;
    assert_eq!(initial.0, edited.0);
    assert_ne!(initial.1, edited.1);
    let tx = store.db.transaction()?;
    tx.execute("DELETE FROM pending_changes", [])?;
    tx.rollback()?;
    assert_eq!(observer.sync_stamp()?, edited);
    let receipts: Vec<_> = store.pending_changes()?.iter().map(|p| p.receipt).collect();
    let tx = store.db.transaction()?;
    Store::acknowledge_in(&tx, &receipts)?;
    tx.commit()?;
    let cleared = observer.sync_stamp()?;
    assert_ne!(edited.1, cleared.1);
    store.add_title(TodoView::Work, "Work")?;
    assert_ne!(observer.sync_stamp()?.1, cleared.1);
    Ok(())
}

fn version_four(dir: &Path) -> Result<Connection> {
    let db = Connection::open(dir.join("todos.sqlite3"))?;
    db.execute_batch(include_str!("../../schema.sql"))?;
    db.execute_batch(include_str!("../../views.sql"))?;
    db.execute_batch(include_str!("../../subtasks.sql"))?;
    db.execute_batch(include_str!("../../drafts.sql"))?;
    Ok(db)
}

#[test]
fn version_four_upgrade_keeps_a_restored_baseline_clean() -> Result<()> {
    let dir = tempdir()?;
    let db = version_four(dir.path())?;
    db.execute(
        "INSERT INTO todos(id, title, description, done) VALUES (?1, 'Baseline', '', 0)",
        [Uuid::new_v4()],
    )?;
    db.execute("DELETE FROM pending_changes", [])?;
    drop(db);
    let mut store = Store::open(dir.path())?;
    assert!(store.pending_changes()?.is_empty());
    let mut list = List::new(store.load()?);
    store.toggle(&mut list, 0, |_| {})?;
    let changes = store.pending_changes()?;
    assert_eq!(changes.len(), 1);
    assert!(matches!(&changes[0].change, Change::Upsert(t) if t.done));
    Ok(())
}

#[test]
fn version_four_upgrade_preserves_pending_rows_and_establishes_an_outline() -> Result<()> {
    let dir = tempdir()?;
    let db = version_four(dir.path())?;
    let id = Uuid::new_v4();
    let deleted = Uuid::new_v4();
    db.execute(
        "INSERT INTO todos(id, revision, title, description, done, deleted)
         VALUES (?1, 7, 'Old', '', 0, 0), (?2, 4, '', '', 0, 1)",
        params![id, deleted],
    )?;
    drop(db);
    let mut store = Store::open(dir.path())?;
    assert_eq!(pending(&store, id), 7);
    assert_eq!(pending(&store, deleted), 4);
    let changes = store.pending_changes()?;
    assert_eq!(changes.len(), 3);
    assert!(changes.iter().any(|c| c.change == Change::Delete(deleted)));
    assert_eq!(
        changes[2].change,
        Change::Outline(store.portable_snapshot()?.outline().to_vec())
    );
    acknowledge_all(&mut store)?;
    assert!(Store::open(dir.path())?.pending_changes()?.is_empty());
    Ok(())
}
