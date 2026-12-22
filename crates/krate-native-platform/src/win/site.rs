//! Cookies and site data of WebView2. All webviews of the app share them, so
//! any one answers.

use std::time::{Duration, Instant};

use tokio::sync::oneshot;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    CallDevToolsProtocolMethodCompletedHandler, ClearBrowsingDataCompletedHandler,
    GetCookiesCompletedHandler,
};
use windows::core::{BOOL, HSTRING, Interface, Result as ComResult, h};

use super::webview::text;
use super::{Win, wide};
use crate::dialog::Answer;
use crate::site::{Cookie, SameSite, SiteData, cookie_site};
use crate::toolkit::{Core, Native};
use crate::{AppHandle, Error, ORIGIN, Result};

/// How long the runtime may take to remove one kind of data.
const CLEAR_WITHIN: Duration = Duration::from_secs(10);
/// How long a removed cookie may still be there.
const GONE_WITHIN: Duration = Duration::from_secs(2);
const LOOK_EVERY: Duration = Duration::from_millis(25);

const SAME_SITE: [(COREWEBVIEW2_COOKIE_SAME_SITE_KIND, SameSite); 3] = [
    (COREWEBVIEW2_COOKIE_SAME_SITE_KIND_NONE, SameSite::None),
    (COREWEBVIEW2_COOKIE_SAME_SITE_KIND_LAX, SameSite::Lax),
    (COREWEBVIEW2_COOKIE_SAME_SITE_KIND_STRICT, SameSite::Strict),
];

fn page(core: &Core<Win>) -> Result<ICoreWebView2> {
    let ids = core.window_ids().into_iter();
    let page = ids.flat_map(|id| core.webviews(id)).next();
    page.map(|w| w.page.clone()).ok_or_else(|| {
        Error::failed("no webview is open; cookies can be reached once there is a window")
    })
}

fn manager(core: &Core<Win>) -> Result<ICoreWebView2CookieManager> {
    let page = page(core)?.cast::<ICoreWebView2_2>();
    let page = page.map_err(|_| Error::Unsupported("a cookie in this WebView2".into()))?;
    // SAFETY: called on the main thread, like everything here.
    Ok(unsafe { page.CookieManager()? })
}

fn read(c: &ICoreWebView2Cookie) -> ComResult<Cookie> {
    let flag = |get: &dyn Fn(*mut BOOL) -> ComResult<()>| {
        let mut on = BOOL(0);
        get(&raw mut on).map(|()| on.as_bool())
    };
    let (mut expires, mut same_site) = (0.0, COREWEBVIEW2_COOKIE_SAME_SITE_KIND_NONE);
    // SAFETY: as above; the values are written by the calls.
    unsafe {
        c.SameSite(&raw mut same_site)?;
        let session = flag(&|p| c.IsSession(p))?;
        if !session {
            c.Expires(&raw mut expires)?;
        }
        let same_site = SAME_SITE.iter().find(|(kind, _)| *kind == same_site);
        Ok(Cookie {
            name: text(|p| c.Name(p)),
            value: text(|p| c.Value(p)),
            domain: text(|p| c.Domain(p)),
            path: text(|p| c.Path(p)),
            expires: (!session).then_some((expires as i64).saturating_mul(1000)),
            secure: flag(&|p| c.IsSecure(p))?,
            http_only: flag(&|p| c.IsHttpOnly(p))?,
            same_site: same_site.map(|(_, s)| *s),
        })
    }
}

fn read_all(list: &ICoreWebView2CookieList) -> ComResult<Vec<Cookie>> {
    let mut count = 0;
    // SAFETY: as above.
    unsafe {
        list.Count(&raw mut count)?;
        let all = (0..count).filter_map(|i| read(&list.GetValueAtIndex(i).ok()?).ok());
        Ok(all.collect())
    }
}

/// Starts something on the main thread and waits for its answer.
async fn ask<T: Send + 'static>(
    handle: &AppHandle,
    start: impl FnOnce(&Core<Win>, Answer<Result<T>>) -> Result<()> + Send + 'static,
) -> Result<T> {
    let (tx, rx) = oneshot::channel();
    // Nobody waits any more when an answer comes too late.
    let answer: Answer<Result<T>> = Box::new(move |v| drop(tx.send(v)));
    handle
        .call(move |_| start(&Win::current(), answer))
        .await??;
    rx.await
        .map_err(|_| Error::failed("WebView2 gave no answer"))?
}

fn list(core: &Core<Win>, site: &HSTRING, answer: Answer<Result<Vec<Cookie>>>) -> Result<()> {
    let done = GetCookiesCompletedHandler::create(Box::new(move |status, list| {
        let all = status.and_then(|()| list.as_ref().map_or(Ok(Vec::new()), read_all));
        answer(all.map_err(Error::from));
        Ok(())
    }));
    // SAFETY: called on the main thread.
    Ok(unsafe { manager(core)?.GetCookies(site, &done)? })
}

