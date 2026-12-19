use super::*;
use simulator::{Device, Relay};

mod compaction;
#[cfg(target_os = "macos")]
mod development;
mod encryption;
mod recovery;
mod replacement;
mod simulator;
mod transport;

fn converge(first: &mut Device, second: &mut Device, relay: &mut Relay) -> Result<()> {
    first.sync(relay)?;
    second.sync(relay)?;
    let count = relay.batches.len();
    first.sync(relay)?;
    second.sync(relay)?;
    assert_eq!(relay.batches.len(), count, "a pull echoed changes");
    assert_eq!(
        first.store.portable_snapshot()?,
        second.store.portable_snapshot()?
    );
    for device in [first, second] {
        assert_eq!(device.cursor()?, count);
        assert!(device.store.pending_changes()?.is_empty());
    }
    Ok(())
}

#[test]
fn offline_additions_and_independent_edits_converge() -> Result<()> {
    let (mut phone, mut mac, mut relay) = Device::pair()?;
    phone.store.add_title(TodoView::Personal, "Tickets")?;
    mac.store.add_title(TodoView::Work, "Report")?;
    let stale = mac.prepare()?.unwrap();
    phone.sync(&mut relay)?;
    assert!(mac.send(&mut relay, &stale).is_err());
    assert_eq!(mac.store.pending_changes()?.len(), 2);
    converge(&mut mac, &mut phone, &mut relay)?;
    let ticket = phone.store.load()?[0].key;
    let report = mac.store.read_view(TodoView::Work)?[0].key;
    phone
        .store
        .write(Some(ticket), Some(&todo("Train tickets")))?;
    mac.store
        .write_for(TodoView::Work, Some(report), Some(&todo("Send report")))?;
    converge(&mut phone, &mut mac, &mut relay)?;
    assert_eq!(mac.store.load()?[0].todo.title, "Train tickets");
    assert_eq!(
        phone.store.read_view(TodoView::Work)?[0].todo.title,
        "Send report"
    );
    Ok(())
}

#[test]
fn lost_reply_and_retry_after_reopening_keep_a_newer_edit() -> Result<()> {
    let (mut phone, mut mac, mut relay) = Device::pair()?;
    let (key, _) = phone.store.add_title(TodoView::Personal, "Pack")?;
    let sent = phone.prepare()?.unwrap();
    // The relay stored the batch, but the reply never reached the phone.
    relay.append(sent.cursor, &sent.bytes)?;
    mac.sync(&mut relay)?;
    assert_eq!(mac.store.load()?[0].todo.title, "Pack");
    phone.store.write(Some(key), Some(&todo("Pack coats")))?;
    drop(sent);
    phone = phone.restart()?;
    // Only the old outline receipt still matches.
    assert_eq!(phone.pull(&relay)?, 1);
    assert_eq!(relay.batches.len(), 1);
    assert_eq!(phone.store.pending_changes()?.len(), 1);
    converge(&mut phone, &mut mac, &mut relay)?;
    assert_eq!(mac.store.load()?[0].todo.title, "Pack coats");
    assert_eq!(relay.batches.len(), 2);
    Ok(())
}

#[test]
fn reorder_nest_transfer_and_concurrent_completion_keep_local_drafts() -> Result<()> {
    let (mut phone, mut mac, mut relay) = Device::pair()?;
    let draft = TodoDraft {
        title: "Phone only".into(),
        ..TodoDraft::default()
    };
    phone.store.protect_draft(&List::default(), &draft)?;
    let (a, _) = mac.store.add_title(TodoView::Personal, "Parent")?;
    let (b, _) = mac.store.add_title(TodoView::Personal, "Child")?;
    converge(&mut mac, &mut phone, &mut relay)?;
    let mut list = List::new(mac.store.load()?);
    mac.store.move_todo(&mut list, &[a, b])?;
    let (child, parent) = (list.items[0].key, list.items[1].key);
    mac.store.nest(&mut list, child, parent)?;
    let parent = list.items[1].key;
    mac.store.transfer(&mut list, parent, TodoView::Work)?;
    let mut phone_list = List::new(phone.store.load()?);
    phone.store.toggle(&mut phone_list, 1, |_| {})?;
    converge(&mut mac, &mut phone, &mut relay)?;
    assert!(phone.store.load()?.is_empty());
    let rows = mac.store.read_view(TodoView::Work)?;
    assert_eq!(rows[0].key.id, b.id);
    assert_eq!(rows[0].todo.parent, Some(a.id));
    assert!(rows[0].todo.done);
    assert_eq!(phone.store.view(), TodoView::Personal);
    assert_eq!(
        phone.store.load_drafts(TodoView::Personal)?[0].title,
        draft.title
    );
    assert!(mac.store.load_drafts(TodoView::Personal)?.is_empty());
    Ok(())
}

