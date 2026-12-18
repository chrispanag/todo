use super::*;
use simulator::{Device, Relay};

mod simulator;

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
        assert_eq!(device.cursor, count);
        assert!(device.store.pending_changes()?.is_empty());
    }
    Ok(())
}

#[test]
fn offline_additions_and_independent_edits_converge() -> Result<()> {
    let (mut phone, mut mac, mut relay) = (Device::new()?, Device::new()?, Relay::default());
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
    let (mut phone, mut mac, mut relay) = (Device::new()?, Device::new()?, Relay::default());
    let (key, _) = phone.store.add_title(TodoView::Personal, "Pack")?;
    let sent = phone.prepare()?.unwrap();
    // The relay stored the batch, but the reply never reached the phone.
    relay.append(sent.cursor, &sent.bytes)?;
    mac.sync(&mut relay)?;
    assert_eq!(mac.store.load()?[0].todo.title, "Pack");
    phone.store.write(Some(key), Some(&todo("Pack coats")))?;
    phone.store = Store::open(phone.dir.path())?;
    // Only the old outline receipt still matches.
    assert_eq!(phone.send(&mut relay, &sent)?, 1);
    assert_eq!(relay.batches.len(), 1);
    assert_eq!(phone.store.pending_changes()?.len(), 1);
    converge(&mut phone, &mut mac, &mut relay)?;
    assert_eq!(mac.store.load()?[0].todo.title, "Pack coats");
    assert_eq!(relay.batches.len(), 2);
    Ok(())
}

#[test]
fn reorder_nest_transfer_and_concurrent_completion_keep_local_drafts() -> Result<()> {
    let (mut phone, mut mac, mut relay) = (Device::new()?, Device::new()?, Relay::default());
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
    let (mut phone, mut mac, mut relay) = (Device::new()?, Device::new()?, Relay::default());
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
fn competing_edits_and_delete_versus_edit_pause_without_data_loss() -> Result<()> {
    for delete in [false, true] {
        let (mut phone, mut mac, mut relay) = (Device::new()?, Device::new()?, Relay::default());
        let (key, _) = mac.store.add_title(TodoView::Personal, "Shared")?;
        converge(&mut mac, &mut phone, &mut relay)?;
        let local = phone.store.load()?[0].key;
        phone.store.write(Some(local), Some(&todo("Phone")))?;
        mac.store
            .write(Some(key), (!delete).then(|| todo("Mac")).as_ref())?;
        mac.sync(&mut relay)?;
        let before = phone.store.portable_snapshot()?;
        let queue = phone.store.pending_changes()?;
        let err = phone.sync(&mut relay).unwrap_err();
        assert!(err.to_string().contains("todo conflict"));
        assert_eq!(phone.cursor, 1);
        assert_eq!(relay.batches.len(), 2);
        assert_eq!(phone.store.portable_snapshot()?, before);
        assert_eq!(phone.store.pending_changes()?, queue);
    }
    Ok(())
}

#[test]
fn malformed_batch_and_failed_install_leave_the_cursor_retryable() -> Result<()> {
    let (mut phone, mut mac, mut relay) = (Device::new()?, Device::new()?, Relay::default());
    mac.store.add_title(TodoView::Personal, "Baseline")?;
    converge(&mut mac, &mut phone, &mut relay)?;
    let before = phone.store.portable_snapshot()?;
    mac.store.add_title(TodoView::Personal, "First")?;
    mac.store.add_title(TodoView::Work, "Second")?;
    mac.sync(&mut relay)?;
    let intact = relay.batches.pop().unwrap();
    let mut incomplete: Vec<Change> = serde_json::from_slice(&intact)?;
    incomplete.retain(|c| !matches!(c, Change::Outline(_)));
    relay.batches.push(serde_json::to_vec(&incomplete)?);
    assert!(phone.pull(&relay).is_err());
    assert_eq!(phone.cursor, 1);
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
    assert_eq!(phone.cursor, 1);
    assert_eq!(phone.store.portable_snapshot()?, before);
    assert!(phone.store.pending_changes()?.is_empty());
    phone.store.db.execute_batch("DROP TRIGGER fail_second")?;
    converge(&mut phone, &mut mac, &mut relay)
}

#[test]
fn matching_offline_edits_need_only_one_upload() -> Result<()> {
    let (mut phone, mut mac, mut relay) = (Device::new()?, Device::new()?, Relay::default());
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
fn incompatible_outlines_keep_both_devices_intact() -> Result<()> {
    let (mut phone, mut mac, mut relay) = (Device::new()?, Device::new()?, Relay::default());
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
    let local = phone.store.portable_snapshot()?;
    let queue = phone.store.pending_changes()?;
    let remote = mac.store.portable_snapshot()?;
    mac.sync(&mut relay)?;
    let err = phone.sync(&mut relay).unwrap_err();
    assert!(err.to_string().contains("outline conflict"));
    assert_eq!(phone.store.portable_snapshot()?, local);
    assert_eq!(phone.store.pending_changes()?, queue);
    assert_eq!(mac.store.portable_snapshot()?, remote);
    assert_eq!(phone.cursor, 1);
    assert_eq!(relay.batches.len(), 2);
    Ok(())
}
