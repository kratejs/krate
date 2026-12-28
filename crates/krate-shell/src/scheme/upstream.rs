//! The pages of an app that is being developed, which a dev server builds when
//! they are asked for.

use std::net::SocketAddr;

use crate::devtools::hmr_frame;
use bytes::Bytes;
use http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::client::conn::http1;
use hyper_util::rt::TokioIo;
use krate_native_platform::{Body, Request, Response};
use tokio::net::TcpStream;
use tokio::sync::mpsc;

/// Webviews follow no redirect of an app's own scheme.
const REDIRECTS: usize = 5;

/// A dev server on this machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Upstream(SocketAddr);

/// What is about a connection, or about the origin of the page.
fn is_ours(name: &HeaderName) -> bool {
    let known = [
        header::HOST,
        header::ORIGIN,
        header::REFERER,
        header::CONNECTION,
        header::CONTENT_LENGTH,
        header::TRANSFER_ENCODING,
        header::UPGRADE,
        // The shell reads the pages, and webviews keep nothing of them.
        header::ACCEPT_ENCODING,
        header::IF_NONE_MATCH,
        header::IF_MODIFIED_SINCE,
    ];
    known.contains(name) || name.as_str() == super::WINDOW_HEADER
}

impl Upstream {
    /// Takes `http://127.0.0.1:<port>`. Only this machine builds pages for the
    /// app, because they may call its host code.
    pub fn parse(url: &str) -> Result<Self, String> {
        let address = url.strip_prefix("http://").unwrap_or(url);
        let address: Option<SocketAddr> = address.trim_end_matches('/').parse().ok();
        let local = address.filter(|a| a.ip().is_loopback() && a.port() != 0);
        local
            .map(Self)
            .ok_or_else(|| format!("--pages needs a loopback address with a port, got {url:?}"))
    }

    /// Asks the dev server for what the webview wants.
    pub async fn forward(&self, r: &Request) -> Response {
        let mut target = target(r);
        for _ in 0..REDIRECTS {
            match self.ask(r, &target).await {
                Ok(answer) => match next(&answer).filter(|_| r.method == Method::GET) {
                    Some(there) => target = there,
                    None => return response(answer),
                },
                Err(e) => {
                    let text = format!("the dev server does not answer: {e}\n");
                    return Response::text(StatusCode::BAD_GATEWAY, text);
                }
            }
        }
        Response::text(StatusCode::BAD_GATEWAY, "too many redirects\n")
    }

