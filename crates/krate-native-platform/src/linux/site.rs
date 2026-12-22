//! Cookies and site data of WebKitGTK. Its calls answer later, through a
//! callback that is told once.

use std::ffi::c_int;

use super::ffi::{NULL, Ptr, Str, cstr, text};
use super::{Gtk, api, callback};
use crate::dialog::Answer;
use crate::site::{Cookie, SameSite, SiteData, cookie_site, is_sent_to};
use crate::{Error, Result};

const ACCEPT_ALWAYS: c_int = 0;
const SQLITE: c_int = 1;

/// Bits of `WebKitWebsiteDataTypes`.
const CACHE: u32 = 1 | 1 << 1;
/// Session and local storage, IndexedDB, service workers and their caches.
const STORAGE: u32 = 1 << 3 | 1 << 4 | 1 << 6 | 1 << 12 | 1 << 13;
const COOKIES: u32 = 1 << 8;

type Done = Box<dyn FnOnce(Ptr, Ptr)>;

unsafe extern "C" fn on_ready(source: Ptr, result: Ptr, done: Ptr) {
    // SAFETY: `ready` made it, and GIO calls this once.
    let done = unsafe { Box::from_raw(done.cast::<Done>()) };
    callback((), |_| done(source, result));
}

/// The data for `on_ready`.
fn ready(done: impl FnOnce(Ptr, Ptr) + 'static) -> Ptr {
    let done: Done = Box::new(done);
    Box::into_raw(Box::new(done)).cast()
}

/// Takes an error of GLib.
fn failed(what: &str, error: Ptr) -> Error {
    if error.is_null() {
        return Error::failed(what);
    }
    // SAFETY: a GError, whose message follows two numbers; it is ours.
    let why = unsafe {
        let why = text(error.cast::<u8>().add(8).cast::<Str>().read());
        (api().glib.g_error_free)(error);
        why
    };
    Error::failed(format!("{what}: {why}"))
}

/// A `SoupCookie` of ours.
struct Owned(Ptr);

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: ours, and freed once.
        unsafe { (api().soup.soup_cookie_free)(self.0) };
    }
}

fn read(c: &Owned) -> Cookie {
    let (soup, c) = (&api().soup, c.0);
    // SAFETY: the cookie is alive and owns its strings and its date.
    unsafe {
        let expires = (soup.soup_cookie_get_expires)(c);
        Cookie {
            name: text((soup.soup_cookie_get_name)(c)),
            value: text((soup.soup_cookie_get_value)(c)),
            domain: text((soup.soup_cookie_get_domain)(c)),
            path: text((soup.soup_cookie_get_path)(c)),
            expires: (!expires.is_null())
                .then(|| (api().glib.g_date_time_to_unix)(expires).saturating_mul(1000)),
            secure: (soup.soup_cookie_get_secure)(c) != 0,
            http_only: (soup.soup_cookie_get_http_only)(c) != 0,
            same_site: match (soup.soup_cookie_get_same_site_policy)(c) {
                0 => Some(SameSite::None),
                1 => Some(SameSite::Lax),
                2 => Some(SameSite::Strict),
                _ => None,
            },
        }
    }
}

fn write(host: &str, c: &Cookie) -> Owned {
    let soup = &api().soup;
    let or = |s: &str, other: &str| cstr(if s.is_empty() { other } else { s });
    let (name, value) = (cstr(&c.name), cstr(&c.value));
    let (domain, path) = (or(&c.domain, host), or(&c.path, "/"));
    // SAFETY: the strings and the date are copied.
    unsafe {
        let made = (soup.soup_cookie_new)(
            name.as_ptr(),
            value.as_ptr(),
            domain.as_ptr(),
            path.as_ptr(),
            -1,
        );
        (soup.soup_cookie_set_secure)(made, c_int::from(c.secure));
        (soup.soup_cookie_set_http_only)(made, c_int::from(c.http_only));
        if let Some(ms) = c.expires {
            let date = (api().glib.g_date_time_new_from_unix_utc)(ms.div_euclid(1000));
            if !date.is_null() {
                (soup.soup_cookie_set_expires)(made, date);
                (api().glib.g_date_time_unref)(date);
            }
        }
        if let Some(policy) = c.same_site {
            let policy = match policy {
                SameSite::None => 0,
                SameSite::Lax => 1,
                SameSite::Strict => 2,
            };
            (soup.soup_cookie_set_same_site_policy)(made, policy);
        }
        Owned(made)
    }
}

impl Gtk {
    fn data_manager(&self) -> Ptr {
        // SAFETY: the context is alive and owns it.
        unsafe { (api().webkit.webkit_web_context_get_website_data_manager)(self.context) }
    }

    /// The first use makes WebKit accept every cookie and keep them between
    /// runs, next to the other data of the app.
    fn cookie_manager(&self) -> Ptr {
        let w = &api().webkit;
        // SAFETY: as above; the path is copied.
        unsafe {
            let cookies = (w.webkit_website_data_manager_get_cookie_manager)(self.data_manager());
            if !self.cookies_kept.replace(true) {
                let dir = super::app_dir("XDG_DATA_HOME", ".local/share", &self.options.app_id);
                let file = cstr(&dir.join("cookies.sqlite").to_string_lossy());
                (w.webkit_cookie_manager_set_accept_policy)(cookies, ACCEPT_ALWAYS);
                (w.webkit_cookie_manager_set_persistent_storage)(cookies, file.as_ptr(), SQLITE);
            }
            cookies
        }
    }

