//! Runs a JavaScript expression in a page and brings its value back, for the
//! dev control channel.
//!
//! The page posts what happens to `/__krate/dev/result`: first that it runs
//! the script (a page that is still loading does nothing, so the script is
//! sent again), then the value.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use bytes::Bytes;
use http::{Method, StatusCode};
use krate_native_platform::{Request, Response};
use serde::Deserialize;
use serde_json::value::RawValue;
use tokio::sync::mpsc;
use tokio::time::{Instant, interval_at, sleep_until, timeout_at};

const PATH: &str = "/__krate/dev/result";
pub const TIMEOUT: Duration = Duration::from_secs(45);
/// How long the page has to say that it runs the script.
const START_WAIT: Duration = Duration::from_secs(2);
/// How often a query checks that its page is still the one showing.
const PING_EVERY: Duration = Duration::from_millis(500);

/// Names the current document. It is set once per page load.
const DOCUMENT: &str = "(globalThis.__krateDoc??=Math.random().toString(36).slice(2)+Date.now())";

enum Message {
    Started(Bytes),
    Ping(Bytes),
    Gone,
    Answer(Bytes),
}

/// The queries that wait for their page.
#[derive(Default)]
pub struct Queries(Mutex<(u64, HashMap<u64, mpsc::UnboundedSender<Message>>)>);

/// Forgets a query when it ends, however it ends.
struct Waiting<'a>(&'a Queries, u64);

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.0.with(|(_, waiting)| waiting.remove(&self.1));
    }
}