    /// The news of the dev server as frames, for the overlay of a page.
    pub async fn news(&self, r: &Request) -> Response {
        let query = if r.query.is_empty() { "" } else { "?" };
        let target = format!("/__krate/hotreload{query}{}", r.query);
        let answer = match self.ask(r, &target).await {
            Ok(answer) if answer.status() == StatusCode::OK => answer,
            // The overlay asks again.
            _ => return Response::text(StatusCode::BAD_GATEWAY, "no news\n"),
        };
        let mut events = response(answer).body;
        let (tx, rx) = mpsc::channel(4);
        tokio::spawn(async move {
            let Body::Stream(events) = &mut events else {
                return;
            };
            let mut text = Vec::new();
            loop {
                let chunk = tokio::select! {
                    chunk = events.recv() => chunk,
                    () = tx.closed() => return,
                };
                let Some(chunk) = chunk else { return };
                text.extend_from_slice(&chunk);
                while let Some(end) = text.windows(2).position(|w| w == b"\n\n") {
                    let event: Vec<u8> = text.drain(..end + 2).collect();
                    let frame = hmr_frame(message(&String::from_utf8_lossy(&event)));
                    if tx.send(frame).await.is_err() {
                        return;
                    }
                }
            }
        });
        let mut out = Response::full(StatusCode::OK, super::FRAMES, Bytes::new())
            .header(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        out.body = Body::Stream(rx);
        out
    }

    fn headers(&self, r: &Request) -> HeaderMap {
        let mut out = HeaderMap::new();
        for (name, value) in r.headers.iter().filter(|(n, _)| !is_ours(n)) {
            out.append(name, value.clone());
        }
        let own = |text: String| HeaderValue::from_str(&text).ok();
        let mut set = |name, text| own(text).map(|v| out.insert(name, v));
        set(header::HOST, self.0.to_string());
        if r.headers.contains_key(header::ORIGIN) {
            set(header::ORIGIN, format!("http://{}", self.0));
        }
        // The dev server learns from it which page a window shows.
        let from = r
            .header("referer")
            .and_then(|v| v.parse::<http::Uri>().ok());
        if let Some(path) = from.as_ref().and_then(|u| u.path_and_query()) {
            set(header::REFERER, format!("http://{}{path}", self.0));
        }
        out
    }

    async fn ask(&self, r: &Request, target: &str) -> Result<http::Response<Incoming>, String> {
        let text = |e: &dyn std::fmt::Display| e.to_string();
        let stream = TcpStream::connect(self.0).await.map_err(|e| text(&e))?;
        let io = TokioIo::new(stream);
        let (mut send, connection) = http1::handshake(io).await.map_err(|e| text(&e))?;
        tokio::spawn(connection);
        let mut request = http::Request::new(Full::new(r.body.clone()));
        *request.method_mut() = r.method.clone();
        *request.uri_mut() = target
            .parse()
            .map_err(|e: http::uri::InvalidUri| text(&e))?;
        *request.headers_mut() = self.headers(r);
        send.send_request(request).await.map_err(|e| text(&e))
    }
}

/// The message of an event: its data with its name as the `type`.
fn message(event: &str) -> String {
    let field = |name: &str| event.lines().find_map(|l| l.strip_prefix(name));
    let Some(name) = field("event: ") else {
        // A comment, which keeps the connection open.
        return r#"{"type":"ping"}"#.into();
    };
    let data = serde_json::from_str(field("data: ").unwrap_or_default());
    let mut data = match data {
        Ok(serde_json::Value::Object(data)) => data,
        _ => serde_json::Map::new(),
    };
    data.insert("type".into(), name.trim().into());
    serde_json::Value::Object(data).to_string()
}

/// The path and the query as they were in the URL, near enough: a character
/// that needs no escape may have lost one.
fn target(r: &Request) -> String {
    let mut out = String::new();
    for b in r.path().bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~!$&'()*+,;=:@".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    if !r.query.is_empty() {
        out.push('?');
        out.push_str(&r.query);
    }
    out
}

/// The path a redirect leads to on the same server.
fn next(answer: &http::Response<Incoming>) -> Option<String> {
    if !answer.status().is_redirection() {
        return None;
    }
    let there = answer.headers().get(header::LOCATION)?.to_str().ok()?;
    let there: http::Uri = there.parse().ok()?;
    let path = there.path_and_query()?.as_str();
    path.starts_with('/').then(|| path.to_owned())
}

