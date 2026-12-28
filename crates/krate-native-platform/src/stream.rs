//! Responses that do not end, for WebView2.
//!
//! WebView2 reads the body of an intercepted response to its end before the
//! page sees any of it, so `/__krate/signals` would never arrive. [`SHIM`],
//! which runs in every page of the app, sends the endpoints that stream
//! through web messages instead: the page asks with an open message, and every
//! chunk comes back as a message that the script puts into the body of an
//! ordinary `Response`.
//!
//! The page owes a word for the chunks it has read, so a slow reader slows
//! the producer down: no more than [`WINDOW`] chunks are on their way.

use std::collections::HashMap;
use std::sync::Arc;

use bytes::Bytes;
use http::{HeaderName, HeaderValue, Method, header};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::Semaphore;
use tokio::task::AbortHandle;

use crate::{Handler, Request, ResponseFuture, ViewRef};

const MAX_OPEN: usize = 64;
const MAX_MESSAGE: usize = 64 << 10;
const MAX_PATH: usize = 8192;
/// The size of a chunk in one message.
const CHUNK: usize = 32 << 10;
/// Chunks sent before the page has read the first of them.
const WINDOW: usize = 8;
/// The greatest position of a drop that makes sense.
const MAX_POSITION: i32 = 1 << 20;

/// What a page says to its host.
#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "k", rename_all = "lowercase")]
pub(crate) enum Message {
    Open {
        id: u32,
        #[serde(rename = "p")]
        path: String,
        #[serde(rename = "h", default)]
        headers: Vec<(String, String)>,
    },
    Cancel {
        id: u32,
    },
    /// The page has read some chunks.
    More {
        id: u32,
        n: usize,
    },
    /// Files were dropped; they come along as objects.
    Drop {
        x: i32,
        y: i32,
    },
}

impl Message {
    /// A page may send anything, so what makes no sense is `None`.
    pub fn parse(text: &str) -> Option<Self> {
        if text.len() > MAX_MESSAGE {
            return None;
        }
        let message = serde_json::from_str(text).ok()?;
        let good = match &message {
            Self::Open { path, .. } => {
                path.starts_with('/')
                    && !path.starts_with("//")
                    && !path.contains(['\\', '\r', '\n'])
                    && path.len() < MAX_PATH
            }
            Self::Drop { x, y } => [x, y].iter().all(|n| (0..=MAX_POSITION).contains(*n)),
            Self::More { n, .. } => *n <= WINDOW,
            Self::Cancel { .. } => true,
        };
        good.then_some(message)
    }
}

struct Open {
    task: AbortHandle,
    window: Arc<Semaphore>,
}

/// The streams of one webview. Dropping it ends them.
#[derive(Default)]
pub(crate) struct Streams(HashMap<u32, Open>);

impl Drop for Streams {
    fn drop(&mut self) {
        for open in self.0.values() {
            open.task.abort();
        }
    }
}

impl Streams {
    /// Starts to answer an open message. `post` sends text to the page, in
    /// order, from any thread.
    pub fn open(
        &mut self,
        runtime: &tokio::runtime::Handle,
        handler: &Arc<dyn Handler>,
        view: ViewRef,
        (id, path, headers): (u32, &str, &[(String, String)]),
        post: impl Fn(String) + Send + 'static,
    ) {
        self.0.retain(|_, o| !o.task.is_finished());
        if self.0.len() >= MAX_OPEN || self.0.contains_key(&id) {
            post(error(id, "too many open streams"));
            return;
        }
        let mut request = Request::new(Method::GET, path);
        for (name, value) in headers {
            if let (Ok(n), Ok(v)) = (name.parse::<HeaderName>(), HeaderValue::from_str(value)) {
                request.headers.append(n, v);
            }
        }
        request.view = Some(view);
        let window = Arc::new(Semaphore::new(WINDOW));
        let answer = handler.clone().handle(request);
        let task = runtime.spawn(answer_page(id, answer, window.clone(), post));
        let task = task.abort_handle();
        self.0.insert(id, Open { task, window });
    }

    /// Aborting drops the body, which is how a producer learns of it.
    pub fn cancel(&mut self, id: u32) {
        if let Some(open) = self.0.remove(&id) {
            open.task.abort();
        }
    }

    pub fn more(&mut self, id: u32, n: usize) {
        if let Some(open) = self.0.get(&id) {
            // A page cannot make its window larger than it was.
            let used = WINDOW.saturating_sub(open.window.available_permits());
            open.window.add_permits(n.min(used));
        }
    }
}

fn error(id: u32, message: &str) -> String {
    json!({"k": "err", "id": id, "e": message}).to_string()
}

