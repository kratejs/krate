//! Generic credentials in the Credential Manager, named `<app>/<key>`.

use windows::Win32::Foundation::ERROR_NOT_FOUND;
use windows::Win32::Security::Credentials::{
    CRED_MAX_CREDENTIAL_BLOB_SIZE, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW,
    CredDeleteW, CredFree, CredReadW, CredWriteW,
};
use windows::core::{HSTRING, PWSTR};

use super::wide;
use crate::{Error, Result};

fn name(service: &str, key: &str) -> HSTRING {
    wide(&format!("{service}/{key}"))
}

fn missing(e: &windows::core::Error) -> bool {
    e.code() == ERROR_NOT_FOUND.to_hresult()
}

pub fn set(service: &str, key: &str, value: &[u8]) -> Result<()> {
    if value.len() > CRED_MAX_CREDENTIAL_BLOB_SIZE as usize {
        return Err(Error::failed(format!(
            "a credential of Windows holds at most {CRED_MAX_CREDENTIAL_BLOB_SIZE} bytes"
        )));
    }
    let (name, user) = (name(service, key), wide(key));
    let credential = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(name.as_ptr().cast_mut()),
        UserName: PWSTR(user.as_ptr().cast_mut()),
        CredentialBlobSize: value.len() as u32,
        CredentialBlob: value.as_ptr().cast_mut(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        ..CREDENTIALW::default()
    };
    // SAFETY: the strings and the value outlive the call, which only reads
    // them.
    Ok(unsafe { CredWriteW(&raw const credential, 0)? })
}

pub fn get(service: &str, key: &str) -> Result<Option<Vec<u8>>> {
    let mut found = std::ptr::null_mut();
    // SAFETY: the pointer is written on success, and then freed once.
    unsafe {
        match CredReadW(&name(service, key), CRED_TYPE_GENERIC, None, &raw mut found) {
            Err(e) if missing(&e) => return Ok(None),
            done => done?,
        }
        let c = &*found;
        let value = if c.CredentialBlob.is_null() {
            Vec::new()
        } else {
            std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize).to_vec()
        };
        CredFree(found.cast());
        Ok(Some(value))
    }
}

pub fn remove(service: &str, key: &str) -> Result<()> {
    // SAFETY: the name is read only.
    match unsafe { CredDeleteW(&name(service, key), CRED_TYPE_GENERIC, None) } {
        Err(e) if !missing(&e) => Err(e.into()),
        _ => Ok(()),
    }
}
