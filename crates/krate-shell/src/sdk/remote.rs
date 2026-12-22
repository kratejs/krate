//! Pages of the web in windows and views of the app.
//!
//! Such a view holds an id without any permission from before it exists, and
//! the shell answers none of its requests. The engine keeps it away from the
//! app as well: see `krate_native_platform::remote`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use krate_native_platform::dialog::Answer;
use krate_native_platform::remote::{
    BadCertificate, Capabilities, Credentials, Judge, LoginRequest, Partition, Policy, Proxy,
    Remote, RemoteEvent, RemoteOptions, Rule, Rules, Verdict,
};
use krate_native_platform::site::SiteData;
use krate_native_platform::{
    Desktop, Error, Event, ViewEventKind, ViewOptions, ViewRef, WindowOptions,
};
use krate_native_proto::HostError;
use krate_native_proto::error::HostResult;
use krate_native_proto::wire::Payload;
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

use super::desk::Desk;
use super::topic::Topic;
use super::window::{Place, own_id};
use super::{Args, encode, func};
use crate::registry::{Ctx, Registration};

/// How long the app may think about a certificate or a login.
const PATIENCE: Duration = Duration::from_secs(60);
/// How long the engine may take to compile rules or to remove data.
const ENGINE: Duration = Duration::from_secs(30);

/// A page may open a few links in the browser at once, and then one in two
/// seconds, so that it cannot flood the user.
const BURST: f64 = 3.0;
const EACH: f64 = 2.0;

#[derive(Default)]
struct Limiter(HashMap<ViewRef, (f64, Instant)>);

impl Limiter {
    fn allows(&mut self, view: ViewRef, now: Instant) -> bool {
        let filled = |(left, at): (f64, Instant)| left + (now - at).as_secs_f64() / EACH;
        // One that is full again is as good as unknown.
        self.0.retain(|_, bucket| filled(*bucket) < BURST);
        let left = self.0.get(&view).map_or(BURST, |b| filled(*b));
        let allowed = left >= 1.0;
        let left = if allowed { left - 1.0 } else { left };
        self.0.insert(view, (left, now));
        allowed
    }
}

/// A question the app has not answered.
enum Waiting {
    Certificate(oneshot::Sender<bool>),
    Login(oneshot::Sender<Option<Credentials>>),
}

pub struct RemoteArea {
    desk: Arc<Desk>,
    events: Arc<Topic>,
    messages: Arc<Topic>,
    requests: Arc<Topic>,
    certificates: Arc<Topic>,
    logins: Arc<Topic>,
    limiter: Mutex<Limiter>,
    waiting: Mutex<HashMap<u64, Waiting>>,
    last: AtomicU64,
    /// Opens an address in the program the user has for it.
    browse: Box<dyn Fn(String) + Send + Sync>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Serialize)]
struct CertificateQuestion<'a> {
    id: u64,
    view: &'a str,
    url: &'a str,
    host: &'a str,
    errors: &'a [&'static str],
}

#[derive(Serialize)]
struct LoginQuestion<'a> {
    id: u64,
    view: &'a str,
    host: &'a str,
    realm: &'a str,
    scheme: &'a str,
    proxy: bool,
    retry: bool,
}

impl RemoteArea {
    pub fn new(desk: &Arc<Desk>) -> Arc<Self> {
        Self::with(
            desk,
            Box::new(|url| {
                // Starting a program takes a moment the main thread has not.
                std::thread::spawn(move || {
                    if let Err(e) = super::os::open_external(&url) {
                        eprintln!("krate: a link was not opened: {}", e.message);
                    }
                });
            }),
        )
    }

    fn with(desk: &Arc<Desk>, browse: Box<dyn Fn(String) + Send + Sync>) -> Arc<Self> {
        Arc::new(Self {
            desk: desk.clone(),
            events: Topic::new(),
            messages: Topic::new(),
            requests: Topic::new(),
            certificates: Topic::new(),
            logins: Topic::new(),
            limiter: Mutex::default(),
            waiting: Mutex::default(),
            last: AtomicU64::new(0),
            browse,
        })
    }

