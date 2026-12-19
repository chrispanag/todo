//! A scoped snapshot replaces slot zero. Logical cursors never reset. One
//! authenticated tag per retired slot lets returning writers check both
//! their checkpoint and an ambiguous outbox without replaying old edits.
use super::{
    BatchKey, Checkpoint, PortableSnapshot, State, SyncEngine,
    crypto::{self, Position},
    fetch,
};
use crate::cloudkit::CloudKitTransport;
use anyhow::{Result, anyhow, ensure};
use chacha20poly1305::{
    XNonce,
    aead::{Aead, Payload},
};
use zeroize::Zeroizing;

pub(crate) const INTERVAL: usize = 64;
const MAGIC: &[u8] = b"TDsnap01";
const LIMIT: usize = 128;

pub(crate) fn is_snapshot(bytes: &[u8]) -> bool {
    bytes.starts_with(MAGIC)
}

pub(super) struct Snapshot {
    pub state: State,
    tags: Vec<u8>,
    // First slot still present after the snapshot record at zero.
    retained: usize,
}

impl Snapshot {
    fn cursor(&self) -> usize {
        self.tags.len() / 16
    }

    pub fn position(&self) -> Position {
        Position {
            cursor: self.cursor(),
            previous: self.tags[self.tags.len() - 16..].try_into().unwrap(),
        }
    }

    pub fn contains(&self, pos: Position) -> bool {
        pos.cursor == 0
            || (pos.cursor <= self.cursor()
                && self.tags[(pos.cursor - 1) * 16..pos.cursor * 16] == pos.previous)
    }

    pub fn accepted(&self, cursor: usize, bytes: &[u8]) -> bool {
        cursor < self.cursor() && bytes.ends_with(&self.tags[cursor * 16..cursor * 16 + 16])
    }

    fn seal(&self, key: &BatchKey) -> Result<Vec<u8>> {
        let mut data = Zeroizing::new(Vec::new());
        data.extend_from_slice(&u64::try_from(self.cursor())?.to_be_bytes());
        data.extend_from_slice(&u64::try_from(self.retained)?.to_be_bytes());
        data.extend_from_slice(&self.tags);
        serde_json::to_writer(&mut *data, &self.state.snapshot()?)?;
        let mut nonce = XNonce::default();
        getrandom::fill(&mut nonce).map_err(|_| anyhow!("snapshot nonce generation failed"))?;
        let encrypted = key
            .cipher
            .encrypt(
                &nonce,
                Payload {
                    msg: &data,
                    aad: &[MAGIC, key.scope.as_bytes()].concat(),
                },
            )
            .map_err(|_| anyhow!("snapshot encryption failed"))?;
        Ok([MAGIC, &nonce, &encrypted].concat())
    }

    pub fn read(key: &BatchKey, bytes: &[u8], cursor: usize, head: usize) -> Result<Option<Self>> {
        let Some(body) = bytes.strip_prefix(MAGIC) else {
            return Ok(None);
        };
        ensure!(body.len() >= 24 + 16, "truncated snapshot");
        let (nonce, msg) = body.split_at(24);
        let data = Zeroizing::new(
            key.cipher
                .decrypt(
                    &XNonce::try_from(nonce)?,
                    Payload {
                        msg,
                        aad: &[MAGIC, key.scope.as_bytes()].concat(),
                    },
                )
                .map_err(|_| anyhow!("sync snapshot authentication failed"))?,
        );
        ensure!(data.len() >= 16, "truncated snapshot");
        let end = usize::try_from(u64::from_be_bytes(data[..8].try_into()?))?;
        let retained = usize::try_from(u64::from_be_bytes(data[8..16].try_into()?))?;
        ensure!(
            cursor < end
                && end <= head
                && (2..=end).contains(&retained)
                && end <= (data.len() - 16) / 16,
            "invalid sync snapshot range"
        );
        let (tags, json) = data[16..].split_at(end * 16);
        let snapshot: PortableSnapshot = serde_json::from_slice(json)?;
        Ok(Some(Self {
            state: State::from_snapshot(&snapshot),
            tags: tags.to_vec(),
            retained,
        }))
    }
}

