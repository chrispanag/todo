//! One scenario for the signed Development container and the local regression test.
use super::*;
use crate::{
    cloudkit::{CloudKitTransport, development, tests::Fake},
    pairing::SyncKey,
    sync::{SyncEngine, Transport, compaction::is_snapshot},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use pollster::block_on;
use sha2::{Digest, Sha256};
use tempfile::TempDir;

const END: usize = 194; // 64 retired, followed by 128 removable slots and two more.
const BODY: usize = 270 * 1024;

struct Client<'a> {
    dir: TempDir,
    key: &'a SyncKey,
    connect: &'a dyn Fn() -> Result<CloudKitTransport>,
    original: Uuid,
    deleted: Uuid,
}

impl<'a> Client<'a> {
    fn join(
        connect: &'a dyn Fn() -> Result<CloudKitTransport>,
        key: &'a SyncKey,
        role: &str,
    ) -> Result<Self> {
        let dir = tempdir()?;
        let mut cloud = connect()?;
        let mut engine = SyncEngine::with_key(Store::open(dir.path())?, cloud.scope(), key)?;
        if role == "writer" {
            ensure!(
                block_on(cloud.fetch(0))?.head == 0,
                "Test history already in use"
            );
            engine.store.add_title(TodoView::Personal, "Original")?;
            engine.store.add_title(TodoView::Work, "Delete")?;
        }
        ensure!(
            block_on(engine.sync(&mut cloud))?.cursor == 1,
            "Expected initial batch"
        );
        let original = engine.store.load()?[0].key;
        let deleted = engine.store.read_view(TodoView::Work)?[0].key;
        if role == "offline" {
            engine.store.write(Some(original), Some(&todo("Offline")))?;
            engine.store.add_title(TodoView::Work, "Only offline")?;
            ensure!(engine.prepare()?.is_some() && engine.store.sync_pending()? == Some(true));
        }
        // Close both SQLite and the transport. In particular the offline client
        // does no more work until the other two have finished compaction.
        eprintln!("{role} enrolled at 1");
        Ok(Self {
            dir,
            key,
            connect,
            original: original.id,
            deleted: deleted.id,
        })
    }

    fn reopen(&self) -> Result<(SyncEngine, CloudKitTransport)> {
        let cloud = (self.connect)()?;
        let engine = SyncEngine::with_key(Store::open(self.dir.path())?, cloud.scope(), self.key)?;
        Ok((engine, cloud))
    }

    fn grow_and_interrupt(&self) -> Result<()> {
        let (mut writer, mut cloud) = self.reopen()?;
        let gone = writer.store.read_view(TodoView::Work)?[0].key;
        writer.store.write_for(TodoView::Work, Some(gone), None)?;
        for cursor in 2..=END {
            let item = writer.store.load()?[0].key;
            writer
                .store
                .write(Some(item), Some(&todo(&format!("Online {cursor}"))))?;
            if cursor > END - 2 {
                // Both batches fit inline. Only the combined snapshot needs an asset.
                writer.store.write_for(
                    TodoView::Work,
                    None,
                    Some(&Todo {
                        description: "x".repeat(BODY),
                        ..todo(&format!("Payload {cursor}"))
                    }),
                )?;
            }
            let report =
                block_on(writer.sync(&mut cloud)).with_context(|| format!("batch {cursor}"))?;
            ensure!(report.cursor == cursor && report.accepted == 1 && report.conflicts == 0);
            if cursor % 10 == 0 || cursor == 64 || cursor == END {
                eprintln!("Verified head {cursor}");
            }
            if cursor == 64 {
                block_on(writer.compact(&mut cloud))?;
                let root = block_on(cloud.fetch(0))?;
                ensure!(root.head == 64 && is_snapshot(&root.batches[0]));
                development::check_deleted(&cloud, 64)?;
                eprintln!("Compacted through 64");
            }
        }
        block_on(writer.compact(&mut cloud))?;
        let root = block_on(cloud.fetch(0))?;
        ensure!(root.head == END && is_snapshot(&root.batches[0]));
        ensure!(root.batches[0].len() > 512 * 1024);
        development::check_asset(&cloud)?;
        development::check_deleted(&cloud, 192)?;
        let tail = block_on(cloud.fetch(192))?;
        ensure!(
            tail.batches.len() == 2
                && tail
                    .batches
                    .iter()
                    .all(|b| !is_snapshot(b) && b.len() < 512 * 1024)
        );
        // Stop between the two atomic passes. No scheduling or in-memory
        // compaction state carries over to the device completing cleanup.
        eprintln!(
            "Snapshot CKAsset {} bytes, slots 192 and 193 retained. Interrupting cleanup.",
            root.batches[0].len()
        );
        Ok(())
    }

