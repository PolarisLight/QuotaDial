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

#[cfg(not(windows))]
mod platform {
    pub fn read(_preview: bool, _id: &str) -> Option<String> {
        None
    }
    pub fn write(_preview: bool, _id: &str, _key: &str) -> Result<(), &'static str> {
        Err("此版本的 API Key 管理使用 Windows 凭据管理器")
    }
    pub fn delete(_preview: bool, _id: &str) {}
}

pub use platform::{delete, read, write};
