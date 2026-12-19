//! Offline key transfer. Only the wrapped key goes into the QR code. The
//! separate random code is shown after the sender hides the QR image.
mod keychain;

use anyhow::{Result, anyhow, ensure};
use argon2::{Algorithm, Argon2, Params, Version};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305, XNonce,
    aead::{Aead, Payload},
};
use std::time::{SystemTime, UNIX_EPOCH};
use zeroize::Zeroizing;

const PREFIX: &str = "todos-pair-v2.";
const ALPHABET: &[u8; 32] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
const LIFETIME: u64 = 300;
const INVALID: &str = "Check the QR code and the 12 characters on your Mac.";
fn service() -> &'static str {
    if matches!(
        crate::cloudkit::manual::environment(),
        Some(crate::cloudkit::Environment::Development)
    ) {
        "local.todolist.Todos.sync.development.v1"
    } else {
        "local.todolist.Todos.sync.v1"
    }
}

#[derive(Clone)]
pub(crate) struct SyncKey(Zeroizing<[u8; 32]>);

impl SyncKey {
    pub(crate) fn generate() -> Result<Self> {
        let mut bytes = Zeroizing::new([0; 32]);
        random(&mut *bytes)?;
        Ok(Self(bytes))
    }

    pub(crate) fn load() -> Result<Self> {
        keychain::read(service())?.ok_or_else(|| anyhow!("Pair this device before syncing."))
    }

    // A verified repair applies only to this original pairing and history.
    // The fingerprint keeps the account identifier out of Keychain metadata.
    #[cfg(any(feature = "ios", test))]
    fn recovery_service(&self, scope: &str) -> String {
        format!(
            "{}.repair.{}",
            service(),
            URL_SAFE_NO_PAD.encode(self.checkpoint_scope(scope))
        )
    }

    #[cfg(any(feature = "ios", test))]
    pub(crate) fn save_recovery(&self, scope: &str, candidate: &Self) -> Result<()> {
        keychain::store(&self.recovery_service(scope), candidate)
    }

    #[cfg(any(feature = "ios", test))]
    pub(crate) fn for_history(self, scope: &str) -> Result<Self> {
        Ok(keychain::read(&self.recovery_service(scope))?.unwrap_or(self))
    }

    // Local identifier only. Never send this fingerprint to the transport.
    pub(crate) fn checkpoint_scope(&self, history: &str) -> [u8; 32] {
        use sha2::{Digest, Sha256};
        Sha256::new()
            .chain_update(b"todolist/checkpoint/v1\0")
            .chain_update(history.as_bytes())
            .chain_update(self.0.as_slice())
            .finalize()
            .into()
    }

    pub(crate) fn cipher(&self) -> XChaCha20Poly1305 {
        XChaCha20Poly1305::new((&*self.0).into())
    }
}

fn now() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}

fn random(bytes: &mut [u8]) -> Result<()> {
    getrandom::fill(bytes).map_err(|_| anyhow!("Could not generate secure random bytes."))
}