    fn resume_cleanup(&self) -> Result<()> {
        let (mut observer, mut cloud) = self.reopen()?;
        ensure!(observer.cursor()? == 1);
        ensure!(block_on(observer.sync(&mut cloud))?.cursor == END);
        ensure!(observer.store.portable_snapshot()?.deleted() == [self.deleted]);
        block_on(observer.compact(&mut cloud))?;
        development::check_asset(&cloud)?;
        let root = block_on(cloud.fetch(0))?;
        ensure!(root.head == END && is_snapshot(&root.batches[0]));
        development::check_deleted(&cloud, END)?;
        eprintln!("Observer resumed cleanup through {END}");
        Ok(())
    }

    fn reconnect(&self) -> Result<()> {
        let (mut offline, mut cloud) = self.reopen()?;
        ensure!(offline.cursor()? == 1 && offline.store.sync_pending()? == Some(true));
        let report = block_on(offline.sync(&mut cloud))?;
        ensure!(report.cursor == END + 1 && report.accepted == 1);
        eprintln!("Offline edits reconciled at {}", report.cursor);
        Ok(())
    }

    fn verify(&self) -> Result<String> {
        let (mut engine, mut cloud) = self.reopen()?;
        for _ in 0..2 {
            let report = block_on(engine.sync(&mut cloud))?;
            ensure!(report.cursor == END + 1 && report.accepted == 0 && report.conflicts == 0);
            ensure!(engine.store.sync_counts()? == (0, 1));
            ensure!(engine.store.sync_pending()? == Some(false));
        }
        let snapshot = engine.store.portable_snapshot()?;
        ensure!(snapshot == engine.baseline()? && snapshot.deleted() == [self.deleted]);
        let todos = snapshot.todos();
        ensure!(todos.len() == 5);
        ensure!(
            todos
                .iter()
                .any(|t| t.id == self.original && t.title == format!("Online {END}"))
        );
        ensure!(todos.iter().any(|t| t.title == "Offline (conflict copy)"));
        ensure!(todos.iter().any(|t| t.title == "Only offline"));
        for cursor in END - 1..=END {
            ensure!(todos.iter().any(
                |t| t.title == format!("Payload {cursor}") && t.description == "x".repeat(BODY)
            ));
        }
        let digest = URL_SAFE_NO_PAD.encode(Sha256::digest(serde_json::to_vec(&snapshot)?));
        eprintln!(
            "Cursor {}, one tombstone, one conflict copy, empty queue. Snapshot {digest}",
            END + 1
        );
        Ok(digest)
    }
}

fn three_clients(connect: &dyn Fn() -> Result<CloudKitTransport>, key: &SyncKey) -> Result<()> {
    let writer = Client::join(connect, key, "writer")?;
    let observer = Client::join(connect, key, "observer")?;
    let offline = Client::join(connect, key, "offline")?;
    writer.grow_and_interrupt()?;
    observer.resume_cleanup()?;
    offline.reconnect()?;
    let digest = offline.verify()?;
    ensure!(
        observer.verify()? == digest && writer.verify()? == digest,
        "Snapshots differ"
    );
    Ok(())
}

#[test]
fn three_client_asset_cleanup_and_convergence() -> Result<()> {
    let fake = Fake::new();
    three_clients(&|| fake.open(), &SyncKey::generate()?)
}

fn prompt(message: &str) -> Result<String> {
    eprintln!("{message}");
    let mut line = String::new();
    ensure!(io::stdin().read_line(&mut line)? > 0, "Closed test input");
    Ok(line.trim().to_owned())
}

#[test]
#[ignore = "Use python3 packaging/compaction.py with a Development signing profile"]
fn live_compaction() -> Result<()> {
    let role = env::var("TODOS_COMPACTION_ROLE")?;
    let leader = matches!(role.as_str(), "all" | "writer");
    let run = if leader {
        Uuid::new_v4()
    } else {
        ensure!(matches!(role.as_str(), "observer" | "offline"));
        Uuid::parse_str(&env::var("TODOS_COMPACTION_JOIN")?)?
    };
    eprintln!("Disposable zone TodosDevelopment-{run}");
    let connect = || development::join(run);
    let key = SyncKey::compaction_fixture(run);
    if !leader {
        let peer = Client::join(&connect, &key, &role)?;
        if role == "observer" {
            prompt("After the writer interrupts cleanup, press Return.")?;
            peer.resume_cleanup()?;
            prompt("After the offline client reports its digest, press Return.")?;
        } else {
            prompt("After the observer resumes cleanup, press Return.")?;
            peer.reconnect()?;
        }
        peer.verify()?;
        return Ok(());
    }

    development::disposable(run, || {
        if role == "all" {
            return three_clients(&connect, &key);
        }
        let writer = Client::join(&connect, &key, "writer")?;
        prompt(&format!(
            "Start observer and offline with --run {run}. After both enroll, press Return."
        ))?;
        writer.grow_and_interrupt()?;
        let offline =
            prompt("Continue on observer, then offline. Paste the offline snapshot digest.")?;
        let observer = prompt("Continue on observer. Paste the observer snapshot digest.")?;
        let digest = writer.verify()?;
        ensure!(digest == offline && digest == observer, "Snapshots differ");
        Ok(())
    })
}
