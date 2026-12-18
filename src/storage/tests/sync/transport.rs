//! Exercise the public sync pass across transport boundaries. Deliver one
//! batch per page and intervene between fetch, append and read-back.
use super::*;
use crate::pairing::SyncKey;
use crate::sync::{AppendOutcome, Page, SyncEngine, SyncReport, Transport};
use pollster::block_on;
use simulator::SCOPE;

#[derive(Default)]
struct Network {
    relay: Relay,
    scope: Option<&'static str>,
    missing_page: Option<usize>,
    on_append: Option<Interruption>,
}

enum Interruption {
    CompetingWrite(Vec<u8>),
    LocalEdit(PathBuf, Key),
    LostReply,
    InvisibleWrite,
    SwitchAccount,
}

impl Transport for Network {
    fn scope(&self) -> &str {
        self.scope.unwrap_or(SCOPE)
    }

    async fn fetch(&self, cursor: usize) -> Result<Page> {
        let batches = self
            .relay
            .batches
            .get(cursor)
            .filter(|_| self.missing_page != Some(cursor))
            .cloned()
            .into_iter()
            .collect();
        Ok(Page {
            head: self.relay.batches.len(),
            batches,
        })
    }

    async fn append(&mut self, cursor: usize, bytes: &[u8]) -> Result<AppendOutcome> {
        match self.on_append.take() {
            Some(Interruption::CompetingWrite(other)) => self.relay.append(cursor, &other)?,
            Some(Interruption::LocalEdit(path, key)) => {
                Store::open(&path)?.write(Some(key), Some(&todo("Newer")))?;
            }
            Some(Interruption::LostReply) => {
                self.relay.append(cursor, bytes)?;
                bail!("connection closed");
            }
            Some(Interruption::InvisibleWrite) => return Ok(AppendOutcome::Accepted),
            Some(Interruption::SwitchAccount) => self.scope = Some("different account"),
            None => {}
        }
        Transport::append(&mut self.relay, cursor, bytes).await
    }
}

fn run(device: &mut Device, network: &mut Network) -> Result<SyncReport> {
    fn require_send<T: Send>(value: T) -> T {
        value
    }
    block_on(require_send(device.engine.sync(network)))
}

#[test]
fn append_race_rebases_and_retries_in_the_same_pass() -> Result<()> {
    let (mut phone, mut mac, _) = Device::pair()?;
    phone.store.add_title(TodoView::Personal, "Phone")?;
    mac.store.add_title(TodoView::Work, "Mac")?;
    let winner = mac.prepare()?.unwrap().bytes;
    let mut net = Network {
        on_append: Some(Interruption::CompetingWrite(winner.clone())),
        ..Network::default()
    };
    assert_eq!(
        run(&mut phone, &mut net)?,
        SyncReport {
            cursor: 2,
            accepted: 1,
            conflicts: 1
        }
    );
    assert_eq!(net.relay.batches[0], winner);
    converge(&mut mac, &mut phone, &mut net.relay)?;
    assert_eq!(mac.store.portable_snapshot()?.todos().len(), 2);
    Ok(())
}

#[test]
fn another_connection_can_edit_while_an_append_is_in_flight() -> Result<()> {
    let (mut phone, mut mac, _) = Device::pair()?;
    let (key, _) = phone.store.add_title(TodoView::Personal, "First")?;
    let mut net = Network {
        on_append: Some(Interruption::LocalEdit(phone.dir.path().to_owned(), key)),
        ..Network::default()
    };
    assert_eq!(run(&mut phone, &mut net)?.accepted, 2);
    run(&mut mac, &mut net)?;
    assert_eq!(mac.store.load()?[0].todo.title, "Newer");
    assert_eq!(net.relay.batches.len(), 2);
    Ok(())
}