impl Queries {
    fn with<T>(
        &self,
        f: impl FnOnce(&mut (u64, HashMap<u64, mpsc::UnboundedSender<Message>>)) -> T,
    ) -> T {
        f(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Takes what a page reports. `None` when the request is not a report.
    pub fn serve(&self, r: &Request) -> Option<Response> {
        if r.path() != PATH {
            return None;
        }
        let id = r.query_param("id").and_then(|v| v.parse::<u64>().ok());
        let (Some(id), true) = (id, r.method == Method::POST) else {
            return Some(Response::text(
                StatusCode::BAD_REQUEST,
                "bad query result\n",
            ));
        };
        let body = r.body.clone();
        let message = match r.query_param("phase").as_deref() {
            Some("start") => Message::Started(body),
            Some("ping") => Message::Ping(body),
            Some("gone") => Message::Gone,
            _ => Message::Answer(body),
        };
        self.with(|(_, waiting)| waiting.get(&id).map(|tx| tx.send(message)));
        Some(Response::new(StatusCode::NO_CONTENT))
    }

    /// Evaluates `expression` and returns its value as JSON; a promise is
    /// awaited. `eval` runs a script in the page or pages asked; the first
    /// answer wins. With `ping`, a page that goes away ends the query at once.
    pub async fn run<F, R>(&self, expression: &str, ping: bool, eval: F) -> Result<String, String>
    where
        F: Fn(String) -> R,
        R: Future<Output = Result<(), String>>,
    {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let id = self.with(|(next, waiting)| {
            *next += 1;
            waiting.insert(*next, tx);
            *next
        });
        let _waiting = Waiting(self, id);
        let deadline = Instant::now() + TIMEOUT;
        let document = loop {
            if Instant::now() >= deadline {
                return Err(format!(
                    "query: the page did not run the script within {}s",
                    TIMEOUT.as_secs()
                ));
            }
            eval(script(id, expression)).await?;
            let until = deadline.min(Instant::now() + START_WAIT);
            match timeout_at(until, rx.recv()).await {
                Ok(Some(Message::Started(document))) => break document,
                Ok(Some(Message::Answer(a))) => return answer(&a),
                _ => {}
            }
        };
        let mut pings = interval_at(Instant::now() + PING_EVERY, PING_EVERY);
        let mut gone = false;
        loop {
            // The answer may have arrived just before the page left.
            if gone && rx.is_empty() {
                return Err("query: the page unloaded before it answered".into());
            }
            let message = tokio::select! {
                m = rx.recv() => m,
                _ = pings.tick(), if ping => {
                    let _ = eval(ping_script(id)).await;
                    continue;
                }
                () = sleep_until(deadline) => {
                    return Err(format!("query: no answer from the page after {}s", TIMEOUT.as_secs()));
                }
            };
            match message {
                Some(Message::Answer(a)) => return answer(&a),
                Some(Message::Gone) | None => gone = true,
                // Another document answers: the page moved on.
                Some(Message::Ping(d)) => gone |= d != document,
                Some(Message::Started(_)) => {}
            }
        }
    }
}

/// The script is sent until the page reports the start. A slow report must
/// not make a second copy run, so a copy that finds its id already started on
/// this page does nothing.
fn script(id: u64, expression: &str) -> String {
    let url = format!("{PATH}?id={id}");
    format!(
        r#"(async()=>{{const q=(globalThis.__krateQ??=new Set());if(q.has({id}))return;q.add({id});try{{await fetch("{url}&phase=start",{{method:"POST",body:{DOCUMENT}}})}}catch(_){{q.delete({id});return}}const gone=()=>{{navigator.sendBeacon("{url}&phase=gone","1")}};addEventListener("pagehide",gone);let b;try{{const v=await ({expression});b=JSON.stringify({{ok:true,v:v===undefined?null:v}})}}catch(e){{b=JSON.stringify({{ok:false,error:e&&e.message!==undefined?String(e.name||"Error")+": "+e.message+(e.stack?"\n"+e.stack:""):String(e)}})}}try{{await fetch("{url}",{{method:"POST",body:b}})}}catch(_){{}}removeEventListener("pagehide",gone)}})()"#
    )
}

fn ping_script(id: u64) -> String {
    format!(
        r#"fetch("{PATH}?id={id}&phase=ping",{{method:"POST",body:{DOCUMENT}}}).catch(()=>{{}})"#
    )
}

fn answer(body: &[u8]) -> Result<String, String> {
    #[derive(Deserialize)]
    struct Answer<'a> {
        ok: bool,
        #[serde(borrow)]
        v: Option<&'a RawValue>,
        error: Option<String>,
    }
    let a: Answer =
        serde_json::from_slice(body).map_err(|e| format!("query: unreadable answer: {e}"))?;
    if a.ok {
        Ok(a.v.map_or("null", RawValue::get).to_owned())
    } else {
        Err(a.error.unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::ready;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// Plays the page: posts the given phases when a script arrives.
    fn page(q: &Queries, script: &str, reports: &[(&str, &'static str)]) {
        let id = script
            .split("id=")
            .nth(1)
            .and_then(|s| s.split(['&', '"']).next())
            .expect("an id");
        for (phase, body) in reports {
            let mut r = Request::new(Method::POST, &format!("{PATH}?id={id}&phase={phase}"));
            r.body = Bytes::from_static(body.as_bytes());
            assert_eq!(q.serve(&r).expect("a report").status, 204);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_script_is_sent_until_the_page_runs_it() {
        let q = Queries::default();
        let sent = AtomicU32::new(0);
        let got = q
            .run("1+1", true, |js| {
                assert!(js.contains("await (1+1)"));
                if sent.fetch_add(1, Ordering::SeqCst) == 2 {
                    page(
                        &q,
                        &js,
                        &[("start", "d1"), ("", r#"{"ok":true,"v":{"a":[1, 2]}}"#)],
                    );
                }
                ready(Ok(()))
            })
            .await;
        assert_eq!(got.as_deref(), Ok(r#"{"a":[1, 2]}"#));
        assert_eq!(sent.load(Ordering::SeqCst), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn page_errors_and_navigations_end_a_query() {
        let q = Queries::default();
        let failed = q.run("x", true, |js| {
            page(
                &q,
                &js,
                &[
                    ("start", "d1"),
                    ("", r#"{"ok":false,"error":"TypeError: no"}"#),
                ],
            );
            ready(Ok(()))
        });
        assert_eq!(failed.await, Err("TypeError: no".into()));

        let moved = q.run("x", true, |js| {
            let first = js.contains("phase=start");
            page(
                &q,
                &js,
                if first {
                    &[("start", "d1")]
                } else {
                    &[("ping", "d2")]
                },
            );
            ready(Ok(()))
        });
        let started = Instant::now();
        assert!(moved.await.expect_err("moved").contains("unloaded"));
        assert!(started.elapsed() < Duration::from_secs(1));

        let late = q.run("x", true, |js| {
            page(
                &q,
                &js,
                &[("start", "d1"), ("gone", "1"), ("", r#"{"ok":true,"v":1}"#)],
            );
            ready(Ok(()))
        });
        assert_eq!(
            late.await.as_deref(),
            Ok("1"),
            "an answer sent before leaving counts"
        );
        let silent = q.run("x", false, |_| ready(Ok(()))).await;
        assert!(
            silent
                .expect_err("silent")
                .contains("did not run the script within 45s")
        );
        assert!(q.with(|(_, w)| w.is_empty()), "nothing is left behind");
    }
}
