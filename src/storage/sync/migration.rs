//! Version 1 authenticated the chain, but not the account. Never install an
//! unbound prefix. A confirmed manual pass can bind it with a v2 empty batch.
use super::{
    BatchKey, SyncEngine, SyncReport, Transport,
    crypto::{Position, legacy},
    fetch,
};
use anyhow::{Result, ensure};
use std::fmt;

pub(super) struct NeedsBinding(pub Position);

impl fmt::Display for NeedsBinding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Older history needs confirmation. Use Sync Now on a trusted device.")
    }
}

impl fmt::Debug for NeedsBinding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl std::error::Error for NeedsBinding {}

impl BatchKey {
    // Pre-upgrade checkpoints contain a tag but no protocol version. Replay
    // only when a legacy suffix appears, so a v2 chain can never downgrade.
    pub(super) async fn verify_legacy_prefix(
        &self,
        transport: &impl Transport,
        end: Position,
    ) -> Result<Option<super::Page>> {
        let mut pos = Position::default();
        while pos.cursor < end.cursor {
            let page = fetch(transport, &self.scope, pos.cursor).await?;
            ensure!(page.head >= end.cursor, "relay lost history");
            if super::compaction::is_snapshot(&page.batches[0]) {
                // Authenticate this page against the durable checkpoint in pull.
                return Ok(Some(page));
            }
            for bytes in page.batches.iter().take(end.cursor - pos.cursor) {
                ensure!(legacy(bytes), "legacy batch after scoped history");
                self.open_history(&mut pos, bytes)?;
            }
        }
        ensure!(
            pos.previous == end.previous,
            "legacy prefix differs from checkpoint"
        );
        Ok(None)
    }
}

impl SyncEngine {
    /// Only call after the user confirms that pre-v2 history in the current
    /// account is trusted. The normal sync path always requires a scoped tag.
    pub async fn sync_with_legacy_import(
        &mut self,
        transport: &mut impl Transport,
    ) -> Result<SyncReport> {
        let before = self.cursor()?;
        let position = match self.sync(transport).await {
            Err(error) => error.downcast::<NeedsBinding>()?.0,
            // A fully caught-up older Mac may have no edits to publish. Bind
            // its existing prefix too, so another device can verify a repair.
            Ok(report) if before > 0 && before == report.cursor => {
                let last = fetch(transport, &self.key.scope, before - 1).await?;
                ensure!(last.head >= before, "relay lost history");
                if !legacy(&last.batches[0]) {
                    return Ok(report);
                }
                let pos = super::Checkpoint::read(&self.store.db)?.position;
                if self
                    .key
                    .verify_legacy_prefix(transport, pos)
                    .await?
                    .is_some()
                {
                    return self.sync(transport).await;
                }
                pos
            }
            Ok(report) => return Ok(report),
        };
        ensure!(transport.scope() == self.key.scope, "sync scope changed");
        // No local edits or receipts in the marker. If the reply is lost or
        // another writer wins, a normal pull verifies the actual slot.
        let marker = self.key.seal(position, &[])?;
        let outcome = self.key.append_at(transport, position, &marker).await?;
        let readback = fetch(transport, &self.key.scope, position.cursor).await?;
        let actual = readback
            .batches
            .first()
            .ok_or_else(|| anyhow::anyhow!("migration marker is not visible"))?;
        ensure!(
            (*actual == marker) == (outcome == super::AppendOutcome::Accepted),
            "migration result disagrees with history"
        );
        self.sync(transport).await
    }
}

#[cfg(any(feature = "ios", test))]
impl SyncEngine {
    // Recovery is an explicit iOS operation. Never replace the original
    // Keychain item, or redirect an accepted prefix or ambiguous upload.
    pub(crate) async fn recover_pairing(
        mut store: super::Store,
        transport: &impl Transport,
        original: &super::SyncKey,
        candidate: &super::SyncKey,
        save: impl FnOnce(&str) -> Result<()>,
    ) -> Result<()> {
        let scope = transport.scope().to_owned();
        let old = original.checkpoint_scope(&scope);
        let new = candidate.checkpoint_scope(&scope);
        ensure!(old != new, "This is already the saved pairing key.");
        let check = |db: &rusqlite::Connection| -> Result<(bool, Option<super::Upload>)> {
            if !super::enrolled(db)? {
                return Ok((false, None));
            }
            super::Checkpoint::check_scope(db, &old)?;
            let cp = super::Checkpoint::read(db)?;
            ensure!(cp.position.cursor == 0, "This device has already synced.");
            Ok((true, cp.upload))
        };
        let initial = check(&store.db)?;
        if let Some(upload) = &initial.1 {
            // Validate the old outbox before considering its replacement.
            let old_key = BatchKey::from_key(original, &scope);
            let changes = old_key.open_history(&mut Position::default(), &upload.bytes)?;
            super::State::default().apply(changes)?;
        }
        let key = BatchKey::from_key(candidate, &scope);
        let mut pos = Position::default();
        let mut state = super::State::default();
        let mut page = fetch(transport, &scope, 0).await?;
        let head = page.head;
        let mut scoped = false;
        while pos.cursor < head {
            ensure!(page.head >= head, "relay lost history");
            let first = &page.batches[0];
            let snapshot = super::compaction::Snapshot::read(&key, first, pos.cursor, page.head)?;
            if pos.cursor == 0
                && let Some(upload) = &initial.1
            {
                // A different, authenticated occupant proves the staged
                // ciphertext lost slot zero. Empty or unverifiable histories
                // cannot disprove an ambiguous write.
                let accepted = snapshot
                    .as_ref()
                    .map_or_else(|| first == &upload.bytes, |s| s.accepted(0, &upload.bytes));
                ensure!(!accepted, "This device's upload was already accepted.");
            }
            if let Some(snapshot) = snapshot {
                ensure!(
                    page.batches.len() == 1 && snapshot.contains(pos),
                    "snapshot differs from downloaded history"
                );
                pos = snapshot.position();
                state = snapshot.state;
                scoped = true;
            } else {
                for bytes in page.batches.iter().take(head - pos.cursor) {
                    ensure!(
                        !scoped || !legacy(bytes),
                        "legacy batch after scoped history"
                    );
                    scoped = !legacy(bytes);
                    state = state.apply(key.open_history(&mut pos, bytes)?)?;
                }
            }
            if pos.cursor < head {
                page = fetch(transport, &scope, pos.cursor).await?;
            }
        }
        ensure!(scoped, "Run Sync Now on your updated Mac first.");
        ensure!(
            check(&store.db)? == initial,
            "Sync changed during pairing recovery."
        );
        save(&scope)?;
        let tx = store
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        ensure!(
            check(&tx)? == initial,
            "Sync changed during pairing recovery."
        );
        if initial.0 {
            // Drop only the rejected envelope. Do not acknowledge any local
            // revisions. The next sync merges and stages them with the new key.
            tx.execute(
                "UPDATE sync_checkpoint SET scope=?1,batch=NULL,receipts=NULL WHERE singleton=1",
                [new],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}
