//! Cookies of other sites, and what the engine keeps for the app.

use std::time::{SystemTime, UNIX_EPOCH};

use krate_native_platform::dialog::Answer;
use krate_native_platform::site::{Cookie, SameSite, SiteData};
use krate_native_platform::{Desktop, Error, ORIGIN, Result, ViewRef};
use tokio::sync::oneshot;

use crate::{Test, soon};

const SITE: &str = "https://api.example.com/v1?x=y";

impl Test {
    /// Starts something and waits for its answer.
    pub async fn asked<T: Send + 'static>(
        &self,
        what: &str,
        start: impl FnOnce(&dyn Desktop, Answer<Result<T>>) -> Result<()> + Send + 'static,
    ) -> Result<T> {
        let (tx, rx) = oneshot::channel();
        let answer: Answer<Result<T>> = Box::new(move |v| drop(tx.send(v)));
        self.app
            .call(move |d| start(d, answer))
            .await
            .expect("running")?;
        soon(what, async { rx.await.ok() }).await
    }

    async fn jar(&self, url: &'static str) -> Result<Vec<Cookie>> {
        let all = self.asked("the cookies", move |d, a| d.cookies(url, a));
        let mut all = all.await?;
        all.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(all)
    }

    async fn set(&self, url: &'static str, cookie: &Cookie) {
        let cookie = cookie.clone();
        let set = self.asked("a cookie", move |d, a| d.set_cookie(url, &cookie, a));
        set.await.expect("stored");
    }

    async fn clear(&self, what: SiteData) {
        let cleared = self.asked("no site data", move |d, a| d.clear_site_data(what, a));
        cleared.await.expect("cleared");
    }

    async fn stored(&mut self, view: ViewRef) -> serde_json::Value {
        let js = "fetch('/report', {method: 'POST', \
                  body: JSON.stringify(localStorage.getItem('kept'))})";
        self.eval(view, js).await;
        self.report(view).await
    }

    pub async fn cookies(&mut self) {
        let (window, view) = self.open("/blank").await;
        let only = |cookies, cache, storage| SiteData {
            cookies,
            cache,
            storage,
        };
        self.clear(only(true, false, false)).await;
        assert_eq!(self.jar(SITE).await, Ok(Vec::new()));

        // Whole seconds, less than the 400 days that Chromium and WebKit keep a
        // cookie at most.
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let soon = now.expect("after 1970").as_secs() + 300 * 24 * 60 * 60;
        let own = Cookie {
            name: "own".into(),
            value: "a=b c".into(),
            expires: Some(soon as i64 * 1000),
            secure: true,
            http_only: true,
            same_site: Some(SameSite::Strict),
            ..Cookie::default()
        };
        let shared = Cookie {
            name: "shared".into(),
            value: "1".into(),
            domain: ".example.com".into(),
            same_site: Some(SameSite::Lax),
            ..Cookie::default()
        };
        self.set(SITE, &own).await;
        self.set(SITE, &shared).await;
        let all = self.jar(SITE).await.expect("a list");
        let expected = Cookie {
            domain: "api.example.com".into(),
            path: "/".into(),
            ..own
        };
        assert_eq!(all.first(), Some(&expected));
        let names =
            |all: &[Cookie]| -> Vec<String> { all.iter().map(|c| c.name.clone()).collect() };
        assert_eq!(names(&all), ["own", "shared"]);
        assert_eq!((all[1].expires, all[1].secure), (None, false));
        let beside = self.jar("https://www.example.com").await.expect("a list");
        assert_eq!(
            names(&beside),
            ["shared"],
            "a cookie of one host stays there"
        );

        for name in ["own", "none"] {
            let gone = self.asked("no cookie", move |d, a| d.delete_cookie(SITE, name, a));
            gone.await.expect("removed");
        }
        assert_eq!(names(&self.jar(SITE).await.expect("a list")), ["shared"]);

        let app = self.jar(ORIGIN).await;
        if cfg!(windows) {
            self.set(ORIGIN, &shared_with_app()).await;
            let all = self.jar(ORIGIN).await.expect("a list");
            assert_eq!(names(&all), ["app"], "its address is one of https");
        } else {
            assert!(matches!(app, Err(Error::Unsupported(_))), "{app:?}");
        }

        self.eval(view, "localStorage.setItem('kept', 'yes')").await;
        self.clear(only(true, true, false)).await;
        assert_eq!(self.jar(SITE).await, Ok(Vec::new()));
        assert_eq!(self.stored(view).await, "yes", "only what was chosen goes");
        self.clear(only(false, false, true)).await;
        self.eval(view, "location.reload()").await;
        self.loaded(view, "/blank").await;
        assert_eq!(self.stored(view).await, serde_json::Value::Null);
        self.close(window).await;
    }
}

fn shared_with_app() -> Cookie {
    Cookie {
        name: "app".into(),
        value: "1".into(),
        ..Cookie::default()
    }
}