#[test]
fn deletion_and_undo_cross_devices_without_resurrection_or_new_ids() -> Result<()> {
    let (mut phone, mut mac, mut relay) = Device::pair()?;
    let (key, _) = mac.store.add_title(TodoView::Personal, "Book")?;
    converge(&mut mac, &mut phone, &mut relay)?;
    let mut list = List::new(phone.store.load()?);
    phone.store.delete(&mut list, 0)?;
    converge(&mut phone, &mut mac, &mut relay)?;
    assert_eq!(mac.store.portable_snapshot()?.deleted(), &[key.id]);
    assert!(mac.store.load()?.is_empty());
    phone.store.undo(&mut list)?;
    converge(&mut phone, &mut mac, &mut relay)?;
    assert_eq!(mac.store.load()?[0].key.id, key.id);
    assert!(mac.store.portable_snapshot()?.deleted().is_empty());
    Ok(())
}

#[test]
fn malformed_batch_and_failed_install_leave_the_cursor_retryable() -> Result<()> {
    let (mut phone, mut mac, mut relay) = Device::pair()?;
    mac.store.add_title(TodoView::Personal, "Baseline")?;
    converge(&mut mac, &mut phone, &mut relay)?;
    let before = phone.store.portable_snapshot()?;
    mac.store.add_title(TodoView::Personal, "First")?;
    mac.store.add_title(TodoView::Work, "Second")?;
    let mut incomplete: Vec<_> = mac
        .store
        .pending_changes()?
        .into_iter()
        .map(|p| p.change)
        .collect();
    incomplete.retain(|c| !matches!(c, Change::Outline(_)));
    let invalid = mac.seal_fixture(&incomplete)?;
    mac.sync(&mut relay)?;
    let intact = std::mem::replace(&mut relay.batches[1], invalid);
    assert!(
        phone
            .pull(&relay)
            .unwrap_err()
            .to_string()
            .contains("Missing todo placement")
    );
    assert_eq!(phone.cursor()?, 1);
    relay.batches[1] = intact;
    phone.store.db.execute_batch(
        "CREATE TEMP TRIGGER fail_second BEFORE INSERT ON todos WHEN NEW.title='Second'
         BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
    )?;
    assert!(
        phone
            .pull(&relay)
            .unwrap_err()
            .to_string()
            .contains("disk full")
    );
    assert_eq!(phone.cursor()?, 1);
    assert_eq!(phone.store.portable_snapshot()?, before);
    assert!(phone.store.pending_changes()?.is_empty());
    phone.store.db.execute_batch("DROP TRIGGER fail_second")?;
    converge(&mut phone, &mut mac, &mut relay)
}

#[test]
fn matching_offline_edits_need_only_one_upload() -> Result<()> {
    let (mut phone, mut mac, mut relay) = Device::pair()?;
    mac.store.add_title(TodoView::Personal, "Call")?;
    converge(&mut mac, &mut phone, &mut relay)?;
    for device in [&mut mac, &mut phone] {
        let mut list = List::new(device.store.load()?);
        device.store.toggle(&mut list, 0, |_| {})?;
    }
    converge(&mut phone, &mut mac, &mut relay)?;
    assert_eq!(relay.batches.len(), 2);
    assert!(mac.store.load()?[0].todo.done);
    Ok(())
}

