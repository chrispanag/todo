//! Drop the client and connection. Only its SQLite directory and the relay
//! survive a restart. No saved request is passed back to the new client.
use super::*;

fn fail_progress(device: &Device) -> Result<()> {
    device.store.db.execute_batch(
        "CREATE TEMP TRIGGER fail_progress BEFORE UPDATE OF cursor ON sync_checkpoint
         BEGIN SELECT RAISE(ABORT, 'checkpoint interrupted'); END;",
    )?;
    Ok(())
}

#[test]
fn prepared_request_survives_restart_before_send_and_a_newer_edit() -> Result<()> {
    let (mut phone, mut mac, mut relay) = (Device::new()?, Device::new()?, Relay::default());
    let (key, _) = phone.store.add_title(TodoView::Personal, "Pack")?;
    let original = phone.prepare()?.unwrap().bytes;
    phone.store.write(Some(key), Some(&todo("Pack coats")))?;
    phone = phone.restart()?;
    converge(&mut phone, &mut mac, &mut relay)?;
    assert_eq!(relay.batches.len(), 2);
    assert_eq!(relay.batches[0], original);
    assert_eq!(mac.store.load()?[0].todo.title, "Pack coats");
    Ok(())
}

#[test]
fn acknowledgement_and_cursor_roll_back_together_after_remote_acceptance() -> Result<()> {
    let (mut phone, mut mac, mut relay) = (Device::new()?, Device::new()?, Relay::default());
    phone.store.add_title(TodoView::Personal, "Tickets")?;
    let pending = phone.store.pending_changes()?;
    fail_progress(&phone)?;
    let error = phone.sync(&mut relay).unwrap_err();
    assert!(error.to_string().contains("checkpoint interrupted"));
    assert_eq!(relay.batches.len(), 1);
    phone = phone.restart()?;
    assert_eq!(phone.cursor()?, 0);
    assert_eq!(phone.store.pending_changes()?, pending);
    assert_eq!(phone.prepare()?.unwrap().bytes, relay.batches[0]);
    converge(&mut phone, &mut mac, &mut relay)?;
    assert_eq!(relay.batches.len(), 1);
    assert_eq!(mac.store.load()?.len(), 1);
    Ok(())
}

#[test]
fn accepted_request_precedes_later_remote_edits_on_recovery() -> Result<()> {
    let (mut phone, mut mac, mut relay) = (Device::new()?, Device::new()?, Relay::default());
    let (key, _) = phone.store.add_title(TodoView::Personal, "Trip")?;
    {
        let sent = phone.prepare()?.unwrap();
        relay.append(sent.cursor, &sent.bytes)?;
    }
    mac.sync(&mut relay)?;
    let mut list = List::new(mac.store.load()?);
    mac.store.toggle(&mut list, 0, |_| {})?;
    mac.sync(&mut relay)?;
    phone.store.write(Some(key), Some(&todo("Train")))?;
    phone = phone.restart()?;
    mac = mac.restart()?;
    converge(&mut phone, &mut mac, &mut relay)?;
    let rows = mac.store.load()?;
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].todo,
        Todo {
            done: true,
            ..todo("Train")
        }
    );
    assert_eq!(relay.batches.len(), 3);
    Ok(())
}

#[test]
fn rejected_request_rebases_latest_changes_using_the_persisted_baseline() -> Result<()> {
    let (mut phone, mut mac, mut relay) = (Device::new()?, Device::new()?, Relay::default());
    let (key, _) = mac.store.add_title(TodoView::Personal, "Shared")?;
    converge(&mut mac, &mut phone, &mut relay)?;
    let local = phone.store.load()?[0].key;
    let revised = phone.store.write(Some(local), Some(&todo("Unsent")))?;
    let stale = phone.prepare()?.unwrap();
    phone.store.write(Some(revised), Some(&todo("Phone")))?;
    mac.store.write(Some(key), Some(&todo("Mac")))?;
    mac.sync(&mut relay)?;
    phone = phone.restart()?;
    phone.pull(&relay)?;
    phone = phone.restart()?;
    assert_eq!(phone.cursor()?, 2);
    assert!(phone.send(&mut relay, &stale).is_err());
    let copy_id = phone.store.load()?[1].key.id;
    converge(&mut phone, &mut mac, &mut relay)?;
    let rows = mac.store.load()?;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].todo.title, "Mac");
    assert_eq!(rows[1].key.id, copy_id);
    assert_eq!(rows[1].todo.title, "Phone (conflict copy)");
    assert_eq!(relay.batches.len(), 3);
    Ok(())
}

#[test]
fn checkpoint_failure_rolls_back_first_restore_and_incremental_merge() -> Result<()> {
    let (mut phone, mut mac, mut relay) = (Device::new()?, Device::new()?, Relay::default());
    let (key, _) = mac.store.add_title(TodoView::Personal, "One")?;
    mac.sync(&mut relay)?;
    fail_progress(&phone)?;
    assert!(phone.pull(&relay).is_err());
    phone = phone.restart()?;
    assert_eq!(phone.cursor()?, 0);
    assert!(phone.store.load()?.is_empty());
    phone.pull(&relay)?;
    let local = phone.store.load()?[0].key;
    phone.store.write(Some(local), Some(&todo("Phone")))?;
    let before = phone.store.portable_snapshot()?;
    let pending = phone.store.pending_changes()?;
    mac.store.write(Some(key), Some(&todo("Mac")))?;
    mac.sync(&mut relay)?;
    fail_progress(&phone)?;
    let error = phone.pull(&relay).unwrap_err();
    assert!(error.to_string().contains("checkpoint interrupted"));
    phone = phone.restart()?;
    assert_eq!(phone.cursor()?, 1);
    assert_eq!(phone.store.portable_snapshot()?, before);
    assert_eq!(phone.store.pending_changes()?, pending);
    converge(&mut phone, &mut mac, &mut relay)?;
    assert_eq!(phone.store.load()?.len(), 2);
    Ok(())
}

#[test]
fn restart_does_not_reset_a_bad_baseline_or_a_truncated_history() -> Result<()> {
    let (mut phone, mut relay) = (Device::new()?, Relay::default());
    phone.store.add_title(TodoView::Work, "Work")?;
    phone.sync(&mut relay)?;
    phone.store.add_title(TodoView::Personal, "Personal")?;
    let pending = phone.store.pending_changes()?;
    phone = phone.restart()?;
    assert!(phone.sync(&mut Relay::default()).is_err());
    phone
        .store
        .db
        .execute("UPDATE sync_checkpoint SET baseline=x'00'", [])?;
    phone = phone.restart()?;
    assert!(phone.sync(&mut relay).is_err());
    assert_eq!(phone.cursor()?, 1);
    assert_eq!(phone.store.pending_changes()?, pending);
    assert_eq!(relay.batches.len(), 1);
    Ok(())
}
