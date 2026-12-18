use super::*;

#[test]
fn only_encrypted_batches_reach_the_outbox_and_relay() -> Result<()> {
    let (mut phone, mut mac, mut relay) = Device::pair()?;
    let item = Todo {
        description: "Private booking reference".into(),
        ..todo("Confidential train tickets")
    };
    let key = phone.store.write(None, Some(&item))?;
    let changes: Vec<_> = phone
        .store
        .pending_changes()?
        .into_iter()
        .map(|p| p.change)
        .collect();
    let upload = phone.prepare()?.unwrap();
    // Even the same plaintext at the same slot gets an independent nonce.
    let other = mac.seal_fixture(&changes)?;
    assert_ne!(&upload.bytes[1..25], &other[1..25]);
    let staged: Vec<u8> =
        phone
            .store
            .db
            .query_row("SELECT batch FROM sync_checkpoint", [], |row| row.get(0))?;
    assert_eq!(staged, upload.bytes);
    phone = phone.restart()?;
    converge(&mut phone, &mut mac, &mut relay)?;
    assert_eq!(relay.batches, [staged]);
    for value in [&item.title, &item.description, &key.id.to_string()] {
        assert!(
            !relay.batches[0]
                .windows(value.len())
                .any(|w| w == value.as_bytes())
        );
    }
    assert_eq!(mac.store.load()?[0].todo, item);
    Ok(())
}

#[test]
fn unpaired_device_cannot_read_or_acknowledge_a_batch() -> Result<()> {
    let (mut sender, _, mut relay) = Device::pair()?;
    let (mut outsider, _, _) = Device::pair()?;
    sender.store.add_title(TodoView::Personal, "Private")?;
    sender.sync(&mut relay)?;
    outsider.store.add_title(TodoView::Work, "Local")?;
    let pending = outsider.store.pending_changes()?;
    let upload = outsider.prepare()?.unwrap();
    let error = outsider.sync(&mut relay).unwrap_err();
    assert_eq!(error.to_string(), "sync batch authentication failed");
    assert_eq!(outsider.cursor()?, 0);
    assert!(outsider.store.load()?.is_empty());
    assert_eq!(outsider.store.pending_changes()?, pending);
    assert_eq!(outsider.prepare()?.unwrap(), upload);
    assert_eq!(relay.batches.len(), 1);
    Ok(())
}

#[test]
fn invalid_envelopes_never_fall_back_to_plaintext() -> Result<()> {
    let (mut phone, mut mac, mut relay) = Device::pair()?;
    mac.store.add_title(TodoView::Work, "Do not disclose")?;
    let changes: Vec<_> = mac
        .store
        .pending_changes()?
        .into_iter()
        .map(|p| p.change)
        .collect();
    mac.sync(&mut relay)?;
    let valid = relay.batches[0].clone();
    let mut invalid = vec![
        vec![],
        valid[..24].to_vec(),
        valid[..valid.len() - 1].to_vec(),
        serde_json::to_vec(&changes)?,
    ];
    // Alter the version, nonce, encrypted content and authentication tag.
    for offset in [0, 1, 25, valid.len() - 1] {
        let mut bytes = valid.clone();
        bytes[offset] ^= 1;
        invalid.push(bytes);
    }
    for bytes in invalid {
        relay.batches[0] = bytes;
        assert!(phone.pull(&relay).is_err());
        assert_eq!(phone.cursor()?, 0);
        assert!(phone.store.portable_snapshot()?.todos().is_empty());
        assert!(phone.store.pending_changes()?.is_empty());
    }
    relay.batches[0] = valid;
    converge(&mut mac, &mut phone, &mut relay)
}

#[test]
fn rejected_suffix_rolls_back_an_earlier_acknowledgement() -> Result<()> {
    let (mut phone, mut mac, mut relay) = Device::pair()?;
    phone.store.add_title(TodoView::Personal, "First")?;
    let sent = phone.prepare()?.unwrap();
    let pending = phone.store.pending_changes()?;
    relay.append(sent.cursor, &sent.bytes)?;
    mac.pull(&relay)?;
    mac.store.add_title(TodoView::Personal, "Second")?;
    mac.sync(&mut relay)?;
    let second = relay.batches[1].clone();
    // The first envelope is valid, but cannot be replayed at position one.
    relay.batches[1] = relay.batches[0].clone();
    assert!(phone.pull(&relay).is_err());
    phone = phone.restart()?;
    assert_eq!(phone.cursor()?, 0);
    assert_eq!(phone.store.pending_changes()?, pending);
    assert_eq!(phone.prepare()?.unwrap(), sent);
    relay.batches[1] = second;
    converge(&mut phone, &mut mac, &mut relay)?;
    assert_eq!(relay.batches.len(), 2);
    Ok(())
}

#[test]
fn valid_batch_from_a_different_prefix_is_rejected_at_the_same_position() -> Result<()> {
    let (mut phone, mut mac, mut relay) = Device::pair()?;
    let mut fork = Relay::default();
    mac.store.add_title(TodoView::Personal, "Mac history")?;
    mac.sync(&mut relay)?;
    phone.store.add_title(TodoView::Personal, "Phone history")?;
    phone.sync(&mut fork)?;
    let key = phone.store.load()?[0].key;
    phone.store.write(Some(key), Some(&todo("Changed")))?;
    phone.sync(&mut fork)?;
    // Both clients have the same key. The only AAD difference is the previous tag.
    relay.batches.push(fork.batches[1].clone());
    mac = mac.restart()?;
    assert_eq!(
        mac.pull(&relay).unwrap_err().to_string(),
        "sync batch authentication failed"
    );
    assert_eq!(mac.cursor()?, 1);
    assert_eq!(mac.store.load()?[0].todo.title, "Mac history");
    Ok(())
}

#[test]
fn damaged_staged_ciphertext_is_never_forwarded() -> Result<()> {
    let (mut phone, _, mut relay) = Device::pair()?;
    phone.store.add_title(TodoView::Personal, "Local")?;
    let pending = phone.store.pending_changes()?;
    let mut bytes = phone.prepare()?.unwrap().bytes;
    bytes[25] ^= 1;
    phone
        .store
        .db
        .execute("UPDATE sync_checkpoint SET batch=?1", [bytes])?;
    phone = phone.restart()?;
    assert!(phone.sync(&mut relay).is_err());
    assert!(relay.batches.is_empty());
    assert_eq!(phone.cursor()?, 0);
    assert_eq!(phone.store.pending_changes()?, pending);
    Ok(())
}