#[test]
fn concurrent_reorder_and_nesting_both_survive() -> Result<()> {
    let (mut phone, mut mac, mut relay) = Device::pair()?;
    for name in ["First", "Second", "Third"] {
        mac.store.add_title(TodoView::Personal, name)?;
    }
    converge(&mut mac, &mut phone, &mut relay)?;
    let mut list = List::new(mac.store.load()?);
    let keys = [list.items[0].key, list.items[1].key];
    mac.store.move_todo(&mut list, &keys)?;
    let mut list = List::new(phone.store.load()?);
    let (child, parent) = (list.items[1].key, list.items[2].key);
    phone.store.nest(&mut list, child, parent)?;
    converge(&mut mac, &mut phone, &mut relay)?;
    let rows = phone.store.load()?;
    assert_eq!(rows[0].key.id, child.id);
    assert_eq!(rows[0].todo.parent, Some(parent.id));
    assert_eq!(rows[1].key.id, keys[0].id);
    Ok(())
}

#[test]
fn independent_fields_merge_in_either_upload_order() -> Result<()> {
    for phone_first in [true, false] {
        let (mut phone, mut mac, mut relay) = Device::pair()?;
        let initial = Todo {
            deadline: Some(Deadline::Day("2027-01-15".parse()?)),
            ..todo("Trip")
        };
        let a = mac.store.write(None, Some(&initial))?;
        converge(&mut mac, &mut phone, &mut relay)?;
        let b = phone.store.load()?[0].key;
        mac.store.write(Some(a), Some(&todo("Train")))?;
        phone.store.write(
            Some(b),
            Some(&Todo {
                done: true,
                description: "Platform 2".into(),
                ..initial
            }),
        )?;
        if phone_first {
            converge(&mut phone, &mut mac, &mut relay)?;
        } else {
            converge(&mut mac, &mut phone, &mut relay)?;
        }
        let rows = phone.store.load()?;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].key.id, a.id);
        assert_eq!(
            rows[0].todo,
            Todo {
                done: true,
                description: "Platform 2".into(),
                ..todo("Train")
            }
        );
    }
    Ok(())
}

#[test]
fn conflicting_fields_keep_one_copy_across_rollback_and_retry() -> Result<()> {
    let (mut phone, mut mac, mut relay) = Device::pair()?;
    let key = mac.store.write(None, Some(&todo("Shared")))?;
    converge(&mut mac, &mut phone, &mut relay)?;
    let local = phone.store.load()?[0].key;
    mac.store.write(
        Some(key),
        Some(&Todo {
            deadline: Some(Deadline::Day("2027-01-01".parse()?)),
            description: "Office".into(),
            ..todo("Mac")
        }),
    )?;
    let edit = Todo {
        deadline: Some(Deadline::Day("2027-01-02".parse()?)),
        done: true,
        ..todo("Phone")
    };
    phone.store.write(Some(local), Some(&edit))?;
    mac.sync(&mut relay)?;
    let before = phone.store.portable_snapshot()?;
    let queue = phone.store.pending_changes()?;
    phone.store.db.execute_batch(
        "CREATE TEMP TRIGGER fail_copy BEFORE INSERT ON todos
         BEGIN SELECT RAISE(ABORT, 'no space for copy'); END;",
    )?;
    assert!(
        phone
            .pull(&relay)
            .unwrap_err()
            .to_string()
            .contains("no space for copy")
    );
    assert_eq!(phone.cursor()?, 1);
    assert_eq!(phone.store.portable_snapshot()?, before);
    assert_eq!(phone.store.pending_changes()?, queue);
    phone.store.db.execute_batch("DROP TRIGGER fail_copy")?;
    phone.pull(&relay)?;
    let resolved = phone.store.load()?;
    assert_eq!(resolved.len(), 2);
    assert_eq!(resolved[0].key.id, key.id);
    assert_eq!(
        resolved[0].todo,
        Todo {
            deadline: Some(Deadline::Day("2027-01-01".parse()?)),
            description: "Office".into(),
            done: true,
            ..todo("Mac")
        }
    );
    assert_eq!(
        resolved[1].todo,
        Todo {
            title: "Phone (conflict copy)".into(),
            ..edit
        }
    );
    let sent = phone.prepare()?.unwrap();
    relay.append(sent.cursor, &sent.bytes)?;
    drop(sent);
    phone = phone.restart()?;
    assert_eq!(phone.pull(&relay)?, 3);
    converge(&mut phone, &mut mac, &mut relay)?;
    let rows = mac.store.load()?;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].key.id, resolved[1].key.id);
    assert_eq!(relay.batches.len(), 3);
    Ok(())
}