fn wrapping_cipher(code: &[u8], salt: &[u8]) -> Result<XChaCha20Poly1305> {
    let params = Params::new(19 * 1024, 2, 1, Some(32)).expect("fixed Argon2id parameters");
    let mut key = Zeroizing::new([0; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(code, salt, &mut *key)
        .map_err(|_| anyhow!("Could not derive the pairing key."))?;
    Ok(XChaCha20Poly1305::new((&*key).into()))
}

fn aad(created: u64, context: &[u8; 32]) -> Vec<u8> {
    [PREFIX.as_bytes(), &created.to_be_bytes(), context].concat()
}

pub struct Invitation {
    pub qr: String,
    pub code: Zeroizing<String>,
    pub expires: u64,
}

pub(crate) fn wrap(key: &SyncKey, created: u64) -> Result<Invitation> {
    let context = crate::cloudkit::manual::pairing_context();
    let mut symbols = Zeroizing::new([0u8; 12]);
    random(&mut *symbols)?;
    for v in symbols.iter_mut() {
        *v = ALPHABET[usize::from(*v & 31)];
    }
    let mut salt = [0; 16];
    let mut nonce = XNonce::default();
    random(&mut salt)?;
    random(&mut nonce)?;
    let cipher = wrapping_cipher(symbols.as_slice(), &salt)?;
    let sealed = cipher
        .encrypt(
            &nonce,
            Payload {
                msg: key.0.as_slice(),
                aad: &aad(created, &context),
            },
        )
        .map_err(|_| anyhow!("Could not encrypt the pairing invitation."))?;
    let data = [&created.to_be_bytes()[..], &salt, &nonce, &sealed, &context].concat();
    let mut code = Zeroizing::new(String::with_capacity(14));
    for (i, &v) in symbols.iter().enumerate() {
        if i == 4 || i == 8 {
            code.push(' ');
        }
        code.push(char::from(v));
    }
    Ok(Invitation {
        qr: format!("{PREFIX}{}", URL_SAFE_NO_PAD.encode(data)),
        code,
        expires: created + LIFETIME,
    })
}

pub(crate) fn unwrap_invitation(qr: &str, code: &str, time: u64) -> Result<SyncKey> {
    unwrap_for(qr, code, time, crate::cloudkit::manual::pairing_context())
}

fn unwrap_for(qr: &str, code: &str, time: u64, context: [u8; 32]) -> Result<SyncKey> {
    // v2 = creation (8), salt (16), nonce (24), wrapped key + tag (48), context (32).
    ensure!(
        !qr.starts_with("todos-pair-v1."),
        "Update Todos on your Mac and generate a new pairing code."
    );
    ensure!(qr.len() == PREFIX.len() + 171 && code.len() <= 32, INVALID);
    let data = URL_SAFE_NO_PAD
        .decode(qr.strip_prefix(PREFIX).ok_or_else(|| anyhow!(INVALID))?)
        .map_err(|_| anyhow!(INVALID))?;
    ensure!(data.len() == 128, INVALID);
    ensure!(
        data[96..] == context,
        "This QR code uses a different iCloud container or environment. Use matching Todos builds on both devices."
    );
    let created = u64::from_be_bytes(data[..8].try_into()?);
    ensure!(
        created <= time.saturating_add(30) && time < created.saturating_add(LIFETIME),
        "Pairing invitation expired or clocks differ. Generate a new QR code."
    );
    let code = Zeroizing::new(
        code.bytes()
            .filter(|b| !matches!(b, b' ' | b'-'))
            .map(|b| b.to_ascii_uppercase())
            .collect::<Vec<_>>(),
    );
    ensure!(
        code.len() == 12 && code.iter().all(|v| ALPHABET.contains(v)),
        INVALID
    );
    let cipher = wrapping_cipher(&code, &data[8..24])?;
    let bytes = Zeroizing::new(
        cipher
            .decrypt(
                &XNonce::try_from(&data[24..48])?,
                Payload {
                    msg: &data[48..96],
                    aad: &aad(created, &context),
                },
            )
            .map_err(|_| anyhow!(INVALID))?,
    );
    Ok(SyncKey(Zeroizing::new(bytes.as_slice().try_into()?)))
}

pub fn has_key() -> Result<bool> {
    Ok(keychain::read(service())?.is_some())
}

pub fn invite() -> Result<Invitation> {
    let key = match keychain::read(service())? {
        Some(key) => key,
        None => {
            let key = SyncKey::generate()?;
            keychain::store(service(), &key)?;
            key
        }
    };
    wrap(&key, now()?)
}

#[cfg(any(feature = "ios", test))]
pub(crate) fn recovery_candidate(qr: &str, code: &str) -> Result<SyncKey> {
    unwrap_invitation(qr, code, now()?)
}

pub fn accept(qr: &str, code: &str) -> Result<()> {
    let key = unwrap_invitation(qr, code, now()?)?;
    keychain::store(service(), &key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_wrong_code_expiry_future_time_and_modified_invitation() -> Result<()> {
        let key = SyncKey::generate()?;
        let i = wrap(&key, 1000)?;
        assert_eq!(i.qr.len(), 185);
        let mut wrong = i.code.to_string();
        wrong.replace_range(0..1, if wrong.starts_with('A') { "B" } else { "A" });
        assert!(unwrap_invitation(&i.qr, &wrong, 1001).is_err());
        assert!(unwrap_invitation(&i.qr, &i.code, i.expires).is_err());
        assert!(unwrap_invitation(&i.qr, &i.code, 969).is_err());
        assert!(unwrap_invitation("todos-pair-v1.!", &i.code, 1001).is_err());
        assert!(unwrap_invitation(&i.qr.replace("v2.", "v1."), &i.code, 1001).is_err());
        let mut bytes = URL_SAFE_NO_PAD.decode(&i.qr[PREFIX.len()..])?;
        let other = [42; 32];
        assert!(
            unwrap_for(&i.qr, &i.code, 1001, other)
                .err()
                .unwrap()
                .to_string()
                .contains("environment")
        );
        let mut spoofed = bytes.clone();
        spoofed[96..].copy_from_slice(&other);
        let qr = format!("{PREFIX}{}", URL_SAFE_NO_PAD.encode(spoofed));
        assert!(unwrap_for(&qr, &i.code, 1001, other).is_err());
        bytes[7] ^= 1;
        let tampered = format!("{PREFIX}{}", URL_SAFE_NO_PAD.encode(bytes));
        assert!(unwrap_invitation(&tampered, &i.code, 1001).is_err());
        let recovered = unwrap_invitation(&i.qr, &i.code.to_lowercase().replace(' ', ""), 1001)?;
        assert!(recovered.0 == key.0);
        Ok(())
    }
}
