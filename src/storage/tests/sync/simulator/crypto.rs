//! A paired set of clients shares a fresh key for one append-only history.
//! The relay gets only version || nonce || ciphertext || authentication tag.
use super::Change;
use anyhow::{Result, anyhow, ensure};
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305, XNonce,
    aead::{Aead, Payload},
};
use zeroize::Zeroizing;

const VERSION: u8 = 1;
const NONCE_LEN: usize = 24;
const TAG_LEN: usize = 16;

#[derive(Clone, Copy, Default)]
pub(super) struct Position {
    pub cursor: usize,
    pub previous: [u8; TAG_LEN],
}

impl Position {
    fn aad(self) -> Result<Vec<u8>> {
        let mut aad = b"todolist/sync/batch".to_vec();
        aad.push(VERSION);
        aad.extend_from_slice(&u64::try_from(self.cursor)?.to_be_bytes());
        aad.extend_from_slice(&self.previous);
        Ok(aad)
    }
}

// Intentionally neither serializable nor printable. Pairing is simulated by
// giving each endpoint its own copy, independently of the relay.
#[derive(Clone)]
pub(super) struct BatchKey(XChaCha20Poly1305);

impl BatchKey {
    pub fn generate() -> Result<Self> {
        let mut key = Zeroizing::new([0u8; 32]);
        getrandom::fill(&mut *key).map_err(|_| anyhow!("sync key generation failed"))?;
        Ok(Self(XChaCha20Poly1305::new((&*key).into())))
    }

    pub fn seal(&self, at: Position, changes: &[Change]) -> Result<Vec<u8>> {
        let mut nonce = XNonce::default();
        getrandom::fill(&mut nonce).map_err(|_| anyhow!("sync nonce generation failed"))?;
        let plaintext = Zeroizing::new(serde_json::to_vec(changes)?);
        let payload = Payload {
            msg: &plaintext,
            aad: &at.aad()?,
        };
        let ciphertext = self
            .0
            .encrypt(&nonce, payload)
            .map_err(|_| anyhow!("sync batch encryption failed"))?;
        let mut bytes = Vec::with_capacity(1 + NONCE_LEN + ciphertext.len());
        bytes.push(VERSION);
        bytes.extend_from_slice(&nonce);
        bytes.extend_from_slice(&ciphertext);
        Ok(bytes)
    }

    pub fn open(&self, at: &mut Position, bytes: &[u8]) -> Result<Vec<Change>> {
        ensure!(
            bytes.len() >= 1 + NONCE_LEN + TAG_LEN,
            "truncated sync batch"
        );
        ensure!(bytes[0] == VERSION, "unsupported sync batch version");
        let (nonce, msg) = bytes[1..].split_at(NONCE_LEN);
        let nonce = XNonce::try_from(nonce)?;
        let payload = Payload {
            msg,
            aad: &at.aad()?,
        };
        let plaintext = Zeroizing::new(
            self.0
                .decrypt(&nonce, payload)
                .map_err(|_| anyhow!("sync batch authentication failed"))?,
        );
        let changes = serde_json::from_slice(&plaintext)?;
        at.cursor = at
            .cursor
            .checked_add(1)
            .ok_or_else(|| anyhow!("sync cursor overflow"))?;
        at.previous.copy_from_slice(&msg[msg.len() - TAG_LEN..]);
        Ok(changes)
    }
}