#[test]
fn delete_versus_edit_preserves_tombstone_and_recovers_the_edit() -> Result<()> {
    for delete_first in [true, false] {
        let (mut phone, mut mac, mut relay) = Device::pair()?;
        let (a, _) = mac.store.add_title(TodoView::Work, "Trip")?;
        converge(&mut mac, &mut phone, &mut relay)?;
        let b = phone.store.read_view(TodoView::Work)?[0].key;
        mac.store.write_for(TodoView::Work, Some(a), None)?;
        phone
            .store
            .write_for(TodoView::Work, Some(b), Some(&todo("Tickets")))?;
        if delete_first {
            converge(&mut mac, &mut phone, &mut relay)?;
        } else {
            converge(&mut phone, &mut mac, &mut relay)?;
        }
        let snapshot = mac.store.portable_snapshot()?;
        assert_eq!(snapshot.deleted(), &[a.id]);
        assert_eq!(snapshot.todos().len(), 1);
        assert_eq!(snapshot.todos()[0].title, "Tickets (conflict copy)");
        assert_ne!(snapshot.todos()[0].id, a.id);
        assert_eq!(snapshot.outline()[0].view, TodoView::Work);
        assert!(snapshot.outline()[0].parent.is_none());
    }
    Ok(())
}

#[test]
fn opposite_nesting_keeps_the_accepted_link_without_a_cycle() -> Result<()> {
    let (mut phone, mut mac, mut relay) = Device::pair()?;
    let (a, _) = mac.store.add_title(TodoView::Personal, "A")?;
    let (b, _) = mac.store.add_title(TodoView::Personal, "B")?;
    converge(&mut mac, &mut phone, &mut relay)?;
    let mut list = List::new(mac.store.load()?);
    mac.store.nest(&mut list, a, b)?;
    let mut list = List::new(phone.store.load()?);
    let (other, parent) = (list.items[1].key, list.items[0].key);
    phone.store.nest(&mut list, other, parent)?;
    converge(&mut mac, &mut phone, &mut relay)?;
    let rows = phone.store.load()?;
    assert_eq!(rows[0].todo.parent, Some(b.id));
    assert_eq!(rows[1].todo.parent, None);
    assert_eq!(relay.batches.len(), 2);
    Ok(())
}

#[test]
fn unrelated_reorders_combine_and_overlapping_moves_keep_relay_order() -> Result<()> {
    for overlap in [false, true] {
        let (mut phone, mut mac, mut relay) = Device::pair()?;
        for title in ["A", "B", "C", "D"] {
            mac.store.add_title(TodoView::Personal, title)?;
        }
        converge(&mut mac, &mut phone, &mut relay)?;
        let rows = mac.store.load()?;
        mac.store.reorder(&[rows[0].key, rows[1].key])?;
        let rows = phone.store.load()?;
        let i = if overlap { 1 } else { 2 };
        phone.store.reorder(&[rows[i].key, rows[i + 1].key])?;
        mac.store.add_title(TodoView::Personal, "E")?;
        phone.store.add_title(TodoView::Personal, "F")?;
        converge(&mut mac, &mut phone, &mut relay)?;
        let titles: Vec<_> = mac
            .store
            .load()?
            .into_iter()
            .map(|r| r.todo.title)
            .collect();
        let expected = if overlap {
            ["B", "A", "C", "D", "E", "F"]
        } else {
            ["B", "A", "D", "C", "E", "F"]
        };
        assert_eq!(titles, expected);
    }
    Ok(())
}

