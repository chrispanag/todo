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

pub(super) fn read(service: &str) -> Result<Option<SyncKey>> {
    let mut attrs = query(service);
    attrs.push((
        unsafe { field(kSecReturnData) },
        CFBoolean::true_value().into_CFType(),
    ));
    let query = CFDictionary::from_CFType_pairs(&attrs);
    let mut result = ptr::null();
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
#[test]
#[ignore = "uses a disposable item in the local Apple Keychain"]
fn keychain_round_trip_refuses_replacement() -> Result<()> {
    use security_framework_sys::keychain_item::SecItemDelete;
    let service = format!("local.todolist.test.{}", uuid::Uuid::new_v4());
    let original = SyncKey::generate()?;
    ensure!(read(&service)?.is_none());
    store(&service, &original)?;
    let test = (|| -> Result<()> {
        store(&service, &original)?;
        ensure!(store(&service, &SyncKey::generate()?).is_err());
        ensure!(read(&service)?.is_some_and(|k| k.0 == original.0));
        Ok(())
    })();
    let item = CFDictionary::from_CFType_pairs(&query(&service));
    let status = unsafe { SecItemDelete(item.as_concrete_TypeRef()) };
    ensure!(status == 0, "test item cleanup failed ({status})");
    test
}
