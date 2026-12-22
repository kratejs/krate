//! The credential store of the system: the Secret Service on Linux, the
//! Keychain on macOS and the Credential Manager on Windows. It needs no
//! window and no app.
//!
//! A secret has a service, which is the id of the app, and a key.

use crate::Result;

#[cfg(target_os = "linux")]
use crate::linux::secrets as store;

/// Whether there is a store. On Linux that depends on what is installed.
pub async fn available() -> bool {
    store::available().await
}

pub async fn set(service: &str, key: &str, value: &str) -> Result<()> {
    store::set(service, key, value).await
}

/// `None` when nothing is stored under the key.
pub async fn get(service: &str, key: &str) -> Result<Option<String>> {
    store::get(service, key).await
}

/// Removing what is not there is fine.
pub async fn remove(service: &str, key: &str) -> Result<()> {
    store::remove(service, key).await
}

/// Those stores answer at once, unless they ask the user, so they get a
/// thread of their own.
#[cfg(any(windows, target_os = "macos"))]
mod store {
    use super::Result;
    use crate::Error;
    #[cfg(target_os = "macos")]
    use crate::mac::secrets as os;
    #[cfg(windows)]
    use crate::win::secrets as os;

    async fn run<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
        let done = tokio::task::spawn_blocking(f).await;
        done.unwrap_or_else(|e| Err(Error::failed(e.to_string())))
    }

    pub async fn available() -> bool {
        true
    }

    pub async fn set(service: &str, key: &str, value: &str) -> Result<()> {
        let (service, key, value) = (service.to_owned(), key.to_owned(), value.to_owned());
        run(move || os::set(&service, &key, value.as_bytes())).await
    }

    pub async fn get(service: &str, key: &str) -> Result<Option<String>> {
        let (service, key) = (service.to_owned(), key.to_owned());
        let found = run(move || os::get(&service, &key)).await?;
        Ok(found.map(|v| String::from_utf8_lossy(&v).into_owned()))
    }

    pub async fn remove(service: &str, key: &str) -> Result<()> {
        let (service, key) = (service.to_owned(), key.to_owned());
        run(move || os::remove(&service, &key)).await
    }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
mod store {
    use super::Result;
    use crate::Error;

    fn none<T>() -> Result<T> {
        Err(Error::Unsupported("a credential store".into()))
    }

    pub async fn available() -> bool {
        false
    }

    pub async fn set(_: &str, _: &str, _: &str) -> Result<()> {
        none()
    }

    pub async fn get(_: &str, _: &str) -> Result<Option<String>> {
        none()
    }

    pub async fn remove(_: &str, _: &str) -> Result<()> {
        none()
    }
}