#[test]
fn a_new_child_survives_its_parent_being_deleted_or_moved_offline() -> Result<()> {
    for transfer in [true, false] {
        for parent_first in [true, false] {
            let (mut phone, mut mac, mut relay) = Device::pair()?;
            let (parent, _) = mac.store.add_title(TodoView::Personal, "Trip")?;
            converge(&mut mac, &mut phone, &mut relay)?;
            let child = phone.store.write(
                None,
                Some(&Todo {
                    parent: Some(parent.id),
                    ..todo("Tickets")
                }),
            )?;
            let mut list = List::new(mac.store.load()?);
            if transfer {
                mac.store.transfer(&mut list, parent, TodoView::Work)?;
            } else {
                mac.store.delete(&mut list, 0)?;
            }
            if parent_first {
                converge(&mut mac, &mut phone, &mut relay)?;
            } else {
                converge(&mut phone, &mut mac, &mut relay)?;
            }
            let rows = phone.store.load()?;
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].key.id, child.id);
            assert!(rows[0].todo.parent.is_none());
            if transfer {
                assert_eq!(phone.store.read_view(TodoView::Work)?[0].key.id, parent.id);
            } else {
                assert_eq!(phone.store.portable_snapshot()?.deleted(), &[parent.id]);
            }
        }
    }
    Ok(())
}

#[test]
fn a_conflict_copy_is_stable_when_another_upload_wins_the_retry() -> Result<()> {
    let (mut phone, mut mac, mut relay) = Device::pair()?;
    let (key, _) = mac.store.add_title(TodoView::Personal, "Shared")?;
    converge(&mut mac, &mut phone, &mut relay)?;
    let other = phone.store.load()?[0].key;
    mac.store.write(Some(key), Some(&todo("Mac")))?;
    phone.store.write(Some(other), Some(&todo("Phone")))?;
    mac.sync(&mut relay)?;
    phone.pull(&relay)?;
    let copy = phone.store.load()?[1].key;
    let stale = phone.prepare()?.unwrap();
    // Only the new copy and its placement need to travel.
    assert_eq!(phone.store.pending_changes()?.len(), 2);
    mac.store.add_title(TodoView::Personal, "New")?;
    mac.sync(&mut relay)?;
    assert!(phone.send(&mut relay, &stale).is_err());
    converge(&mut phone, &mut mac, &mut relay)?;
    let rows = mac.store.load()?;
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].todo.title, "Mac");
    assert_eq!(rows[1].todo.title, "New");
    assert_eq!(rows[2].key.id, copy.id);
    assert_eq!(rows[2].todo.title, "Phone (conflict copy)");
    Ok(())
}

#[test]
fn cloudkit_transports_encrypted_changes_between_two_persistent_stores() -> Result<()> {
    use crate::cloudkit::tests::Fake;
    use crate::pairing::SyncKey;
    use crate::sync::{SyncEngine, Transport};
    use pollster::block_on;

    let cloud = Fake::new();
    let mut first = cloud.open()?;
    let mut second = cloud.open()?;
    let key = SyncKey::generate()?;
    let phone_dir = tempdir()?;
    let mac_dir = tempdir()?;
    let phone_store = || Store::open(phone_dir.path());
    let mac_store = || Store::open(mac_dir.path());
    let mut phone = SyncEngine::with_key(phone_store()?, first.scope(), &key)?;
    let mut mac = SyncEngine::with_key(mac_store()?, second.scope(), &key)?;
    let title = "Confidential phone task";
    phone_store()?.add_title(TodoView::Personal, title)?;
    cloud.fault("lost-reply");
    assert!(block_on(phone.sync(&mut first)).is_err());
    assert_eq!(phone.cursor()?, 0);
    assert!(!phone_store()?.pending_changes()?.is_empty());
    drop(phone);
    cloud.fault("");
    let batch = block_on(second.fetch(0))?.batches.remove(0);
    assert!(
        !batch
            .windows(title.len())
            .any(|window| window == title.as_bytes())
    );
    mac_store()?.add_title(TodoView::Work, "Mac task")?;
    block_on(mac.sync(&mut second))?;
    let mut phone = SyncEngine::with_key(phone_store()?, first.scope(), &key)?;
    let report = block_on(phone.sync(&mut first))?;
    assert_eq!((report.cursor, report.accepted), (2, 0));
    assert_eq!(mac_store()?.load()?[0].todo.title, title);
    assert_eq!(
        phone_store()?.read_view(TodoView::Work)?[0].todo.title,
        "Mac task"
    );
    assert_eq!(
        phone_store()?.portable_snapshot()?,
        mac_store()?.portable_snapshot()?
    );
    assert!(phone_store()?.pending_changes()?.is_empty());
    Ok(())
}