pub fn cookies(core: &Core<Win>, url: &str, answer: Answer<Result<Vec<Cookie>>>) -> Result<()> {
    list(core, &wide(&cookie_site(url)?.0), answer)
}

pub fn set_cookie(core: &Core<Win>, url: &str, c: &Cookie) -> Result<()> {
    let (_, host) = cookie_site(url)?;
    let or = |s: &str, other: &str| wide(if s.is_empty() { other } else { s });
    let (domain, path) = (or(&c.domain, &host), or(&c.path, "/"));
    let manager = manager(core)?;
    // SAFETY: as above.
    unsafe {
        let made = manager.CreateCookie(&wide(&c.name), &wide(&c.value), &domain, &path)?;
        if let Some(ms) = c.expires {
            made.SetExpires(ms.div_euclid(1000) as f64)?;
        }
        made.SetIsHttpOnly(c.http_only)?;
        made.SetIsSecure(c.secure)?;
        if let Some((kind, _)) = SAME_SITE.iter().find(|(_, s)| Some(*s) == c.same_site) {
            made.SetSameSite(*kind)?;
        }
        Ok(manager.AddOrUpdateCookie(&made)?)
    }
}

pub fn delete_cookie(
    core: &Core<Win>,
    url: &str,
    name: &str,
    answer: Answer<Result<()>>,
) -> Result<()> {
    let site = wide(&cookie_site(url)?.0);
    let (handle, name) = (core.handle.clone(), name.to_owned());
    core.options
        .runtime
        .spawn(async move { answer(delete(&handle, site, name).await) });
    Ok(())
}

/// WebView2 removes a cookie some time later and does not tell when, so this
/// looks until it is gone. One that stays is removed by its domain and path.
async fn delete(handle: &AppHandle, site: HSTRING, name: String) -> Result<()> {
    let (of, wanted) = (site.clone(), wide(&name));
    let first = move |core: &Core<Win>| -> Result<()> {
        // SAFETY: called on the main thread.
        Ok(unsafe { manager(core)?.DeleteCookies(&wanted, &of)? })
    };
    handle.call(move |_| first(&Win::current())).await??;
    let left = still_there(handle, &site, &name).await?;
    if left.is_empty() {
        return Ok(());
    }
    let again = move |core: &Core<Win>| -> Result<()> {
        let manager = manager(core)?;
        for c in left {
            let (name, domain, path) = (wide(&c.name), wide(&c.domain), wide(&c.path));
            // SAFETY: as above.
            unsafe { manager.DeleteCookiesWithDomainAndPath(&name, &domain, &path)? };
        }
        Ok(())
    };
    handle.call(move |_| again(&Win::current())).await??;
    still_there(handle, &site, &name).await.map(drop)
}

/// The cookies of a name that do not go away in time.
async fn still_there(handle: &AppHandle, site: &HSTRING, name: &str) -> Result<Vec<Cookie>> {
    let since = Instant::now();
    loop {
        let site = site.clone();
        let mut left = ask(handle, move |core, answer| list(core, &site, answer)).await?;
        left.retain(|c| c.name == name);
        if left.is_empty() || since.elapsed() > GONE_WITHIN {
            return Ok(left);
        }
        tokio::time::sleep(LOOK_EVERY).await;
    }
}

/// Something the runtime removes in one call.
#[derive(Clone, Copy)]
struct Kind {
    name: &'static str,
    bits: COREWEBVIEW2_BROWSING_DATA_KINDS,
    /// What the DevTools protocol calls it.
    storage: Option<&'static str>,
}

const COOKIES: Kind = Kind {
    name: "cookies",
    bits: COREWEBVIEW2_BROWSING_DATA_KINDS_COOKIES,
    storage: None,
};
const CACHE: Kind = Kind {
    name: "disk cache",
    bits: COREWEBVIEW2_BROWSING_DATA_KINDS_DISK_CACHE,
    storage: None,
};
/// The parts of `ALL_DOM_STORAGE`, whose one call never ends on Windows on ARM.
const STORAGE: [Kind; 6] = {
    const fn kind(
        name: &'static str,
        bits: COREWEBVIEW2_BROWSING_DATA_KINDS,
        storage: &'static str,
    ) -> Kind {
        Kind {
            name,
            bits,
            storage: Some(storage),
        }
    }
    [
        kind(
            "file systems",
            COREWEBVIEW2_BROWSING_DATA_KINDS_FILE_SYSTEMS,
            "file_systems",
        ),
        kind(
            "IndexedDB",
            COREWEBVIEW2_BROWSING_DATA_KINDS_INDEXED_DB,
            "indexeddb",
        ),
        kind(
            "local storage",
            COREWEBVIEW2_BROWSING_DATA_KINDS_LOCAL_STORAGE,
            "local_storage",
        ),
        kind(
            "cache storage",
            COREWEBVIEW2_BROWSING_DATA_KINDS_CACHE_STORAGE,
            "cache_storage",
        ),
        kind("WebSQL", COREWEBVIEW2_BROWSING_DATA_KINDS_WEB_SQL, "websql"),
        kind(
            "service workers",
            COREWEBVIEW2_BROWSING_DATA_KINDS_SERVICE_WORKERS,
            "service_workers",
        ),
    ]
};