/// Passes an answer on while it comes: the news of the dev server never end.
fn response(answer: http::Response<Incoming>) -> Response {
    let (head, mut body) = answer.into_parts();
    let (tx, rx) = mpsc::channel::<Bytes>(4);
    tokio::spawn(async move {
        loop {
            let frame = tokio::select! {
                frame = body.frame() => frame,
                // The window is gone, and the dev server should know.
                () = tx.closed() => return,
            };
            let Some(Ok(frame)) = frame else { return };
            if let Ok(data) = frame.into_data()
                && tx.send(data).await.is_err()
            {
                return;
            }
        }
    });
    let mut out = Response::new(head.status);
    out.headers = head.headers;
    for name in [header::CONNECTION, header::TRANSFER_ENCODING] {
        out.headers.remove(name);
    }
    out.body = Body::Stream(rx);
    out
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use krate_native_platform::{Handler, ResponseFuture};

    use super::*;

    /// Answers as the dev server does, and tells what it was asked.
    struct Pages;

    impl Handler for Pages {
        fn handle(self: Arc<Self>, r: Request) -> ResponseFuture {
            Box::pin(async move {
                let to = |path: &'static str| {
                    Response::new(StatusCode::PERMANENT_REDIRECT)
                        .header(header::LOCATION, HeaderValue::from_static(path))
                };
                match r.path() {
                    "/about" => to("/about/?a=1"),
                    "/round" => to("/round"),
                    "/news" => {
                        let (tx, rx) = mpsc::channel(1);
                        tokio::spawn(async move {
                            let _ = tx.send(Bytes::from_static(b"first")).await;
                            tx.closed().await;
                        });
                        let mut out = Response::full(StatusCode::OK, "text/event-stream", "");
                        out.body = Body::Stream(rx);
                        out
                    }
                    _ => {
                        let h = |n: &str| r.header(n).unwrap_or("-").to_owned();
                        let told = [
                            r.method.to_string(),
                            r.path().to_owned(),
                            r.query.clone(),
                            h("origin"),
                            h("referer"),
                            h("accept"),
                            h("accept-encoding"),
                            String::from_utf8_lossy(&r.body).into_owned(),
                        ];
                        Response::full(StatusCode::CREATED, "text/plain", told.join("|"))
                    }
                }
            })
        }
    }

    async fn pages() -> Upstream {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a port");
        let address = listener.local_addr().expect("an address");
        let listener = Arc::new(listener);
        let accept = move || {
            let listener = listener.clone();
            async move { listener.accept().await.map(|(stream, _)| stream) }
        };
        tokio::spawn(crate::http1::serve(
            accept,
            Arc::new(|_| None),
            Arc::new(Pages),
        ));
        Upstream::parse(&format!("http://{address}/")).expect("an address")
    }

    async fn text(r: Response) -> String {
        String::from_utf8(r.body.collect().await.to_vec()).expect("text")
    }

    #[tokio::test]
    async fn requests_reach_the_dev_server_as_its_own() {
        let up = pages().await;
        let mut r = Request::new(Method::POST, "/caf%C3%A9%20%231?x=%2F&y");
        for (name, value) in [
            ("origin", "krate://app"),
            ("referer", "krate://app/tasks/1?q"),
            ("accept", "text/html"),
            ("accept-encoding", "gzip"),
        ] {
            let name = HeaderName::from_static(name);
            r.headers.insert(name, HeaderValue::from_static(value));
        }
        r.body = Bytes::from_static(b"sent");
        let answer = up.forward(&r).await;
        assert_eq!(answer.status, StatusCode::CREATED);
        assert_eq!(answer.content_type(), "text/plain");
        let own = format!("http://{}", up.0);
        assert_eq!(
            text(answer).await,
            format!("POST|/caf\u{e9} #1|x=%2F&y|{own}|{own}/tasks/1?q|text/html|-|sent")
        );
    }

    #[tokio::test]
    async fn redirects_are_followed_and_news_come_as_they_happen() {
        let up = pages().await;
        let get = |path: &str| Request::new(Method::GET, path);
        let about = text(up.forward(&get("/about")).await).await;
        assert!(about.starts_with("GET|/about/|a=1|"), "{about}");
        let round = up.forward(&get("/round")).await;
        assert_eq!(round.status, StatusCode::BAD_GATEWAY);
        let news = up.forward(&get("/news")).await;
        let Body::Stream(mut rx) = news.body else {
            panic!("a stream");
        };
        let first = tokio::time::timeout(Duration::from_secs(120), rx.recv()).await;
        assert_eq!(first.expect("in time").as_deref(), Some(&b"first"[..]));
    }

    #[test]
    fn events_become_messages() {
        let reload = "id: 7\nevent: reload\ndata: {\"cssOnly\":true}\n\n";
        assert_eq!(message(reload), r#"{"cssOnly":true,"type":"reload"}"#);
        assert_eq!(message(": ping\n\n"), r#"{"type":"ping"}"#);
        assert_eq!(
            message("event: connected\ndata:\n\n"),
            r#"{"type":"connected"}"#
        );
    }

    #[tokio::test]
    async fn a_server_that_is_gone_is_told() {
        // The port is taken, so that nobody else answers there, and closed.
        let socket = tokio::net::TcpSocket::new_v4().expect("a socket");
        socket
            .bind("127.0.0.1:0".parse().expect("an address"))
            .expect("a port");
        let gone = Upstream(socket.local_addr().expect("an address"));
        let r = gone.forward(&Request::new(Method::GET, "/")).await;
        assert_eq!(r.status, StatusCode::BAD_GATEWAY);
        assert!(text(r).await.contains("does not answer"));
    }
}