/// The way to the page. It hears of it when the handler panicked.
struct Page<P: Fn(String)> {
    id: u32,
    post: P,
}

impl<P: Fn(String)> Drop for Page<P> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            (self.post)(error(self.id, "internal error"));
        }
    }
}

async fn answer_page(
    id: u32,
    answer: ResponseFuture,
    window: Arc<Semaphore>,
    post: impl Fn(String) + Send + 'static,
) {
    let page = Page { id, post };
    let mut response = answer.await;
    let headers: Vec<(&str, &str)> = response
        .headers
        .iter()
        .filter(|(name, _)| !is_framing(name))
        .filter_map(|(name, value)| Some((name.as_str(), value.to_str().ok()?)))
        .collect();
    let status = response.status.as_u16();
    (page.post)(json!({"k": "head", "id": id, "s": status, "h": headers}).to_string());
    while let Some(mut chunk) = response.body.chunk().await {
        // An empty chunk only pushes earlier ones out of a buffer.
        while !chunk.is_empty() {
            let part: Bytes = chunk.split_to(chunk.len().min(CHUNK));
            let Ok(permit) = window.acquire().await else {
                return;
            };
            permit.forget();
            (page.post)(json!({"k": "data", "id": id, "d": base64(&part)}).to_string());
        }
    }
    (page.post)(json!({"k": "end", "id": id}).to_string());
}

/// Headers about the connection, which the webview makes itself.
pub(crate) fn is_framing(name: &HeaderName) -> bool {
    [
        header::CONTENT_LENGTH,
        header::TRANSFER_ENCODING,
        header::CONNECTION,
    ]
    .contains(name)
}

