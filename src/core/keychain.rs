//! Secrets in the login keychain, stored as generic passwords of this app.

use std::ptr::{self, NonNull};

use objc2_core_foundation::{CFBoolean, CFData, CFDictionary, CFRetained, CFString, CFType};
use objc2_security::{
    SecItemAdd, SecItemCopyMatching, SecItemDelete, SecItemUpdate, errSecItemNotFound, errSecSuccess, kSecAttrAccount,
    kSecAttrService, kSecClass, kSecClassGenericPassword, kSecMatchLimit, kSecMatchLimitOne, kSecReturnData,
    kSecValueData,
};

use crate::platform::log;

const SERVICE: &str = "app.sharemac.ShareMac";

pub fn get(account: &str) -> Option<String> {
    // SAFETY: the constants are valid for the life of the process.
    let (return_data, match_limit, one) = unsafe { (kSecReturnData, kSecMatchLimit, kSecMatchLimitOne) };
    let query = entry(account, &[(return_data, CFBoolean::new(true)), (match_limit, one)]);
    let mut item: *const CFType = ptr::null();
    // SAFETY: the query holds the value types its keys ask for, and `item` is a valid place for the result.
    let status = unsafe { SecItemCopyMatching(query.as_opaque(), &mut item) };
    if status != errSecSuccess {
        return None;
    }
    let item = NonNull::new(item.cast_mut())?;
    // SAFETY: a successful "copy" call hands over one reference to the result.
    let data = unsafe { CFRetained::from_raw(item) }.downcast::<CFData>().ok()?;
    String::from_utf8(data.to_vec()).ok()
}

/// Stores `value`, or removes the entry when `value` is empty. False when the keychain refused.
pub fn set(account: &str, value: &str) -> bool {
    let query = entry(account, &[]);
    if value.is_empty() {
        // SAFETY: the query holds the value types its keys ask for.
        let status = unsafe { SecItemDelete(query.as_opaque()) };
        return status == errSecSuccess || status == errSecItemNotFound;
    }
    let data = CFData::from_bytes(value.as_bytes());
    // SAFETY: the constant is valid for the life of the process.
    let value_data = unsafe { kSecValueData };
    let update = CFDictionary::<CFString, CFType>::from_slices(&[value_data], &[&data]);
    // SAFETY: both dictionaries hold the value types their keys ask for.
    let mut status = unsafe { SecItemUpdate(query.as_opaque(), update.as_opaque()) };
    if status == errSecItemNotFound {
        let item = entry(account, &[(value_data, &data)]);
        // SAFETY: the dictionary holds the value types its keys ask for; no result is requested.
        status = unsafe { SecItemAdd(item.as_opaque(), ptr::null_mut()) };
    }
    if status != errSecSuccess {
        log(&format!("keychain write failed ({status})"));
    }
    status == errSecSuccess
}

/// The attributes that identify the entry of `account`, plus `extra`.
fn entry(account: &str, extra: &[(&CFString, &CFType)]) -> CFRetained<CFDictionary<CFString, CFType>> {
    let service = CFString::from_static_str(SERVICE);
    let account = CFString::from_str(account);
    // SAFETY: the constants are valid for the life of the process.
    let (class, password, service_key, account_key) =
        unsafe { (kSecClass, kSecClassGenericPassword, kSecAttrService, kSecAttrAccount) };
    let identity: [(&CFString, &CFType); 3] = [(class, password), (service_key, &service), (account_key, &account)];
    let (keys, values): (Vec<_>, Vec<_>) = identity.into_iter().chain(extra.iter().copied()).unzip();
    CFDictionary::from_slices(&keys, &values)
}