impl SyncEngine {
    // At most one bounded atomic replacement per pass. Recheck the entire
    // uncompacted suffix against the durable local checkpoint before pruning.
    pub(crate) async fn compact(&mut self, cloud: &mut CloudKitTransport) -> Result<()> {
        let end = self.cursor()?;
        if end < cloud.next_compaction {
            return Ok(());
        }
        let mut page = fetch(cloud, &self.key.scope, 0).await?;
        ensure!(page.head == end, "history changed before compaction");
        let original = page.batches[0].clone();
        let prior = Snapshot::read(&self.key, &original, 0, page.head)?;
        let mut snapshot = prior.unwrap_or_else(|| Snapshot {
            state: State::default(),
            tags: Vec::new(),
            retained: 1,
        });
        let start = snapshot.cursor();
        if end < start.saturating_add(INTERVAL) && snapshot.retained >= start {
            cloud.next_compaction = start.saturating_add(INTERVAL);
            return Ok(());
        }
        let cp = Checkpoint::read(&self.store.db)?;
        ensure!(
            cp.position.cursor == end && cp.upload.is_none(),
            "checkpoint changed during compaction"
        );
        let mut pos = if start == 0 {
            Position::default()
        } else {
            snapshot.position()
        };
        let mut legacy = start == 0;
        while pos.cursor < end {
            if pos.cursor != 0 {
                page = fetch(cloud, &self.key.scope, pos.cursor).await?;
            }
            ensure!(page.head >= end, "relay lost history");
            for bytes in page.batches.iter().take(end - pos.cursor) {
                ensure!(
                    legacy || !crypto::legacy(bytes),
                    "legacy batch after scoped history"
                );
                legacy = crypto::legacy(bytes);
                snapshot.state = snapshot
                    .state
                    .apply(self.key.open_history(&mut pos, bytes)?)?;
                snapshot.tags.extend_from_slice(&pos.previous);
            }
        }
        if legacy {
            // Never bless an account-unbound history by compacting it.
            cloud.next_compaction = end.saturating_add(1);
            return Ok(());
        }
        ensure!(
            pos.previous == cp.position.previous && snapshot.state == cp.base,
            "history differs from checkpoint"
        );
        let first = snapshot.retained;
        snapshot.retained = end.min(first.saturating_add(LIMIT));
        let sealed = snapshot.seal(&self.key)?;
        let check = Snapshot::read(&self.key, &sealed, 0, end)?.unwrap();
        ensure!(
            check.state == cp.base
                && check.tags == snapshot.tags
                && check.retained == snapshot.retained,
            "snapshot verification failed"
        );
        cloud
            .replace_prefix(&original, &sealed, first, snapshot.retained, end)
            .await?;
        cloud.next_compaction = if snapshot.retained == end {
            end.saturating_add(INTERVAL)
        } else {
            end
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pairing::SyncKey;

    #[test]
    fn rejects_tampering_wrong_scope_truncation_and_divergent_checkpoints() -> Result<()> {
        let key = SyncKey::generate()?;
        let codec = BatchKey::from_key(&key, "account A");
        let other = BatchKey::from_key(&key, "account B");
        let snapshot = Snapshot {
            state: State::default(),
            tags: [[1; 16], [2; 16], [3; 16]].concat(),
            retained: 3,
        };
        let mut bytes = snapshot.seal(&codec)?;
        assert!(Snapshot::read(&other, &bytes, 0, 3).is_err());
        assert!(Snapshot::read(&codec, &bytes, 0, 2).is_err());
        assert!(Snapshot::read(&codec, &bytes, 3, 5).is_err());
        assert!(Snapshot::read(&codec, &bytes[..20], 0, 3).is_err());
        let decoded = Snapshot::read(&codec, &bytes, 1, 4)?.unwrap();
        assert!(decoded.contains(Position {
            cursor: 1,
            previous: [1; 16]
        }));
        assert!(!decoded.contains(Position {
            cursor: 1,
            previous: [2; 16]
        }));
        assert!(decoded.accepted(1, &[2; 16]));
        assert!(!decoded.accepted(1, &[3; 16]));
        *bytes.last_mut().unwrap() ^= 1;
        assert!(Snapshot::read(&codec, &bytes, 0, 3).is_err());
        Ok(())
    }
}