#[test]
fn missing_second_page_does_not_commit_the_first_or_ack_its_receipts() -> Result<()> {
    let (mut phone, mut mac, mut relay) = Device::pair()?;
    phone.store.add_title(TodoView::Personal, "Local")?;
    let sent = phone.prepare()?.unwrap();
    let pending = phone.store.pending_changes()?;
    relay.append(sent.cursor, &sent.bytes)?;
    mac.store.add_title(TodoView::Work, "Second")?;
    mac.sync(&mut relay)?;
    let mut net = Network {
        relay,
        missing_page: Some(1),
        ..Network::default()
    };
    assert!(run(&mut phone, &mut net).is_err());
    phone = phone.restart()?;
    assert_eq!(phone.cursor()?, 0);
    assert_eq!(phone.store.pending_changes()?, pending);
    assert_eq!(phone.prepare()?.unwrap(), sent);
    net.missing_page = None;
    assert_eq!(run(&mut phone, &mut net)?.cursor, 2);
    assert_eq!(
        phone.store.portable_snapshot()?,
        mac.store.portable_snapshot()?
    );
    assert!(phone.store.pending_changes()?.is_empty());
    Ok(())
}

#[test]
fn ambiguous_write_requires_read_back_before_acknowledgement() -> Result<()> {
    for fault in [
        Interruption::LostReply,
        Interruption::InvisibleWrite,
        Interruption::SwitchAccount,
    ] {
        let (mut phone, _, _) = Device::pair()?;
        phone.store.add_title(TodoView::Personal, "Local")?;
        let sent = phone.prepare()?.unwrap();
        let pending = phone.store.pending_changes()?;
        let mut net = Network {
            on_append: Some(fault),
            ..Network::default()
        };
        assert!(run(&mut phone, &mut net).is_err());
        assert_eq!(phone.cursor()?, 0);
        assert_eq!(phone.store.pending_changes()?, pending);
        if net.scope() != SCOPE {
            assert!(run(&mut phone, &mut net).is_err());
            net.scope = None;
        }
        phone = phone.restart()?;
        assert_eq!(phone.prepare()?.unwrap(), sent);
        run(&mut phone, &mut net)?;
        assert_eq!(net.relay.batches, [sent.bytes]);
        assert!(phone.store.pending_changes()?.is_empty());
    }
    Ok(())
}

#[test]
fn enrollment_publishes_restored_rows_and_tombstones_only_once() -> Result<()> {
    let dir = tempdir()?;
    let mut source = Store::open(dir.path())?;
    source.add_title(TodoView::Work, "Keep")?;
    let deleted = source.write(None, Some(&todo("Removed")))?;
    source.write(Some(deleted), None)?;
    let snapshot = source.portable_snapshot()?;
    let target = tempdir()?;
    let mut restored = Store::open(target.path())?;
    restored.restore_portable_snapshot(snapshot.clone())?;
    assert!(restored.pending_changes()?.is_empty());
    assert!(!crate::sync::enrolled(&restored.db)?);

    let key = SyncKey::generate()?;
    let mut mac = Device::open(target, key.clone())?;
    let mut phone = Device::open(tempdir()?, key)?;
    assert!(
        phone
            .store
            .restore_portable_snapshot(snapshot.clone())
            .is_err()
    );
    let receipt = restored.pending_changes()?[0].receipt;
    assert!(restored.acknowledge_changes(&[receipt]).is_err());
    let mut relay = Relay::default();
    mac.sync(&mut relay)?;
    mac = mac.restart()?;
    assert!(mac.store.pending_changes()?.is_empty());
    converge(&mut mac, &mut phone, &mut relay)?;
    assert_eq!(phone.store.portable_snapshot()?, snapshot);
    assert_eq!(relay.batches.len(), 1);
    Ok(())
}

#[test]
fn checkpoint_rejects_another_account_or_key_even_before_first_upload() -> Result<()> {
    let dir = tempdir()?;
    let key = SyncKey::generate()?;
    let open = |scope, key: &SyncKey| SyncEngine::with_key(Store::open(dir.path())?, scope, key);
    assert!(open(" ", &key).is_err());
    let mut engine = open(SCOPE, &key)?;
    engine.store.add_title(TodoView::Personal, "Local")?;
    let original = engine.prepare()?.unwrap();
    drop(engine);
    assert!(open("other account", &key).is_err());
    assert!(open(SCOPE, &SyncKey::generate()?).is_err());
    assert_eq!(open(SCOPE, &key)?.prepare()?.unwrap(), original);
    Ok(())
}
