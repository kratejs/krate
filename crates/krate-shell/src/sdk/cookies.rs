//! Cookies of sites the pages talk to, and what the engine keeps for the app.

use std::sync::Arc;
use std::time::Duration;

use krate_native_platform::dialog::Answer;
use krate_native_platform::site::{Cookie, SameSite, SiteData, host_of};
use krate_native_platform::{Desktop, ORIGIN, Result};
use krate_native_proto::HostError;
use krate_native_proto::error::HostResult;
use krate_native_proto::wire::Payload;
use serde::{Deserialize, Serialize};

use super::desk::{Desk, platform_error};
use super::{Args, encode, func};
use crate::registry::Registration;

/// How long the engine may take. WebView2 removes each kind of data by itself,
/// and the platform layer watches those.
const PATIENCE: Duration = Duration::from_secs(30);
const CLEARING: Duration = Duration::from_secs(if cfg!(windows) { 200 } else { 30 });

/// A cookie as pages see it.
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Wire {
    name: String,
    value: String,
    domain: String,
    path: String,
    /// Milliseconds since 1970, null for a session.
    expires: Option<i64>,
    secure: bool,
    http_only: bool,
    same_site: String,
}

fn same_site(id: &str, name: &str) -> HostResult<Option<SameSite>> {
    Ok(Some(match name {
        "" => return Ok(None),
        "none" => SameSite::None,
        "lax" => SameSite::Lax,
        "strict" => SameSite::Strict,
        _ => {
            return Err(HostError::bad_args(format!(
                "{id}: sameSite {name:?} must be none, lax or strict"
            )));
        }
    }))
}

impl From<Cookie> for Wire {
    fn from(c: Cookie) -> Self {
        Self {
            name: c.name,
            value: c.value,
            domain: c.domain,
            path: c.path,
            expires: c.expires,
            secure: c.secure,
            http_only: c.http_only,
            same_site: match c.same_site {
                None => "",
                Some(SameSite::None) => "none",
                Some(SameSite::Lax) => "lax",
                Some(SameSite::Strict) => "strict",
            }
            .into(),
        }
    }
}

/// The address a call is about; without one that is the app.
fn site(id: &str, args: &mut Args) -> HostResult<String> {
    let url: String = args.optional("url")?.unwrap_or_default();
    if url.is_empty() {
        return Ok(ORIGIN.into());
    }
    if host_of(&url).is_none() {
        return Err(HostError::bad_args(format!(
            "{id}: {url:?} is not a URL with a scheme and host"
        )));
    }
    Ok(url)
}

fn needs_name(id: &str) -> HostError {
    HostError::bad_args(format!("{id}: the cookie needs a name"))
}

impl Desk {
    async fn ask_engine<T: Send + 'static>(
        &self,
        what: &str,
        patience: Duration,
        f: impl FnOnce(&dyn Desktop, Answer<Result<T>>) -> Result<()> + Send + 'static,
    ) -> HostResult<T> {
        let answer = tokio::time::timeout(patience, self.ask(f)).await;
        let late = |_| HostError::internal(format!("{what} did not finish in time"));
        answer.map_err(late)??.map_err(platform_error)
    }

    async fn cookies(&self, url: String) -> HostResult<Vec<Cookie>> {
        let f = move |d: &dyn Desktop, answer: Answer<_>| d.cookies(&url, answer);
        self.ask_engine("listing cookies", PATIENCE, f).await
    }
}

pub fn area(desk: &Arc<Desk>) -> Vec<Registration> {
    macro_rules! on {
        ($id:literal, $f:expr) => {{
            let desk = desk.clone();
            func($id, move |_, args| $f(desk.clone(), args, $id))
        }};
    }
    vec![
        on!(
            "krate/cookies.list",
            async |desk: Arc<Desk>, mut args: Args, id: &'static str| {
                let url = site(id, &mut args)?;
                args.done()?;
                let all = desk.cookies(url).await?;
                encode(&all.into_iter().map(Wire::from).collect::<Vec<_>>())
            }
        ),
        on!(
            "krate/cookies.get",
            async |desk: Arc<Desk>, mut args: Args, id: &'static str| {
                let name: String = args.required("name")?;
                let url = site(id, &mut args)?;
                args.done()?;
                let all = desk.cookies(url).await?;
                encode(&all.into_iter().find(|c| c.name == name).map(Wire::from))
            }
        ),
        on!(
            "krate/cookies.set",
            async |desk: Arc<Desk>, mut args: Args, id: &'static str| {
                let c: Wire = args.required("cookie")?;
                let url = site(id, &mut args)?;
                args.done()?;
                if c.name.is_empty() {
                    return Err(needs_name(id));
                }
                let cookie = Cookie {
                    same_site: same_site(id, &c.same_site)?,
                    name: c.name,
                    value: c.value,
                    domain: c.domain,
                    path: c.path,
                    // Zero has always meant none.
                    expires: c.expires.filter(|ms| *ms != 0),
                    secure: c.secure,
                    http_only: c.http_only,
                };
                cookie
                    .validate()
                    .map_err(|e| HostError::bad_args(format!("{id}: {e}")))?;
                desk.ask_engine("setting a cookie", PATIENCE, move |d, answer| {
                    d.set_cookie(&url, &cookie, answer)
                })
                .await?;
                Ok(Payload::null())
            }
        ),
        on!(
            "krate/cookies.delete",
            async |desk: Arc<Desk>, mut args: Args, id: &'static str| {
                let name: String = args.required("name")?;
                let url = site(id, &mut args)?;
                args.done()?;
                if name.is_empty() {
                    return Err(needs_name(id));
                }
                desk.ask_engine("deleting a cookie", PATIENCE, move |d, answer| {
                    d.delete_cookie(&url, &name, answer)
                })
                .await?;
                Ok(Payload::null())
            }
        ),
        on!(
            "krate/cookies.clearSiteData",
            async |desk: Arc<Desk>, mut args: Args, _: &'static str| {
                let what: SiteData = args.optional("options")?.unwrap_or_default();
                args.done()?;
                desk.ask_engine("clearing site data", CLEARING, move |d, answer| {
                    d.clear_site_data(what.chosen(), answer)
                })
                .await?;
                Ok(Payload::null())
            }
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_see_what_they_set() {
        let cookie = Cookie {
            name: "a".into(),
            value: "b".into(),
            domain: "a.example".into(),
            path: "/".into(),
            expires: Some(1000),
            secure: true,
            http_only: false,
            same_site: Some(SameSite::Lax),
        };
        let json = serde_json::to_value(Wire::from(cookie)).expect("json");
        let expected = serde_json::json!({
            "name": "a", "value": "b", "domain": "a.example", "path": "/",
            "expires": 1000, "secure": true, "httpOnly": false, "sameSite": "lax",
        });
        assert_eq!(json, expected);
        let least: Wire = serde_json::from_str(r#"{"name":"a","expires":null}"#).expect("a cookie");
        assert_eq!(
            (&*least.name, least.expires, least.http_only),
            ("a", None, false)
        );
        assert_eq!(same_site("x", "").expect("none"), None);
        assert_eq!(
            same_site("x", "strict").expect("one"),
            Some(SameSite::Strict)
        );
        assert_eq!(
            same_site("x", "Lax").expect_err("no such one").code,
            "bad_args"
        );
    }
}
