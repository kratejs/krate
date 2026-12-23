//! Generic passwords in the login keychain.

use security_framework::passwords;

use crate::{Error, Result};

/// `errSecItemNotFound`.
const NOT_FOUND: i32 = -25300;

fn failed(what: &str, e: &security_framework::base::Error) -> Error {
    Error::failed(format!("the keychain could not {what} the secret: {e}"))
}

/// Replaces what is there.
pub fn set(service: &str, key: &str, value: &[u8]) -> Result<()> {
    // The keychain keeps the old value when the new one is empty.
    if value.is_empty() {
        remove(service, key)?;
    }
    passwords::set_generic_password(service, key, value).map_err(|e| failed("store", &e))
}

pub fn get(service: &str, key: &str) -> Result<Option<Vec<u8>>> {
    match passwords::get_generic_password(service, key) {
        Ok(value) => Ok(Some(value)),
        Err(e) if e.code() == NOT_FOUND => Ok(None),
        Err(e) => Err(failed("read", &e)),
    }
}

pub fn remove(service: &str, key: &str) -> Result<()> {
    match passwords::delete_generic_password(service, key) {
        Err(e) if e.code() != NOT_FOUND => Err(failed("remove", &e)),
        _ => Ok(()),
    }
}