    /// Takes the platform's events, on the main thread.
    pub fn told(&self, view: ViewRef, event: &RemoteEvent) {
        #[derive(Serialize)]
        struct Message<'a> {
            view: &'a str,
            origin: &'a str,
            data: &'a serde_json::Value,
        }
        #[derive(Serialize)]
        struct Request<'a> {
            view: &'a str,
            url: &'a str,
            method: &'a str,
            action: &'a str,
        }
        #[derive(Serialize)]
        struct Page<'a> {
            view: &'a str,
            kind: &'a str,
            url: &'a str,
            verdict: Verdict,
        }
        let Some(id) = self.desk.windows.id_of(view) else {
            return;
        };
        let page = |kind, url, verdict| {
            self.events.publish(&Page {
                view: &id,
                kind,
                url,
                verdict,
            });
        };
        match event {
            RemoteEvent::Message { origin, data } => self.messages.publish(&Message {
                view: &id,
                origin,
                data,
            }),
            RemoteEvent::Request {
                url,
                method,
                action,
            } => {
                // There are many of these, and seldom somebody who listens.
                if self.requests.listeners() > 0 {
                    self.requests.publish(&Request {
                        view: &id,
                        url,
                        method,
                        action,
                    });
                }
            }
            RemoteEvent::Loaded { url } => page("loaded", url, Verdict::Allow),
            RemoteEvent::Blocked { url, verdict } => {
                page("navBlocked", url, *verdict);
                if *verdict == Verdict::External && lock(&self.limiter).allows(view, Instant::now())
                {
                    (self.browse)(url.clone());
                }
            }
        }
    }

    /// Asks the app, if somebody listens, and forgets the question when it
    /// takes too long.
    async fn asked<T: Default>(
        &self,
        topic: &Topic,
        waiting: fn(oneshot::Sender<T>) -> Waiting,
        ask: impl FnOnce(u64),
    ) -> T {
        if topic.listeners() == 0 {
            return T::default();
        }
        let id = self.last.fetch_add(1, Ordering::Relaxed) + 1;
        let (tx, answer) = oneshot::channel();
        lock(&self.waiting).insert(id, waiting(tx));
        ask(id);
        let answer = tokio::time::timeout(PATIENCE, answer).await;
        lock(&self.waiting).remove(&id);
        answer.ok().and_then(Result::ok).unwrap_or_default()
    }

    /// What the platform asks about certificates and logins.
    pub fn judge(self: &Arc<Self>) -> Judge {
        let (certificates, logins) = (self.clone(), self.clone());
        Judge {
            certificate: Arc::new(move |c: BadCertificate| {
                let area = certificates.clone();
                Box::pin(async move {
                    let view = area.desk.windows.id_of(c.view).unwrap_or_default();
                    let ask = |id| {
                        area.certificates.publish(&CertificateQuestion {
                            id,
                            view: &view,
                            url: &c.url,
                            host: &c.host,
                            errors: &c.errors,
                        });
                    };
                    let topic = &area.certificates;
                    area.asked(topic, Waiting::Certificate, ask).await
                })
            }),
            login: Arc::new(move |l: LoginRequest| {
                let area = logins.clone();
                Box::pin(async move {
                    let view = area.desk.windows.id_of(l.view).unwrap_or_default();
                    let ask = |id| {
                        area.logins.publish(&LoginQuestion {
                            id,
                            view: &view,
                            host: &l.host,
                            realm: &l.realm,
                            scheme: &l.scheme,
                            proxy: l.proxy,
                            retry: l.retry,
                        });
                    };
                    area.asked(&area.logins, Waiting::Login, ask).await
                })
            }),
        }
    }

    /// Takes a question back, if it is one of this kind.
    fn answered<T>(&self, id: u64, take: fn(Waiting) -> Result<T, Waiting>) -> HostResult<T> {
        let mut waiting = lock(&self.waiting);
        let found = waiting.remove(&id).map(take);
        match found {
            Some(Ok(sender)) => Ok(sender),
            other => {
                if let Some(Err(another)) = other {
                    waiting.insert(id, another);
                }
                Err(HostError::not_found(format!(
                    "no question {id} is open (it was answered, or the time is over)"
                )))
            }
        }
    }

    fn view(&self, id: &str) -> HostResult<ViewRef> {
        let view = self.desk.windows.find(id).filter(|v| v.remote);
        view.map(|v| v.view)
            .ok_or_else(|| HostError::not_found(format!("no remote view {id:?}")))
    }

    async fn on_web<T: Send + 'static>(
        &self,
        f: impl FnOnce(&dyn Remote) -> Result<T, Error> + Send + 'static,
    ) -> HostResult<T> {
        self.desk.on_main(move |d| f(web(d)?)).await
    }
}

fn web(desktop: &dyn Desktop) -> Result<&dyn Remote, Error> {
    let missing = || Error::Unsupported("a page of the web in a view".into());
    desktop.remote().ok_or_else(missing)
}

