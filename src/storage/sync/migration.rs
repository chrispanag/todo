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
        let position = match self
            .exchange(transport, super::SyncMode::ManualImport)
            .await
        {
            Err(error) => error.downcast::<NeedsBinding>()?.0,
            Ok(report) => return Ok(report),
        };
        ensure!(transport.scope() == self.key.scope, "sync scope changed");
        // No local edits or receipts in the marker. If the reply is lost or
        // another writer wins, a normal pull verifies the actual slot.
        let marker = self.key.seal(position, &[])?;
        let outcome = self.key.append_at(transport, position, &marker).await?;
        let readback = fetch(transport, &self.key.scope, position.cursor).await?;
        ensure!(
            self.key.confirms_slot(position, &marker, &readback)?
                == (outcome == super::AppendOutcome::Accepted),
            "migration result disagrees with history"
        );
        self.sync(transport).await
    }
}

#[cfg(any(feature = "ios", test))]
impl super::Store {
    // A verified Keychain write may outlive the process that prepared it.
    // Look up the destination only for the same unchanged, rejected outbox.
    // finish_recovery checks it again atomically with the checkpoint update.
    pub(crate) fn prepared_pairing_scope(&self) -> Result<Option<[u8; 32]>> {
        use rusqlite::OptionalExtension;
        if !self.db.table_exists(None, "sync_pairing_recovery")? {
            return Ok(None);
        }
        Ok(self
            .db
            .query_row(
                "SELECT r.new_scope FROM sync_pairing_recovery r
                 JOIN sync_checkpoint c ON c.scope=r.old_scope
                 WHERE c.singleton=1 AND c.cursor=0
                   AND r.batch IS c.batch AND r.receipts IS c.receipts
                 ORDER BY r.rowid DESC LIMIT 1",
                [],
                |row| row.get(0),
            )
            .optional()?)
    }
}

#[cfg(any(feature = "ios", test))]
impl SyncEngine {
    // A replacement phone may have the database but no Keychain item.
    // Require the *same* key and account. Check the original chain tip
    // (also covered by compacted snapshots) without pulling, acknowledging
    // a staged upload or changing any SQLite state.
    pub(crate) async fn verify_restored_pairing(
        store: &super::Store,
        transport: &impl Transport,
        candidate: &super::SyncKey,
    ) -> Result<crate::pairing::PairingOutcome> {
        use crate::pairing::PairingOutcome;
        let scope = transport.scope();
        let fingerprint = candidate.checkpoint_scope(scope);
        super::Checkpoint::check_scope(&store.db, &fingerprint)?;
        let cp = super::Checkpoint::read(&store.db)?;
        let key = BatchKey::from_key(candidate, scope);
        if let Some(upload) = cp.upload {
            let mut at = cp.position;
            cp.base.apply(key.open_history(&mut at, &upload.bytes)?)?;
        }
        let mut outcome = PairingOutcome::Complete;
        if cp.position.cursor > 0 {
            key.check_tip(transport, cp.position).await?;
        } else {
            // The local key can open the staged upload even when another
            // Mac won slot zero. Never mistake a fetch error for a lost race.
            let page = fetch(transport, scope, 0).await?;
            if let Some(first) = page.batches.first() {
                let authenticated = if super::compaction::is_snapshot(first) {
                    super::compaction::Snapshot::read(&key, first, 0, page.head).is_ok()
                } else {
                    key.open_history(&mut Position::default(), first).is_ok()
                };
                if !authenticated {
                    outcome = PairingOutcome::NeedsWinningMac;
                }
            }
        }
        super::Checkpoint::check_scope(&store.db, &fingerprint)?;
        Ok(outcome)
    }

    // A failed first sync can require a *different* key. Never redirect
    // an accepted prefix or ambiguous upload.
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
        // A provisional store has no scoped SQLite state to switch. For an
        // enrolled store journal the exact rejected outbox before touching
        // Keychain. No SQLite lock is held during the Keychain call.
        if initial.0 {
            let tx = store
                .db
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            ensure!(
                check(&tx)? == initial,
                "Sync changed during pairing recovery."
            );
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS sync_pairing_recovery (
                    new_scope BLOB PRIMARY KEY, old_scope BLOB NOT NULL,
                    batch BLOB, receipts BLOB
                ) STRICT;",
            )?;
            tx.execute(
                "INSERT OR REPLACE INTO sync_pairing_recovery(new_scope,old_scope,batch,receipts)
                 SELECT ?1,scope,batch,receipts FROM sync_checkpoint WHERE singleton=1",
                [new],
            )?;
            tx.commit()?;
        } else {
            ensure!(
                check(&store.db)? == initial,
                "Sync changed during pairing recovery."
            );
        }
        save(&scope)?;
        if initial.0 {
            Self::finish_recovery(&store, &new)?;
        }
        Ok(())
    }

    // Only the matching Keychain key can complete a prepared repair. A failed
    // Keychain save leaves the old checkpoint and all pending edits intact.
    pub(super) fn finish_recovery(store: &super::Store, fingerprint: &[u8; 32]) -> Result<()> {
        if !store.db.table_exists(None, "sync_pairing_recovery")?
            || !store.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM sync_pairing_recovery WHERE new_scope=?1)",
                [fingerprint],
                |row| row.get::<_, bool>(0),
            )?
        {
            return Ok(());
        }
        let tx = store.db.unchecked_transaction()?;
        let changed = tx.execute(
            "UPDATE sync_checkpoint SET scope=?1,batch=NULL,receipts=NULL
             WHERE singleton=1 AND cursor=0 AND EXISTS(
                 SELECT 1 FROM sync_pairing_recovery r WHERE r.new_scope=?1
                 AND r.old_scope=sync_checkpoint.scope
                 AND r.batch IS sync_checkpoint.batch AND r.receipts IS sync_checkpoint.receipts
             )",
            [fingerprint],
        )?;
        ensure!(changed == 1, "Sync changed during pairing recovery.");
        // Clear only the rejected envelope. The normal queue retains all
        // revisions and will be merged and re-encrypted on the next pass.
        tx.execute("DELETE FROM sync_pairing_recovery", [])?;
        tx.commit()?;
        Ok(())
    }
}