    /// Reads the whole jar where WebKit can, since it finds cookies of one
    /// address by its scheme too.
    pub fn read_cookies(&self, url: &str, answer: Answer<Result<Vec<Cookie>>>) -> Result<()> {
        let (address, host) = cookie_site(url)?;
        let w = &api().webkit;
        let whole = w
            .webkit_cookie_manager_get_all_cookies
            .zip(w.webkit_cookie_manager_get_all_cookies_finish);
        let finish = whole.map_or(w.webkit_cookie_manager_get_cookies_finish, |(_, f)| f);
        let done = ready(move |manager, result| {
            let mut error = NULL;
            // SAFETY: the arguments of the callback; the list and its cookies
            // are ours.
            let all: Vec<Owned> = unsafe {
                let list = finish(manager, result, &raw mut error);
                let mut all = Vec::new();
                let mut next = list.cast::<super::ffi::List>();
                while let Some(item) = next.as_ref() {
                    all.push(Owned(item.data));
                    next = item.next;
                }
                (api().glib.g_list_free)(list);
                all
            };
            if !error.is_null() {
                return answer(Err(failed("reading the cookies", error)));
            }
            let all = all.iter().map(read);
            let sent = |c: &Cookie| whole.is_none() || is_sent_to(&c.domain, &host);
            answer(Ok(all.filter(sent).collect()));
        });
        let (jar, address) = (self.cookie_manager(), cstr(&address));
        // SAFETY: the callback is told once, and the address is copied.
        unsafe {
            match whole {
                Some((get, _)) => get(jar, NULL, Some(on_ready), done),
                None => (w.webkit_cookie_manager_get_cookies)(
                    jar,
                    address.as_ptr(),
                    NULL,
                    Some(on_ready),
                    done,
                ),
            }
        }
        Ok(())
    }

    pub fn write_cookie(
        &self,
        url: &str,
        cookie: &Cookie,
        answer: Answer<Result<()>>,
    ) -> Result<()> {
        let (_, host) = cookie_site(url)?;
        let made = write(&host, cookie);
        let raw = made.0;
        let done = ready(move |manager, result| {
            let mut error = NULL;
            let finish = api().webkit.webkit_cookie_manager_add_cookie_finish;
            // SAFETY: the arguments of the callback.
            let ok = unsafe { finish(manager, result, &raw mut error) } != 0;
            drop(made);
            answer(
                ok.then_some(())
                    .ok_or_else(|| failed("storing the cookie", error)),
            );
        });
        let add = api().webkit.webkit_cookie_manager_add_cookie;
        // SAFETY: the cookie lives until the callback.
        unsafe { add(self.cookie_manager(), raw, NULL, Some(on_ready), done) };
        Ok(())
    }

    /// The jar compares the value too, so the cookies are looked up first.
    pub fn remove_cookie(&self, url: &str, name: &str, answer: Answer<Result<()>>) -> Result<()> {
        let name = name.to_owned();
        let found: Answer<Result<Vec<Cookie>>> = Box::new(move |all| match all {
            Ok(all) => {
                let mut all = all;
                all.retain(|c| c.name == name);
                remove_all(all, answer);
            }
            Err(e) => answer(Err(e)),
        });
        self.read_cookies(url, found)
    }

    pub fn clear_data(&self, what: SiteData, answer: Answer<Result<()>>) -> Result<()> {
        let types = [
            (what.cookies, COOKIES),
            (what.cache, CACHE),
            (what.storage, STORAGE),
        ];
        let types = types.iter().filter(|(on, _)| *on).map(|(_, t)| t).sum();
        let done = ready(move |manager, result| {
            let mut error = NULL;
            let finish = api().webkit.webkit_website_data_manager_clear_finish;
            // SAFETY: the arguments of the callback.
            let ok = unsafe { finish(manager, result, &raw mut error) } != 0;
            answer(
                ok.then_some(())
                    .ok_or_else(|| failed("removing the site data", error)),
            );
        });
        let clear = api().webkit.webkit_website_data_manager_clear;
        // The jar has to know its file, or the cookies in it stay.
        self.cookie_manager();
        // SAFETY: the callback is told once. No time span means all of it.
        unsafe { clear(self.data_manager(), types, 0, NULL, Some(on_ready), done) };
        Ok(())
    }
}

fn remove_all(mut left: Vec<Cookie>, answer: Answer<Result<()>>) {
    let Some(cookie) = left.pop() else {
        return answer(Ok(()));
    };
    let made = write(&cookie.domain, &cookie);
    let raw = made.0;
    let done = ready(move |manager, result| {
        let mut error = NULL;
        let finish = api().webkit.webkit_cookie_manager_delete_cookie_finish;
        // SAFETY: the arguments of the callback.
        let ok = unsafe { finish(manager, result, &raw mut error) } != 0;
        drop(made);
        if ok {
            remove_all(left, answer);
        } else {
            answer(Err(failed("removing the cookie", error)));
        }
    });
    let delete = api().webkit.webkit_cookie_manager_delete_cookie;
    // SAFETY: the cookie lives until the callback.
    unsafe {
        delete(
            super::current().cookie_manager(),
            raw,
            NULL,
            Some(on_ready),
            done,
        )
    };
}
