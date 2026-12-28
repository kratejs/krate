//! Cookies and site data of WebKit. All webviews of the app share one store.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_foundation::{
    NSArray, NSDate, NSHTTPCookie, NSHTTPCookieDomain, NSHTTPCookieExpires, NSHTTPCookieName,
    NSHTTPCookiePath, NSHTTPCookieSameSiteLax, NSHTTPCookieSameSitePolicy,
    NSHTTPCookieSameSiteStrict, NSHTTPCookieSecure, NSHTTPCookieValue, NSMutableDictionary, NSSet,
    NSString,
};
use objc2_web_kit::{
    WKHTTPCookieStore, WKWebsiteDataStore, WKWebsiteDataTypeCookies, WKWebsiteDataTypeDiskCache,
    WKWebsiteDataTypeFetchCache, WKWebsiteDataTypeIndexedDBDatabases,
    WKWebsiteDataTypeLocalStorage, WKWebsiteDataTypeMemoryCache,
    WKWebsiteDataTypeOfflineWebApplicationCache, WKWebsiteDataTypeServiceWorkerRegistrations,
    WKWebsiteDataTypeSessionStorage, WKWebsiteDataTypeWebSQLDatabases,
};

use super::{Mac, callback};
use crate::dialog::Answer;
use crate::site::{Cookie, SameSite, SiteData, cookie_site, is_sent_to};
use crate::{Error, Result};

/// A block that answers once. WebKit calls it on the main thread.
fn once(answer: Answer<Result<()>>) -> RcBlock<dyn Fn()> {
    let answer = Cell::new(Some(answer));
    RcBlock::new(move || {
        if let Some(answer) = answer.take() {
            callback((), |_| answer(Ok(())));
        }
    })
}

fn read(c: &NSHTTPCookie) -> Cookie {
    let expires = c.expiresDate().map(|d| d.timeIntervalSince1970());
    let policy = c
        .sameSitePolicy()
        .map(|p| p.to_string().to_ascii_lowercase());
    Cookie {
        name: c.name().to_string(),
        value: c.value().to_string(),
        domain: c.domain().to_string(),
        path: c.path().to_string(),
        expires: expires.map(|s| (s as i64).saturating_mul(1000)),
        secure: c.isSecure(),
        http_only: c.isHTTPOnly(),
        same_site: match policy.as_deref() {
            Some("lax") => Some(SameSite::Lax),
            Some("strict") => Some(SameSite::Strict),
            _ => None,
        },
    }
}

fn write(host: &str, c: &Cookie) -> Option<Retained<NSHTTPCookie>> {
    let text = |s: &str| NSString::from_str(s);
    let or = |s: &str, other: &str| text(if s.is_empty() { other } else { s });
    let all = NSMutableDictionary::<NSString, AnyObject>::new();
    let set = |key: &NSString, value: &AnyObject| all.insert(key, value);
    // SAFETY: the keys are constants of the system, and the values have the
    // types they ask for.
    unsafe {
        set(NSHTTPCookieName, &text(&c.name));
        set(NSHTTPCookieValue, &text(&c.value));
        set(NSHTTPCookieDomain, &or(&c.domain, host));
        set(NSHTTPCookiePath, &or(&c.path, "/"));
        if let Some(ms) = c.expires {
            let date = NSDate::dateWithTimeIntervalSince1970(ms.div_euclid(1000) as f64);
            set(NSHTTPCookieExpires, &date);
        }
        if c.secure {
            set(NSHTTPCookieSecure, &text("TRUE"));
        }
        if c.http_only {
            // Has no constant.
            set(&text("HttpOnly"), &text("TRUE"));
        }
        match c.same_site {
            Some(SameSite::Lax) => set(NSHTTPCookieSameSitePolicy, NSHTTPCookieSameSiteLax),
            Some(SameSite::Strict) => set(NSHTTPCookieSameSitePolicy, NSHTTPCookieSameSiteStrict),
            Some(SameSite::None) | None => {}
        }
        NSHTTPCookie::cookieWithProperties(&all)
    }
}

/// Finds the cookies that are sent to a host.
fn find(
    jar: &WKHTTPCookieStore,
    host: String,
    then: impl FnOnce(Vec<(Retained<NSHTTPCookie>, Cookie)>) + 'static,
) {
    let then = Cell::new(Some(then));
    let done = RcBlock::new(move |all: std::ptr::NonNull<NSArray<NSHTTPCookie>>| {
        let Some(then) = then.take() else { return };
        // SAFETY: WebKit passes an array that lives during the call.
        let all = unsafe { all.as_ref() }.to_vec();
        let all = all.into_iter().map(|c| {
            let read = read(&c);
            (c, read)
        });
        let all = all.filter(|(_, c)| is_sent_to(&c.domain, &host)).collect();
        callback((), |_| then(all));
    });
    // SAFETY: called on the main thread.
    unsafe { jar.getAllCookies(&done) };
}

