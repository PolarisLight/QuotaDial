#[cfg(windows)]
mod platform {
    use windows_sys::Win32::Security::Credentials::{
        CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE,
        CRED_TYPE_GENERIC,
    };

    fn target(preview: bool, id: &str) -> Vec<u16> {
        let scope = if preview { "Preview" } else { "Desktop" };
        format!("QuotaDial/{scope}/API/{id}")
            .encode_utf16()
            .chain(Some(0))
            .collect()
    }

    pub fn read(preview: bool, id: &str) -> Option<String> {
        let target = target(preview, id);
        let mut value = std::ptr::null_mut();
        // Credential Manager owns the returned allocation until CredFree.
        unsafe {
            if CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut value) == 0 {
                return None;
            }
            let record = &*value;
            let key = if record.CredentialBlob.is_null() || record.CredentialBlobSize == 0 {
                None
            } else {
                let bytes = std::slice::from_raw_parts(
                    record.CredentialBlob,
                    record.CredentialBlobSize as usize,
                );
                std::str::from_utf8(bytes).ok().map(str::to_owned)
            };
            CredFree(value.cast());
            key
        }
    }

    pub fn write(preview: bool, id: &str, key: &str) -> Result<(), &'static str> {
        let mut target = target(preview, id);
        let mut blob = key.as_bytes().to_vec();
        let record = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: target.as_mut_ptr(),
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..Default::default()
        };
        // Target and blob remain allocated throughout the copy into Credential Manager.
        let ok = unsafe { CredWriteW(&record, 0) };
        blob.fill(0);
        if ok == 0 {
            Err("无法保存到 Windows 凭据管理器")
        } else {
            Ok(())
        }
    }

    pub fn delete(preview: bool, id: &str) {
        let target = target(preview, id);
        unsafe {
            CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0);
        }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use core_foundation::{
        base::{CFType, CFTypeRef, TCFType},
        boolean::CFBoolean,
        data::CFData,
        dictionary::{CFDictionary, CFDictionaryRef, CFMutableDictionary},
        string::{CFString, CFStringRef},
    };
    use std::ptr::null_mut;

    const ITEM_NOT_FOUND: i32 = -25_300;
    const DUPLICATE_ITEM: i32 = -25_299;

    #[link(name = "Security", kind = "framework")]
    extern "C" {
        static kSecClass: CFStringRef;
        static kSecClassGenericPassword: CFStringRef;
        static kSecAttrService: CFStringRef;
        static kSecAttrAccount: CFStringRef;
        static kSecReturnData: CFStringRef;
        static kSecValueData: CFStringRef;
        fn SecItemCopyMatching(query: CFDictionaryRef, result: *mut CFTypeRef) -> i32;
        fn SecItemAdd(attributes: CFDictionaryRef, result: *mut CFTypeRef) -> i32;
        fn SecItemUpdate(query: CFDictionaryRef, attributes: CFDictionaryRef) -> i32;
        fn SecItemDelete(query: CFDictionaryRef) -> i32;
    }

    fn query(preview: bool, id: &str) -> CFMutableDictionary<CFString, CFType> {
        let service = if preview {
            "space.cyhao.yetform.quotadial.preview.api"
        } else {
            "space.cyhao.yetform.quotadial.api"
        };
        // The Security framework owns these static attribute names.
        unsafe {
            CFMutableDictionary::from_CFType_pairs(&[
                (
                    CFString::wrap_under_get_rule(kSecClass),
                    CFString::wrap_under_get_rule(kSecClassGenericPassword).into_CFType(),
                ),
                (
                    CFString::wrap_under_get_rule(kSecAttrService),
                    CFString::new(service).into_CFType(),
                ),
                (
                    CFString::wrap_under_get_rule(kSecAttrAccount),
                    CFString::new(id).into_CFType(),
                ),
            ])
        }
    }

    pub fn read(preview: bool, id: &str) -> Option<String> {
        let mut query = query(preview, id);
        let mut result = std::ptr::null();
        // Requesting only data returns a retained CFData for this single account.
        let data = unsafe {
            query.set(
                CFString::wrap_under_get_rule(kSecReturnData),
                CFBoolean::true_value().into_CFType(),
            );
            if SecItemCopyMatching(query.as_concrete_TypeRef(), &mut result) != 0
                || result.is_null()
            {
                return None;
            }
            CFType::wrap_under_create_rule(result).downcast_into::<CFData>()?
        };
        std::str::from_utf8(data.bytes()).ok().map(str::to_owned)
    }

    pub fn write(preview: bool, id: &str, key: &str) -> Result<(), &'static str> {
        let mut query = query(preview, id);
        // Send the key directly to Security.framework without arguments or a temporary file.
        let status = unsafe {
            let key_data = CFData::from_buffer(key.as_bytes()).into_CFType();
            let data_attribute = CFString::wrap_under_get_rule(kSecValueData);
            let attributes =
                CFDictionary::from_CFType_pairs(&[(data_attribute.clone(), key_data.clone())]);
            let status = SecItemUpdate(
                query.as_concrete_TypeRef(),
                attributes.as_concrete_TypeRef(),
            );
            if status == ITEM_NOT_FOUND {
                query.set(data_attribute, key_data);
                let status = SecItemAdd(query.as_concrete_TypeRef(), null_mut());
                if status == DUPLICATE_ITEM {
                    let query = self::query(preview, id);
                    SecItemUpdate(
                        query.as_concrete_TypeRef(),
                        attributes.as_concrete_TypeRef(),
                    )
                } else {
                    status
                }
            } else {
                status
            }
        };
        if status == 0 {
            Ok(())
        } else {
            Err("无法保存到 macOS 钥匙串")
        }
    }

    pub fn delete(preview: bool, id: &str) {
        let query = query(preview, id);
        // The query is scoped to this app and subscription.
        unsafe { SecItemDelete(query.as_concrete_TypeRef()) };
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod platform {
    pub fn read(_preview: bool, _id: &str) -> Option<String> {
        None
    }
    pub fn write(_preview: bool, _id: &str, _key: &str) -> Result<(), &'static str> {
        Err("此系统尚未接入 API Key 存储")
    }
    pub fn delete(_preview: bool, _id: &str) {}
}

pub use platform::{delete, read, write};