fn bad(id: &str, why: impl std::fmt::Display) -> HostError {
    HostError::bad_args(format!("{id}: {why}"))
}

/// What the platform finds wrong with settings is the caller's.
fn blame(id: &'static str) -> impl Fn(HostError) -> HostError {
    move |e| {
        if e.code == "internal" {
            bad(id, e.message)
        } else {
            e
        }
    }
}

fn partition(id: &str, args: &mut Args) -> HostResult<Partition> {
    let name: String = args.required("partition")?;
    Partition::parse(&name).map_err(|e| bad(id, e))
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct WebWindow {
    #[serde(flatten)]
    web: RemoteOptions,
    id: String,
    title: String,
    width: i32,
    height: i32,
    fixed: bool,
}

async fn open(area: Arc<RemoteArea>, ctx: Ctx, mut args: Args) -> HostResult<Payload> {
    const ID: &str = "krate/remote.open";
    let o: WebWindow = args.required("options")?;
    args.done()?;
    let policy = Policy::new(&o.web).map_err(|e| bad(ID, e))?;
    let desk = &area.desk;
    // It has no permission from here on, before the view exists.
    let claim = own_id(desk, ID, &o.id, "w")?.for_web(&ctx.window)?;
    let id = claim.id().clone();
    let size = |n: i32, default: i32| if n > 0 { n } else { default };
    let options = WindowOptions {
        title: o.title,
        width: size(o.width, 1024),
        height: size(o.height, 768),
        resizable: !o.fixed,
        remote: Some(policy),
        ..WindowOptions::default()
    };
    desk.on_main(move |desktop| {
        web(desktop)?;
        let (window, view) = desktop.open_window(options)?;
        claim.open_window(window, view);
        Ok(())
    })
    .await?;
    encode(&*id)
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct WebView {
    #[serde(flatten)]
    web: RemoteOptions,
    #[serde(flatten)]
    place: Place,
}

async fn add_view(area: Arc<RemoteArea>, ctx: Ctx, mut args: Args) -> HostResult<Payload> {
    const ID: &str = "krate/remote.addView";
    let window: String = args.required("window")?;
    let o: WebView = args.required("options")?;
    args.done()?;
    let policy = Policy::new(&o.web).map_err(|e| bad(ID, e))?;
    let desk = &area.desk;
    let window = desk.window(&window)?;
    let (beside, at) = o.place.find(desk, ID, &window)?;
    let claim = own_id(desk, ID, &o.place.id, "v")?.for_web(&ctx.window)?;
    let id = claim.id().clone();
    let options = ViewOptions {
        path: String::new(),
        beside,
        at,
        remote: Some(policy),
    };
    let added = desk.clone();
    desk.on_main(move |desktop| {
        web(desktop)?;
        let view = desktop.add_view(window.on, options)?;
        claim.open_view(window.window, window.on, view);
        added.event(&Event::View {
            view,
            kind: ViewEventKind::Added,
            path: desktop.view_path(view)?,
        });
        Ok(())
    })
    .await?;
    encode(&*id)
}

async fn capabilities(area: Arc<RemoteArea>, _: Ctx, args: Args) -> HostResult<Payload> {
    args.done()?;
    let able: Capabilities = area.on_web(|w| Ok(w.capabilities())).await?;
    encode(&able)
}

async fn navigate(area: Arc<RemoteArea>, _: Ctx, mut args: Args) -> HostResult<Payload> {
    let view: String = args.required("view")?;
    let url: String = args.required("url")?;
    args.done()?;
    let view = area.view(&view)?;
    area.desk.on_main(move |d| d.navigate(view, &url)).await?;
    Ok(Payload::null())
}

async fn post(area: Arc<RemoteArea>, _: Ctx, mut args: Args) -> HostResult<Payload> {
    const ID: &str = "krate/remote.post";
    let view: String = args.required("view")?;
    let to: String = args.required("targetOrigin")?;
    let message = args.value("message")?;
    args.done()?;
    if to.is_empty() {
        return Err(bad(ID, "name the origin of the page (or \"*\")"));
    }
    let message = Payload::from_value(&message).map_err(|e| bad(ID, e))?;
    if !message.blobs().is_empty() {
        return Err(bad(ID, "a message is JSON, without binary data"));
    }
    let view = area.view(&view)?;
    let posted = area.on_web(move |w| w.post(view, &to, message.json()));
    posted.await.map_err(blame(ID))?;
    Ok(Payload::null())
}

/// Asks for something the engine takes its time for.
async fn wait(
    area: &RemoteArea,
    what: &str,
    f: impl FnOnce(&dyn Remote, Answer<Result<(), Error>>) -> Result<(), Error> + Send + 'static,
) -> HostResult<()> {
    area.desk
        .ask_engine(what, ENGINE, move |d, answer| f(web(d)?, answer))
        .await
}

async fn set_rules(area: Arc<RemoteArea>, _: Ctx, mut args: Args) -> HostResult<Payload> {
    const ID: &str = "krate/remote.setRules";
    let partition = partition(ID, &mut args)?;
    let rules: Vec<Rule> = args.required("rules")?;
    args.done()?;
    let rules = Rules::new(&rules).map_err(|e| bad(ID, e))?;
    let set = wait(&area, "compiling the rules", move |w, answer| {
        w.set_rules(&partition, rules, answer)
    });
    set.await.map_err(blame(ID))?;
    Ok(Payload::null())
}

async fn set_user_agent(area: Arc<RemoteArea>, _: Ctx, mut args: Args) -> HostResult<Payload> {
    const ID: &str = "krate/remote.setUserAgent";
    let partition = partition(ID, &mut args)?;
    let agent: String = args.required("userAgent")?;
    args.done()?;
    if agent.contains(char::is_control) {
        return Err(bad(ID, "the user agent cannot contain line breaks"));
    }
    area.on_web(move |w| w.set_user_agent(&partition, &agent))
        .await?;
    Ok(Payload::null())
}

async fn set_proxy(area: Arc<RemoteArea>, _: Ctx, mut args: Args) -> HostResult<Payload> {
    const ID: &str = "krate/remote.setProxy";
    let partition = partition(ID, &mut args)?;
    let proxy: Proxy = args.required("proxy")?;
    args.done()?;
    proxy.check().map_err(|e| bad(ID, e))?;
    let set = area.on_web(move |w| w.set_proxy(&partition, proxy));
    set.await.map_err(blame(ID))?;
    Ok(Payload::null())
}

async fn set_certificate(area: Arc<RemoteArea>, _: Ctx, mut args: Args) -> HostResult<Payload> {
    const ID: &str = "krate/remote.setClientCertificate";
    let partition = partition(ID, &mut args)?;
    let host: String = args.required("host")?;
    let certificate: PathBuf = args.required("certFile")?;
    let key: PathBuf = args.required("keyFile")?;
    args.done()?;
    if host.is_empty() || host.contains(['/', ' ']) {
        return Err(bad(ID, format_args!("{host:?} is not the name of a host")));
    }
    let set = area.on_web(move |w| w.set_client_certificate(&partition, &host, &certificate, &key));
    set.await.map_err(blame(ID))?;
    Ok(Payload::null())
}

async fn clear_data(area: Arc<RemoteArea>, _: Ctx, mut args: Args) -> HostResult<Payload> {
    const ID: &str = "krate/remote.clearData";
    let partition = partition(ID, &mut args)?;
    let what: Option<SiteData> = args.optional("options")?;
    args.done()?;
    let what = what.unwrap_or_default().chosen();
    wait(&area, "removing the data", move |w, answer| {
        w.clear_partition(&partition, what, answer)
    })
    .await?;
    Ok(Payload::null())
}

async fn answer_certificate(area: Arc<RemoteArea>, _: Ctx, mut args: Args) -> HostResult<Payload> {
    let id: u64 = args.required("id")?;
    let allow: bool = args.required("allow")?;
    args.done()?;
    let answer = area.answered(id, |w| match w {
        Waiting::Certificate(tx) => Ok(tx),
        other => Err(other),
    })?;
    // The time may be over just now.
    let _ = answer.send(allow);
    Ok(Payload::null())
}

async fn answer_login(area: Arc<RemoteArea>, _: Ctx, mut args: Args) -> HostResult<Payload> {
    let id: u64 = args.required("id")?;
    let user: String = args.required("user")?;
    let password: String = args.required("password")?;
    let ok: bool = args.required("ok")?;
    args.done()?;
    let answer = area.answered(id, |w| match w {
        Waiting::Login(tx) => Ok(tx),
        other => Err(other),
    })?;
    let _ = answer.send(ok.then_some(Credentials { user, password }));
    Ok(Payload::null())
}

pub fn area(area: &Arc<RemoteArea>) -> Vec<Registration> {
    macro_rules! on {
        ($id:literal, $f:expr) => {{
            let area = area.clone();
            func($id, move |ctx, args| $f(area.clone(), ctx, args))
        }};
    }
    vec![
        area.events.stream("krate/remote.events"),
        area.messages.stream("krate/remote.messages"),
        area.requests.stream("krate/remote.requests"),
        area.certificates.stream("krate/remote.certificates"),
        area.logins.stream("krate/remote.auth"),
        on!("krate/remote.open", open),
        on!("krate/remote.addView", add_view),
        on!("krate/remote.navigate", navigate),
        on!("krate/remote.post", post),
        on!("krate/remote.capabilities", capabilities),
        on!("krate/remote.setRules", set_rules),
        on!("krate/remote.setUserAgent", set_user_agent),
        on!("krate/remote.setProxy", set_proxy),
        on!("krate/remote.setClientCertificate", set_certificate),
        on!("krate/remote.clearData", clear_data),
        on!("krate/remote.answerCertificate", answer_certificate),
        on!("krate/remote.answerAuth", answer_login),
    ]
}

#[cfg(test)]
mod tests {
    use super::super::testing::{call, desk};
    use super::*;
    use crate::registry::{Emitter, Export};
    use krate_native_platform::WindowRef;
    use krate_native_proto::wire::Frame;
    use tokio::sync::mpsc;

    struct Rig {
        _dir: tempfile::TempDir,
        area: Arc<RemoteArea>,
        opened: Arc<Mutex<Vec<String>>>,
    }

    /// An area with a view "web" of the web.
    fn rig() -> Rig {
        let dir = tempfile::tempdir().expect("temp dir");
        let desk = desk(dir.path());
        let opened: Arc<Mutex<Vec<String>>> = Arc::default();
        let log = opened.clone();
        let area = RemoteArea::with(&desk, Box::new(move |url| lock(&log).push(url)));
        let claim = desk.windows.claim("web").expect("free");
        let claim = claim.for_web("main").expect("no permissions");
        claim.open_window(WindowRef(1), ViewRef(1));
        Rig {
            _dir: dir,
            area,
            opened,
        }
    }

    fn listen(topic: &Arc<Topic>, id: &'static str) -> mpsc::Receiver<Payload> {
        let Export::Stream(f) = topic.stream(id).export else {
            unreachable!("a stream")
        };
        let (out, values) = Emitter::channel();
        tokio::spawn(f(Ctx::default(), Payload::no_args(), out));
        values
    }

    async fn next(values: &mut mpsc::Receiver<Payload>) -> String {
        values.recv().await.expect("open").json().to_owned()
    }

    #[test]
    fn a_page_cannot_flood_the_browser() {
        let mut limiter = Limiter::default();
        let (page, other) = (ViewRef(1), ViewRef(2));
        let start = Instant::now();
        let at = |seconds: f64| start + Duration::from_secs_f64(seconds);
        let first: Vec<_> = (0..5).map(|_| limiter.allows(page, at(0.0))).collect();
        assert_eq!(first, [true, true, true, false, false]);
        assert!(limiter.allows(other, at(0.0)), "each view has its own");
        assert!(!limiter.allows(page, at(1.0)));
        assert!(limiter.allows(page, at(2.1)));
        assert!(!limiter.allows(page, at(2.2)));
        assert!(limiter.allows(other, at(100.0)));
        assert_eq!(limiter.0.len(), 1, "a view that is quiet is forgotten");
    }

    #[tokio::test]
    async fn events_name_the_view() {
        let rig = rig();
        let area = &rig.area;
        let mut events = listen(&area.events, "krate/remote.events");
        let mut messages = listen(&area.messages, "krate/remote.messages");
        let blocked = |url: &str, verdict| RemoteEvent::Blocked {
            url: url.into(),
            verdict,
        };
        area.told(ViewRef(9), &blocked("https://x.test/", Verdict::External));
        area.told(ViewRef(1), &blocked("krate://app/", Verdict::Block));
        area.told(ViewRef(1), &blocked("https://b.test/", Verdict::External));
        assert_eq!(
            next(&mut events).await,
            r#"{"view":"web","kind":"navBlocked","url":"krate://app/","verdict":"block"}"#
        );
        assert!(next(&mut events).await.contains(r#""verdict":"external""#));
        assert_eq!(*lock(&rig.opened), ["https://b.test/"]);

        // What looks like a value of the wire format is plain data.
        let data = serde_json::json!({ "$b": 7 });
        let origin = "https://a.test".into();
        area.told(ViewRef(1), &RemoteEvent::Message { origin, data });
        let message = next(&mut messages).await;
        let message = Frame::from_json(message).payload().to_value();
        let message = message.expect("a page can read it");
        let data = message.get("data").and_then(|d| d.get("$b"));
        assert_eq!(data, Some(&krate_native_proto::wire::Value::Int(7)));
    }

    #[tokio::test(start_paused = true)]
    async fn certificates_and_logins_wait_for_the_app() {
        let rig = rig();
        let ids = area(&rig.area);
        let judge = rig.area.judge();
        let certificate = || BadCertificate {
            view: ViewRef(1),
            url: "https://a.test/".into(),
            host: "a.test".into(),
            errors: vec!["expired"],
        };
        let login = || LoginRequest {
            view: ViewRef(1),
            host: "a.test:443".into(),
            realm: "r".into(),
            scheme: "basic".into(),
            proxy: false,
            retry: false,
        };
        // Without a listener nobody can say yes.
        assert!(!(judge.certificate)(certificate()).await);
        assert!((judge.login)(login()).await.is_none());

        let mut certificates = listen(&rig.area.certificates, "krate/remote.certificates");
        let mut logins = listen(&rig.area.logins, "krate/remote.auth");
        let asked = tokio::spawn((judge.certificate)(certificate()));
        assert_eq!(
            next(&mut certificates).await,
            r#"{"id":1,"view":"web","url":"https://a.test/","host":"a.test","errors":["expired"]}"#
        );
        let wrong = call(&ids, "krate/remote.answerAuth", r#"[1,"u","p",true]"#).await;
        assert_eq!(wrong, Err("not_found".into()), "that is no login");
        call(&ids, "krate/remote.answerCertificate", "[1,true]")
            .await
            .expect("answered");
        assert!(asked.await.expect("no panic"));
        let twice = call(&ids, "krate/remote.answerCertificate", "[1,true]").await;
        assert_eq!(twice, Err("not_found".into()));

        let asked = tokio::spawn((judge.login)(login()));
        assert!(
            next(&mut logins)
                .await
                .starts_with(r#"{"id":2,"view":"web""#)
        );
        call(&ids, "krate/remote.answerAuth", r#"[2,"u","p",true]"#)
            .await
            .expect("answered");
        let given = asked.await.expect("no panic").expect("credentials");
        assert_eq!((&*given.user, &*given.password), ("u", "p"));

        // Nobody answers, so the clock runs on.
        assert!(!(judge.certificate)(certificate()).await);
        assert!(lock(&rig.area.waiting).is_empty());
    }

    #[tokio::test]
    async fn arguments_are_checked_before_the_desktop_is_asked() {
        let rig = rig();
        let ids = area(&rig.area);
        for (id, args, code) in [
            ("open", r#"[{"url":"krate://app/"}]"#, "bad_args"),
            (
                "open",
                r#"[{"url":"https://a.test/","partition":"../x"}]"#,
                "bad_args",
            ),
            (
                "open",
                r#"[{"url":"https://a.test/","id":"web"}]"#,
                "already_exists",
            ),
            (
                "open",
                r#"[{"url":"https://a.test/","id":"1"}]"#,
                "bad_args",
            ),
            ("open", r#"[{"url":"https://a.test/"}]"#, "unsupported"),
            ("addView", r#"["",{"url":"https://a.test/"}]"#, "not_found"),
            (
                "addView",
                r#"["web",{"url":"https://a.test/","size":2}]"#,
                "bad_args",
            ),
            ("navigate", r#"["none","https://a.test/"]"#, "not_found"),
            ("post", r#"["web","",1]"#, "bad_args"),
            ("post", r#"["none","*",1]"#, "not_found"),
            (
                "setRules",
                r#"["",[{"urls":["x"],"action":"block"}]]"#,
                "bad_args",
            ),
            ("setUserAgent", r#"["","a\nb"]"#, "bad_args"),
            (
                "setProxy",
                r#"["",{"mode":"fixed","url":"ftp://x"}]"#,
                "bad_args",
            ),
            (
                "setClientCertificate",
                r#"["","a/b","c.pem","k.pem"]"#,
                "bad_args",
            ),
            ("clearData", r#"["persist:"]"#, "bad_args"),
        ] {
            let got = call(&ids, &format!("krate/remote.{id}"), args).await;
            assert_eq!(got, Err(code.into()), "{id} {args}");
        }
        assert!(rig.area.desk.windows.claim("w1").is_some(), "ids are free");
    }
}