impl Kind {
    fn is(self, bits: COREWEBVIEW2_BROWSING_DATA_KINDS) -> bool {
        self.bits == bits
    }

    fn failed(self, why: impl std::fmt::Display) -> Error {
        Error::failed(format!("removing the {}: {why}", self.name))
    }
}

pub fn clear(core: &Core<Win>, what: SiteData, answer: Answer<Result<()>>) -> Result<()> {
    page(core)?;
    let handle = core.handle.clone();
    core.options
        .runtime
        .spawn(async move { answer(clear_all(&handle, what).await) });
    Ok(())
}

/// One call for each kind, so that one the runtime never ends does not hold the
/// others back and is named in the error.
async fn clear_all(handle: &AppHandle, what: SiteData) -> Result<()> {
    let mut kinds = Vec::new();
    kinds.extend(what.cookies.then_some(COOKIES));
    kinds.extend(what.cache.then_some(CACHE));
    kinds.extend(STORAGE.into_iter().filter(|_| what.storage));
    for kind in kinds {
        // Chromium has no WebSQL any more.
        let web_sql = kind.is(COREWEBVIEW2_BROWSING_DATA_KINDS_WEB_SQL);
        // On ARM the call for storage never ends and leaves the webview unable
        // to answer anything.
        if let (true, Some(storage)) = (cfg!(target_arch = "aarch64"), kind.storage) {
            match clear_by_protocol(handle, storage).await {
                Err(e) if !web_sql => return Err(kind.failed(e)),
                _ => continue,
            }
        }
        let call = ask(handle, move |core, answer| clear_kind(core, kind, answer));
        if let Ok(done) = tokio::time::timeout(CLEAR_WITHIN, call).await {
            done.map_err(|e| match e {
                Error::Unsupported(_) => e,
                e => kind.failed(e),
            })?;
            continue;
        }
        let other = match kind.storage {
            Some(storage) => clear_by_protocol(handle, storage).await,
            None => Err(Error::failed("there is no other way")),
        };
        // An app that does not use these has nothing there to remove.
        let unused = web_sql || kind.is(COREWEBVIEW2_BROWSING_DATA_KINDS_FILE_SYSTEMS);
        if let Err(e) = other
            && !unused
        {
            return Err(kind.failed(format_args!("it did not end in time, and {e}")));
        }
    }
    Ok(())
}

fn clear_kind(core: &Core<Win>, kind: Kind, answer: Answer<Result<()>>) -> Result<()> {
    let profile = || {
        let page = page(core).ok()?.cast::<ICoreWebView2_13>().ok()?;
        // SAFETY: called on the main thread.
        unsafe { page.Profile().ok()?.cast::<ICoreWebView2Profile2>().ok() }
    };
    let Some(profile) = profile() else {
        if !kind.is(COREWEBVIEW2_BROWSING_DATA_KINDS_COOKIES) {
            let what = "removing the cache and storage in this WebView2";
            return Err(Error::Unsupported(what.into()));
        }
        // SAFETY: as above.
        unsafe { manager(core)?.DeleteAllCookies()? };
        answer(Ok(()));
        return Ok(());
    };
    let done = ClearBrowsingDataCompletedHandler::create(Box::new(move |status| {
        answer(status.map_err(Error::from));
        Ok(())
    }));
    // SAFETY: as above.
    Ok(unsafe { profile.ClearBrowsingData(kind.bits, &done)? })
}

/// Removes one kind of storage of the app origin.
async fn clear_by_protocol(handle: &AppHandle, storage: &'static str) -> Result<()> {
    let call = ask(handle, move |core, answer: Answer<Result<()>>| {
        let page = page(core)?;
        let params = serde_json::json!({ "origin": ORIGIN, "storageTypes": storage });
        let done =
            CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |status, _| {
                answer(status.map_err(Error::from));
                Ok(())
            }));
        let params = wide(&params.to_string());
        // SAFETY: called on the main thread.
        Ok(unsafe {
            page.CallDevToolsProtocolMethod(h!("Storage.clearDataForOrigin"), &params, &done)?
        })
    });
    let end = tokio::time::timeout(CLEAR_WITHIN, call).await;
    end.unwrap_or_else(|_| Err(Error::failed("the DevTools protocol did not answer")))
}
