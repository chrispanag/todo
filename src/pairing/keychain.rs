use super::SyncKey;
use anyhow::{Context, Result, ensure};
use core_foundation::{
    base::{CFType, TCFType},
    boolean::CFBoolean,
    data::CFData,
    dictionary::CFDictionary,
    string::{CFString, CFStringRef},
};
use security_framework_sys::{
    base::{errSecDuplicateItem, errSecItemNotFound},
    item::*,
    keychain_item::{SecItemAdd, SecItemCopyMatching},
};
use std::ptr;
use zeroize::Zeroizing;

#[cfg(target_os = "ios")]
unsafe extern "C" {
    static kSecAttrAccessible: CFStringRef;
}

fn query(service: &str) -> Vec<(CFString, CFType)> {
    // The Security framework owns these constant strings.
    unsafe {
        vec![
            (
                field(kSecClass),
                field(kSecClassGenericPassword).into_CFType(),
            ),
            (field(kSecAttrService), CFString::new(service).into_CFType()),
            (
                field(kSecAttrAccount),
                CFString::new("sync-key").into_CFType(),
            ),
        ]
    }
}

unsafe fn field(name: CFStringRef) -> CFString {
    unsafe { CFString::wrap_under_get_rule(name) }
}

// Count attempts, including denied reads. The locked-device exchange
// compares these at suspension and immediately before foreground sync.
#[cfg(all(target_os = "ios", debug_assertions))]
static READS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[cfg(all(target_os = "ios", debug_assertions))]
#[unsafe(no_mangle)]
extern "C" fn todos_delivery_key_reads() -> u64 {
    READS.load(std::sync::atomic::Ordering::SeqCst)
}

#[cfg(all(test, target_os = "ios", debug_assertions))]
#[test]
#[ignore = "requires an iOS Keychain entitlement"]
fn delivery_probe_exercises_the_locked_test_counter() -> Result<()> {
    let before = todos_delivery_key_reads();
    super::probe_delivery_keychain(uuid::Uuid::new_v4())?;
    assert!(todos_delivery_key_reads() > before);
    Ok(())
}

pub(super) fn read(service: &str) -> Result<Option<SyncKey>> {
    let mut attrs = query(service);
    attrs.push((
        unsafe { field(kSecReturnData) },
        CFBoolean::true_value().into_CFType(),
    ));
    let query = CFDictionary::from_CFType_pairs(&attrs);
    let mut result = ptr::null();
    #[cfg(all(target_os = "ios", debug_assertions))]
    READS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let status = unsafe { SecItemCopyMatching(query.as_concrete_TypeRef(), &mut result) };
    if status == errSecItemNotFound {
        return Ok(None);
    }
    ensure!(
        status == 0 && !result.is_null(),
        "Keychain read failed ({status})."
    );
    // CopyMatching returns a retained object on success.
    let data = unsafe { CFType::wrap_under_create_rule(result) }
        .downcast_into::<CFData>()
        .context("Unexpected Keychain item.")?;
    Ok(Some(SyncKey(Zeroizing::new(
        data.bytes()
            .try_into()
            .context("Invalid sync key in Keychain.")?,
    ))))
}

pub(super) fn store(service: &str, key: &SyncKey) -> Result<()> {
    let mut attrs = query(service);
    attrs.push((
        unsafe { field(kSecValueData) },
        CFData::from_buffer(key.0.as_slice()).into_CFType(),
    ));
    #[cfg(target_os = "ios")]
    unsafe {
        use security_framework_sys::access_control::kSecAttrAccessibleWhenUnlockedThisDeviceOnly;
        attrs.push((
            field(kSecAttrAccessible),
            field(kSecAttrAccessibleWhenUnlockedThisDeviceOnly).into_CFType(),
        ));
    }
    let query = CFDictionary::from_CFType_pairs(&attrs);
    let status = unsafe { SecItemAdd(query.as_concrete_TypeRef(), ptr::null_mut()) };
    if status == errSecDuplicateItem {
        ensure!(
            read(service)?.is_some_and(|existing| existing.0 == key.0),
            "This device already has a different sync key. No changes were made."
        );
        return Ok(());
    }
    ensure!(status == 0, "Keychain save failed ({status}).");
    Ok(())
}

#[cfg(test)]
pub(crate) struct DisposableKeychain {
    prefix: uuid::Uuid,
    services: std::cell::RefCell<std::collections::HashSet<String>>,
}

#[cfg(test)]
impl DisposableKeychain {
    pub(crate) fn new() -> Self {
        Self {
            prefix: uuid::Uuid::new_v4(),
            services: Default::default(),
        }
    }

    fn service(&self, name: &str) -> String {
        format!("local.todolist.test.{}.{}", self.prefix, name)
    }

    pub(crate) fn read(&self, name: &str) -> Result<Option<SyncKey>> {
        read(&self.service(name))
    }

    pub(crate) fn store(&self, name: &str, key: &SyncKey) -> Result<()> {
        let service = self.service(name);
        store(&service, key)?;
        self.services.borrow_mut().insert(service);
        Ok(())
    }
}

#[cfg(test)]
impl Drop for DisposableKeychain {
    fn drop(&mut self) {
        use security_framework_sys::keychain_item::SecItemDelete;
        for service in self.services.get_mut().drain() {
            let item = CFDictionary::from_CFType_pairs(&query(&service));
            let status = unsafe { SecItemDelete(item.as_concrete_TypeRef()) };
            if status != 0 && !std::thread::panicking() {
                panic!("test item cleanup failed ({status})");
            }
        }
    }
}

#[cfg(test)]
#[test]
#[ignore = "uses a disposable item in the local Apple Keychain"]
fn keychain_round_trip_refuses_replacement() -> Result<()> {
    let keys = DisposableKeychain::new();
    let original = SyncKey::generate()?;
    ensure!(keys.read("primary")?.is_none());
    keys.store("primary", &original)?;
    keys.store("primary", &original)?;
    ensure!(keys.store("primary", &SyncKey::generate()?).is_err());
    ensure!(keys.read("primary")?.is_some_and(|k| k.0 == original.0));
    Ok(())
}