impl Mac {
    fn store(&self) -> Retained<WKWebsiteDataStore> {
        // SAFETY: called on the main thread, like everything here.
        unsafe { WKWebsiteDataStore::defaultDataStore(self.mtm) }
    }

    fn jar(&self) -> Retained<WKHTTPCookieStore> {
        // SAFETY: as above.
        unsafe { self.store().httpCookieStore() }
    }

    pub fn read_cookies(&self, url: &str, answer: Answer<Result<Vec<Cookie>>>) -> Result<()> {
        let (_, host) = cookie_site(url)?;
        find(&self.jar(), host, |all| {
            answer(Ok(all.into_iter().map(|(_, c)| c).collect()));
        });
        Ok(())
    }

    pub fn write_cookie(&self, url: &str, c: &Cookie, answer: Answer<Result<()>>) -> Result<()> {
        let (_, host) = cookie_site(url)?;
        let made = write(&host, c).ok_or_else(|| Error::failed("macOS refused the cookie"))?;
        // SAFETY: as above.
        unsafe {
            self.jar()
                .setCookie_completionHandler(&made, Some(&once(answer)));
        }
        Ok(())
    }

    pub fn remove_cookie(&self, url: &str, name: &str, answer: Answer<Result<()>>) -> Result<()> {
        let (_, host) = cookie_site(url)?;
        let (jar, name) = (self.jar(), name.to_owned());
        find(&jar.clone(), host, move |mut all| {
            all.retain(|(_, c)| c.name == name);
            if all.is_empty() {
                answer(Ok(()));
                return;
            }
            let left = Rc::new(RefCell::new((all.len(), Some(answer))));
            for (cookie, _) in all {
                let left = left.clone();
                let done = RcBlock::new(move || {
                    let last = {
                        let mut left = left.borrow_mut();
                        left.0 -= 1;
                        if left.0 == 0 { left.1.take() } else { None }
                    };
                    if let Some(answer) = last {
                        callback((), |_| answer(Ok(())));
                    }
                });
                // SAFETY: as above.
                unsafe { jar.deleteCookie_completionHandler(&cookie, Some(&done)) };
            }
        });
        Ok(())
    }

    pub fn clear_data(&self, what: SiteData, answer: Answer<Result<()>>) -> Result<()> {
        clear(&self.store(), what, answer);
        Ok(())
    }
}

/// Empties the cache in memory of the pages of the app, and nothing on disk.
pub fn empty_memory_cache(mtm: MainThreadMarker) {
    // SAFETY: constants of WebKit, and calls on the main thread.
    unsafe {
        WKWebsiteDataStore::defaultDataStore(mtm)
            .removeDataOfTypes_modifiedSince_completionHandler(
                &NSSet::from_slice(&[WKWebsiteDataTypeMemoryCache]),
                &NSDate::dateWithTimeIntervalSince1970(0.0),
                &RcBlock::new(|| {}),
            );
    }
}

/// Empties a data store.
pub fn clear(store: &WKWebsiteDataStore, what: SiteData, answer: Answer<Result<()>>) {
    let mut types: Vec<&NSString> = Vec::new();
    // SAFETY: constants of WebKit, and a call on the main thread.
    unsafe {
        if what.cookies {
            types.push(WKWebsiteDataTypeCookies);
        }
        if what.cache {
            types.extend([
                WKWebsiteDataTypeDiskCache,
                WKWebsiteDataTypeMemoryCache,
                WKWebsiteDataTypeOfflineWebApplicationCache,
                WKWebsiteDataTypeFetchCache,
            ]);
        }
        if what.storage {
            types.extend([
                WKWebsiteDataTypeLocalStorage,
                WKWebsiteDataTypeSessionStorage,
                WKWebsiteDataTypeIndexedDBDatabases,
                WKWebsiteDataTypeWebSQLDatabases,
                WKWebsiteDataTypeServiceWorkerRegistrations,
            ]);
        }
        store.removeDataOfTypes_modifiedSince_completionHandler(
            &NSSet::from_slice(&types),
            &NSDate::dateWithTimeIntervalSince1970(0.0),
            &once(answer),
        );
    }
}