fn base64(data: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for group in data.chunks(3) {
        let byte = |i: usize| u32::from(group.get(i).copied().unwrap_or(0));
        let bits = byte(0) << 16 | byte(1) << 8 | byte(2);
        for i in 0..4 {
            if i <= group.len() {
                let digit = bits >> (18 - 6 * i) & 63;
                out.push(char::from(DIGITS[digit as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Runs in every document of the app origin. Requests that do not stream use
/// the webview's own `fetch`. It also hands the files of a drop to the host,
/// which can see their paths; the page still gets its own event.
pub(crate) const SHIM: &str = r#"(function(){
var wv=window.chrome&&window.chrome.webview;
if(!wv||window.top!==window||window.__krateStreams)return;
window.__krateStreams=1;
var fetch0=window.fetch.bind(window),open=Object.create(null),seq=0;
var ROUTE=/^\/__krate\/(stream\/|signals(\?|$)|hmr(\?|$))/;
function say(m){try{wv.postMessage(JSON.stringify(m))}catch(_){}}
function bytes(s){var b=atob(s),u=new Uint8Array(b.length);for(var i=0;i<b.length;i++)u[i]=b.charCodeAt(i);return u}
wv.addEventListener("message",function(e){
var m=e.data;if(typeof m!=="string")return;
try{m=JSON.parse(m)}catch(_){return}
var s=m&&open[m.id];if(s&&s[m.k])s[m.k](m);
});
addEventListener("pagehide",function(){for(var id in open)say({k:"cancel",id:Number(id)})});
window.fetch=function(input,init){
var req=input instanceof Request?input:null,url;
try{url=new URL(req?req.url:String(input),location.href)}catch(_){return fetch0(input,init)}
var method=String((init&&init.method)||(req&&req.method)||"GET").toUpperCase();
if(method!=="GET"||url.origin!==location.origin||!ROUTE.test(url.pathname+url.search))return fetch0(input,init);
var headers=[];
try{new Headers((init&&init.headers)||(req&&req.headers)||{}).forEach(function(v,k){headers.push([k,v])})}catch(_){}
var signal=(init&&init.signal)||(req&&req.signal)||null,id=++seq,ctl,owed=0,started=false;
return new Promise(function(resolve,reject){
function aborted(){return signal.reason||new DOMException("The operation was aborted.","AbortError")}
if(signal&&signal.aborted){reject(aborted());return}
function done(){delete open[id];if(signal)signal.removeEventListener("abort",onAbort)}
function fail(err){if(!open[id])return;done();if(started)ctl.error(err);else reject(err)}
function onAbort(){say({k:"cancel",id:id});fail(aborted())}
function ack(){if(owed>=4&&ctl.desiredSize>0&&open[id]){say({k:"more",id:id,n:owed});owed=0}}
var body=new ReadableStream({
start:function(c){ctl=c},
pull:ack,
cancel:function(){if(open[id]){say({k:"cancel",id:id});done()}}
},{highWaterMark:4});
open[id]={
head:function(m){
var none=m.s===204||m.s===205||m.s===304;
try{resolve(new Response(none?null:body,{status:m.s,headers:m.h}));started=true}catch(e){fail(e)}
},
data:function(m){ctl.enqueue(bytes(m.d));owed++;ack()},
end:function(){done();ctl.close()},
err:function(m){fail(new TypeError(m.e||"the stream failed"))}
};
if(signal)signal.addEventListener("abort",onAbort);
say({k:"open",id:id,p:url.pathname+url.search,h:headers});
});
};
addEventListener("drop",function(e){
var f=e.dataTransfer&&e.dataTransfer.files;
if(!f||!f.length||!wv.postMessageWithAdditionalObjects)return;
try{wv.postMessageWithAdditionalObjects(JSON.stringify({k:"drop",x:Math.max(0,Math.round(e.clientX)),y:Math.max(0,Math.round(e.clientY))}),Array.from(f))}catch(_){}
},true);
})();"#;

#[cfg(test)]
mod tests {
    use std::process::Command;
    use std::time::Duration;

    use http::StatusCode;
    use tokio::sync::mpsc;
    use tokio::time::timeout;

    use super::*;
    use crate::{Body, Response};

    #[test]
    fn pages_say_only_what_makes_sense() {
        let open = r#"{"k":"open","id":7,"p":"/__krate/signals?a","h":[["x-krate-window","w1"]]}"#;
        assert_eq!(
            Message::parse(open),
            Some(Message::Open {
                id: 7,
                path: "/__krate/signals?a".into(),
                headers: vec![("x-krate-window".into(), "w1".into())],
            })
        );
        assert_eq!(
            Message::parse(r#"{"k":"drop","x":1,"y":2}"#),
            Some(Message::Drop { x: 1, y: 2 })
        );
        for bad in [
            "",
            "{}",
            r#"{"k":"open","id":7,"p":"//evil"}"#,
            r#"{"k":"open","id":7,"p":"x"}"#,
            r#"{"k":"open","id":-7,"p":"/"}"#,
            r#"{"k":"open","id":7,"p":"/a\r\nb"}"#,
            r#"{"k":"more","id":7,"n":1000}"#,
            r#"{"k":"drop","x":-1,"y":2}"#,
            r#"{"k":"other","id":7}"#,
        ] {
            assert_eq!(Message::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn base64_is_what_atob_reads() {
        for (data, want) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(data.as_bytes()), want);
        }
        assert_eq!(base64(&[0xfb, 0xff]), "+/8=");
    }

    /// Streams numbers for as long as somebody reads them.
    struct Numbers(mpsc::UnboundedSender<&'static str>);

    impl Handler for Numbers {
        fn handle(self: Arc<Self>, r: Request) -> ResponseFuture {
            Box::pin(async move {
                assert_ne!(r.path(), "/panic", "asked for");
                assert_eq!(r.view, Some(ViewRef(3)));
                assert_eq!(r.header("x-a"), Some("b"));
                let (tx, rx) = mpsc::channel(1);
                tokio::spawn(async move {
                    for i in 0u32.. {
                        if tx.send(i.to_string().into()).await.is_err() {
                            break;
                        }
                    }
                    let _ = self.0.send("ended");
                });
                let mut out = Response::text(StatusCode::OK, "");
                out.body = Body::Stream(rx);
                out
            })
        }
    }

    #[tokio::test]
    async fn a_stream_waits_for_its_reader_and_ends_with_it() {
        let (tx, mut ended) = mpsc::unbounded_channel();
        let handler: Arc<dyn Handler> = Arc::new(Numbers(tx));
        let runtime = tokio::runtime::Handle::current();
        let (post, mut posted) = mpsc::unbounded_channel();
        let mut streams = Streams::default();
        let headers = [("x-a".to_owned(), "b".to_owned())];
        let open = |streams: &mut Streams, id: u32, path: &str| {
            let post = post.clone();
            let view = ViewRef(3);
            streams.open(&runtime, &handler, view, (id, path, &headers), move |m| {
                post.send(m).expect("the test listens");
            });
        };
        let soon = Duration::from_secs(120);
        let quiet = Duration::from_millis(80);
        open(&mut streams, 1, "/numbers");
        let head = timeout(soon, posted.recv()).await.expect("a head");
        assert!(head.expect("sent").contains(r#""s":200"#));
        for i in 0..WINDOW {
            let data = timeout(soon, posted.recv()).await.expect("data");
            assert!(
                data.expect("sent")
                    .contains(&base64(i.to_string().as_bytes()))
            );
        }
        assert!(timeout(quiet, posted.recv()).await.is_err(), "it waits");
        streams.more(1, 2);
        streams.more(1, 0);
        for _ in 0..2 {
            timeout(soon, posted.recv()).await.expect("two more");
        }
        assert!(timeout(quiet, posted.recv()).await.is_err(), "and again");
        streams.cancel(1);
        assert_eq!(timeout(soon, ended.recv()).await, Ok(Some("ended")));
        assert!(timeout(quiet, posted.recv()).await.is_err(), "no word more");

        open(&mut streams, 2, "/panic");
        let failed = timeout(soon, posted.recv()).await.expect("an error");
        assert!(failed.expect("sent").contains("internal error"));
        // The place of a stream that ended is free.
        for id in 10..10 + MAX_OPEN as u32 {
            open(&mut streams, id, "/numbers");
        }
        open(&mut streams, 1000, "/numbers");
        let refused = error(1000, "too many open streams");
        assert_eq!(posted.recv().await, Some(refused));
        let mut heads = 0;
        while heads < MAX_OPEN {
            let said = timeout(soon, posted.recv()).await.expect("every head");
            heads += usize::from(said.expect("sent").contains("head"));
        }
        drop(streams);
        for _ in 0..MAX_OPEN {
            assert_eq!(timeout(soon, ended.recv()).await, Ok(Some("ended")));
        }
    }

    /// Runs the script under Node, with a host that plays the other side.
    #[test]
    fn the_page_reads_a_stream() {
        let test = r#"
const said = [], heard = [];
const say = m => heard.forEach(f => f({data: JSON.stringify(m)}));
globalThis.window = globalThis;
window.top = window;
window.location = {href: "https://app.localhost/x", origin: "https://app.localhost"};
window.addEventListener = () => {};
window.fetch = async () => "own";
window.chrome = {webview: {
  addEventListener: (_, f) => heard.push(f),
  postMessage: m => said.push(JSON.parse(m)),
}};
SHIM
const same = (a, b) => { if (JSON.stringify(a) !== JSON.stringify(b)) throw Error(JSON.stringify(a) + " is not " + JSON.stringify(b)); };
const turn = () => new Promise(r => setTimeout(r, 5));
(async () => {
  same(await fetch("/other"), "own");
  same(await fetch("/__krate/signals", {method: "POST"}), "own");
  same(await fetch("https://example.com/__krate/signals"), "own");
  const wait = fetch("/__krate/stream/a?b=1", {headers: {"X-A": "b"}});
  same(said.shift(), {k: "open", id: 1, p: "/__krate/stream/a?b=1", h: [["x-a", "b"]]});
  say({k: "head", id: 1, s: 201, h: [["content-type", "text/x"]]});
  const r = await wait;
  same([r.status, r.headers.get("content-type")], [201, "text/x"]);
  for (let i = 0; i < 8; i++) say({k: "data", id: 1, d: btoa("" + i)});
  await turn();
  same(said, []);
  const rd = r.body.getReader();
  const read = async () => { const {done, value} = await rd.read(); return done ? null : Buffer.from(value).toString(); };
  for (let i = 0; i < 8; i++) { same(await read(), "" + i); await turn(); }
  same(said.reduce((n, m) => n + (m.k === "more" ? m.n : 100), 0), 8);
  said.length = 0;
  for (let i = 0; i < 3; i++) { say({k: "data", id: 1, d: btoa("x")}); same(await read(), "x"); }
  say({k: "end", id: 1});
  same(await read(), null);
  same(said, []);
  const ac = new AbortController(), second = fetch("/__krate/hmr", {signal: ac.signal});
  say({k: "head", id: 2, s: 200, h: []});
  const reading = (await second).body.getReader().read();
  ac.abort();
  same(await reading.catch(e => e.name), "AbortError");
  same(said.map(m => m.k), ["open", "cancel"]);
  same(await fetch("/__krate/signals", {signal: ac.signal}).catch(e => e.name), "AbortError");
  const third = fetch("/__krate/signals?a");
  say({k: "err", id: 4, e: "no"});
  same(await third.catch(e => e.message), "no");
  console.log("passed");
})().catch(e => { console.error(e); process.exit(1); });
"#;
        let script = test.replace("SHIM", SHIM);
        let Ok(run) = Command::new("node").args(["-e", &script]).output() else {
            println!("skipped: node is not installed");
            return;
        };
        let error = String::from_utf8_lossy(&run.stderr);
        assert_eq!(run.stdout, b"passed\n", "{error}");
    }
}
