//! An append-only logical history of encrypted batches. Cursors count batches
//! from zero. The head is the next free slot, independent of provider tokens.
use anyhow::Result;

pub struct Page {
    /// Exclusive end of the history observed for this request.
    pub head: usize,
    /// Contiguous batches, or a single authenticated snapshot covering a
    /// retired cursor. Empty only at the head. The adapter chooses page size.
    pub batches: Vec<Vec<u8>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppendOutcome {
    /// This exact ciphertext now occupies the slot, including on retry.
    Accepted,
    /// A competing writer already filled the slot with different bytes.
    Conflict,
}

/// Bind each transport to one account and history. Fail requests if that
/// identity changes, including while a request is in flight. Return errors
/// for unavailable or missing history and ambiguous writes. The engine can
/// safely resume on a later pass without guessing whether a write landed.
pub trait Transport: Sync {
    /// Canonical history ID including account, container and zone. All paired
    /// devices must supply identical UTF-8 bytes for the same history.
    fn scope(&self) -> &str;

    /// Fetch from an inclusive cursor, retaining history across app restarts.
    fn fetch(&self, cursor: usize) -> impl Future<Output = Result<Page>> + Send;

    /// Optional session-local memoization for idle polls. A result may only
    /// be reused for the same provider version and checkpoint. Never use
    /// this shortcut to authorize a write.
    fn tip_verified(&self, _cursor: usize, _tag: [u8; 16]) -> bool {
        false
    }
    fn remember_tip(&self, _cursor: usize, _tag: [u8; 16]) {}

    /// Atomically append if the head equals cursor. Never overwrite a slot.
    /// The next fetch must prove the result via the slot or a covering snapshot.
    fn append(
        &mut self,
        cursor: usize,
        ciphertext: &[u8],
    ) -> impl Future<Output = Result<AppendOutcome>> + Send;
}
