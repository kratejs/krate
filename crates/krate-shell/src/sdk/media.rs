//! Camera, microphone, screen, location, notifications and the clipboard:
//! what pages may use of them.
//!
//! A request is answered by the first of these that has an answer:
//!
//! 1. the permissions of the window or view, which can only refuse;
//! 2. a decision that is remembered, of the view and then of the app;
//! 3. whoever listens to the stream of requests;
//! 4. the policy of `native.media`, which may be to ask the user.
//!
//! Then the system has its say: its switch can refuse what the app allowed.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::future::Future;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use krate_native_platform::dialog::{MessageDialog, MessageKind};
use krate_native_platform::permission::{
    self, Consent, DecidePermission, Kind, PermissionRequest, sources,
};
use krate_native_proto::HostError;
use krate_native_proto::error::HostResult;
use krate_native_proto::manifest::MediaSpec;
use krate_native_proto::wire::{Date, Payload};
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

use super::desk::{Desk, platform_error};
use super::topic::Topic;
use super::{Args, encode, func};
use crate::registry::Registration;

/// How long the app may take to answer a request.
const PATIENCE: Duration = Duration::from_secs(60);
/// The scope of what counts for the whole app.
const APP: &str = "app";
const MAX_THUMBNAIL: i64 = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Policy {
    Prompt,
    Allow,
    Deny,
}

impl Policy {
    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "prompt" => Self::Prompt,
            "allow" => Self::Allow,
            "deny" => Self::Deny,
            _ => return None,
        })
    }
}

/// The permission a view needs for a kind.
fn needs(kind: Kind) -> Option<&'static str> {
    Some(match kind {
        Kind::Camera | Kind::Microphone | Kind::Screen => "media",
        Kind::Location => "location",
        Kind::Notifications => "notify",
        Kind::ClipboardRead => "clipboard:read",
        Kind::Other => return None,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Decision {
    allow: bool,
    at: Date,
}

#[derive(Serialize)]
struct Remembered<'a> {
    kind: Kind,
    scope: &'a str,
    allow: bool,
    at: Date,
}

/// The file of the decisions for the app.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Stored {
    decisions: Vec<Entry>,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    kind: String,
    allow: bool,
    at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Remember {
    App,
    View,
    Nowhere,
}

struct Verdict {
    allow: bool,
    /// Without one the configuration says.
    remember: Option<Remember>,
}

/// A request that waits, or how it ended.
#[derive(Debug, Clone, Serialize)]
struct Told {
    id: u64,
    view: String,
    origin: String,
    kinds: Vec<Kind>,
    pending: bool,
    allowed: bool,
    reason: &'static str,
}

#[derive(Default)]
struct State {
    policy: BTreeMap<Kind, Policy>,
    app: BTreeMap<Kind, Decision>,
    views: BTreeMap<String, BTreeMap<Kind, Decision>>,
    waiting: HashMap<u64, oneshot::Sender<Verdict>>,
}

/// What a decision needs of the app and the system around it.
trait Around: Sync {
    fn allows(&self, view: &str, permission: &str) -> bool;
    /// `None` when nobody can be asked.
    fn prompt(&self, view: &str, kinds: &[Kind]) -> impl Future<Output = Option<bool>> + Send;
    /// Whether the system lets the app, which may ask the user.
    fn system_allows(&self, kind: Kind) -> impl Future<Output = bool> + Send;
}

pub struct Media {
    app_name: String,
    no_remember: bool,
    file: Option<PathBuf>,
    state: Mutex<State>,
    requests: Arc<Topic>,
    events: Arc<Topic>,
}

fn unknown(kind: &str) -> HostError {
    HostError::bad_args(format!("media: unknown permission kind {kind:?}"))
}

impl Media {
    /// `file` keeps the decisions for the app.
    pub fn new(app_name: &str, spec: Option<&MediaSpec>, file: Option<PathBuf>) -> Self {
        let mut state = State::default();
        for (kind, policy) in spec.iter().flat_map(|s| &s.policy) {
            if let (Some(kind), Some(policy)) = (Kind::parse(kind), Policy::parse(policy)) {
                state.policy.insert(kind, policy);
            }
        }
        if let Some(file) = &file {
            match std::fs::read(file) {
                Ok(json) => match serde_json::from_slice::<Stored>(&json) {
                    Ok(stored) => state.app = stored.known(),
                    Err(e) => eprintln!("krate-shell: {}: {e}", file.display()),
                },
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => eprintln!("krate-shell: {}: {e}", file.display()),
            }
        }
        Self {
            app_name: app_name.to_owned(),
            no_remember: spec.is_some_and(|s| s.no_remember),
            file,
            state: Mutex::new(state),
            requests: Topic::new(),
            events: Topic::new(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn save(&self, state: &State) {
        let Some(file) = &self.file else { return };
        if let Err(e) = store(file, &Stored::of(&state.app)) {
            eprintln!("krate-shell: {}: {e}", file.display());
        }
    }

    fn remember(&self, kinds: &[Kind], scope: &str, allow: bool) {
        let decision = Decision {
            allow,
            at: Date::now(),
        };
        let mut state = self.state();
        let decisions = kinds.iter().map(|k| (*k, decision));
        if scope == APP {
            state.app.extend(decisions);
            self.save(&state);
        } else {
            let of_view = state.views.entry(scope.to_owned()).or_default();
            of_view.extend(decisions);
        }
    }

    fn reset(&self, kind: Option<Kind>) {
        let mut state = self.state();
        match kind {
            None => {
                state.app.clear();
                state.views.clear();
            }
            Some(kind) => {
                state.app.remove(&kind);
                for of_view in state.views.values_mut() {
                    of_view.remove(&kind);
                }
            }
        }
        self.save(&state);
    }

    /// Drops the decisions about a view that is gone.
    pub fn forget(&self, view: &str) {
        self.state().views.remove(view);
    }

    fn decisions(&self) -> HostResult<Payload> {
        let state = self.state();
        let of = |scope, decisions: &BTreeMap<Kind, Decision>| {
            let all = decisions.iter().map(move |(kind, d)| Remembered {
                kind: *kind,
                scope,
                allow: d.allow,
                at: d.at,
            });
            all.collect::<Vec<_>>()
        };
        let mut all = of(APP, &state.app);
        for (view, decisions) in &state.views {
            all.extend(of(view, decisions));
        }
        encode(&all)
    }

    fn answer(&self, id: u64, verdict: Verdict) -> HostResult<()> {
        let waiting = self.state().waiting.remove(&id);
        waiting.and_then(|w| w.send(verdict).ok()).ok_or_else(|| {
            HostError::not_found(format!(
                "media: no pending request {id} (answered or timed out)"
            ))
        })
    }

    /// Decides one request, and tells how it ended.
    async fn decide(&self, around: &impl Around, view: Option<&str>, r: PermissionRequest) -> bool {
        let mut seen = BTreeSet::new();
        let mut told = Told {
            id: r.id,
            view: view.unwrap_or_default().to_owned(),
            origin: r.origin,
            kinds: r.kinds.into_iter().filter(|k| seen.insert(*k)).collect(),
            pending: false,
            allowed: false,
            reason: "unknown view",
        };
        if view.is_some() {
            let answer = self.answer_to(around, &told).await;
            (told.allowed, told.reason) = match answer {
                Ok(reason) => (true, reason),
                Err(reason) => (false, reason),
            };
        }
        self.events.publish(&told);
        told.allowed
    }

    /// Why a request is allowed, or why not.
    async fn answer_to(
        &self,
        around: &impl Around,
        r: &Told,
    ) -> Result<&'static str, &'static str> {
        if r.kinds.is_empty() {
            return Err("unsupported");
        }
        for kind in &r.kinds {
            let permission = needs(*kind).ok_or("unsupported")?;
            if !around.allows(&r.view, permission) {
                return Err("scope");
            }
        }
        let mut open = Vec::new();
        {
            let state = self.state();
            let of_view = state.views.get(&r.view);
            for kind in &r.kinds {
                let known = of_view.and_then(|v| v.get(kind));
                match known.or_else(|| state.app.get(kind)) {
                    None => open.push(*kind),
                    Some(d) if !d.allow => return Err("remembered"),
                    Some(_) => {}
                }
            }
        }
        let reason = if open.is_empty() {
            "remembered"
        } else {
            self.ask(around, r, &open).await?
        };
        for kind in &r.kinds {
            if kind.has_switch() && !around.system_allows(*kind).await {
                return Err("os");
            }
        }
        Ok(reason)
    }

    /// Asks about the kinds without a decision.
    async fn ask(
        &self,
        around: &impl Around,
        r: &Told,
        kinds: &[Kind],
    ) -> Result<&'static str, &'static str> {
        let result = |allow, reason| if allow { Ok(reason) } else { Err(reason) };
        if self.requests.listeners() > 0 {
            return match self.ask_app(r, kinds).await {
                Some(allow) => result(allow, "handler"),
                None => Err("timeout"),
            };
        }
        let mut prompt = Vec::new();
        {
            let state = self.state();
            for kind in kinds {
                match state.policy.get(kind) {
                    Some(Policy::Deny) => return Err("policy"),
                    Some(Policy::Allow) => {}
                    Some(Policy::Prompt) | None => prompt.push(*kind),
                }
            }
        }
        if prompt.is_empty() {
            return Ok("policy");
        }
        let allow = around.prompt(&r.view, &prompt).await.ok_or("no handler")?;
        if !self.no_remember {
            self.remember(&prompt, APP, allow);
        }
        result(allow, "prompt")
    }

    /// The answer of whoever listens to the requests; the first one counts.
    async fn ask_app(&self, r: &Told, kinds: &[Kind]) -> Option<bool> {
        let (answer, answered) = oneshot::channel();
        self.state().waiting.insert(r.id, answer);
        self.requests.publish(&Told {
            kinds: kinds.to_vec(),
            pending: true,
            ..r.clone()
        });
        let verdict = tokio::time::timeout(PATIENCE, answered).await;
        self.state().waiting.remove(&r.id);
        let Verdict { allow, remember } = verdict.ok()?.ok()?;
        let default = if self.no_remember {
            Remember::Nowhere
        } else {
            Remember::App
        };
        match remember.unwrap_or(default) {
            Remember::App => self.remember(kinds, APP, allow),
            Remember::View => self.remember(kinds, &r.view, allow),
            Remember::Nowhere => {}
        }
        Some(allow)
    }
}

impl Stored {
    fn of(decisions: &BTreeMap<Kind, Decision>) -> Self {
        let entry = |(kind, d): (&Kind, &Decision)| Entry {
            kind: kind.to_string(),
            allow: d.allow,
            at: d.at.to_string(),
        };
        Self {
            decisions: decisions.iter().map(entry).collect(),
        }
    }

    fn known(&self) -> BTreeMap<Kind, Decision> {
        let known = |e: &Entry| {
            let decision = Decision {
                allow: e.allow,
                at: Date::parse(&e.at).unwrap_or(Date(0)),
            };
            Some((Kind::parse(&e.kind)?, decision))
        };
        self.decisions.iter().filter_map(known).collect()
    }
}

/// Replaces the file at once, readable only by the user.
fn store(file: &std::path::Path, stored: &Stored) -> std::io::Result<()> {
    let dir = file.parent().unwrap_or(file);
    let mut make = std::fs::DirBuilder::new();
    make.recursive(true);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        make.mode(0o700);
        options.mode(0o600);
    }
    make.create(dir)?;
    let new = file.with_extension("json.tmp");
    serde_json::to_writer_pretty(options.open(&new)?, stored)?;
    std::fs::rename(new, file)
}

fn describe(kinds: &[Kind]) -> String {
    let names: Vec<&str> = kinds
        .iter()
        .map(|k| match k {
            Kind::Camera => "your camera",
            Kind::Microphone => "your microphone",
            Kind::Screen => "screen capture",
            Kind::Location => "your location",
            Kind::Notifications => "notifications",
            Kind::ClipboardRead => "the clipboard",
            Kind::Other => "something else",
        })
        .collect();
    match names.split_last() {
        None => "a permission".into(),
        Some((last, [])) => (*last).into(),
        Some((last, first)) => format!("{} and {last}", first.join(", ")),
    }
}

impl Around for Desk {
    fn allows(&self, view: &str, permission: &str) -> bool {
        self.windows.permissions().allows_for(view, permission)
    }

    async fn prompt(&self, view: &str, kinds: &[Kind]) -> Option<bool> {
        let name = match &*self.media.app_name {
            "" => "This app",
            name => name,
        };
        let dialog = MessageDialog {
            kind: MessageKind::Question,
            title: "Permission request".into(),
            message: format!("{name} wants to use {}.", describe(kinds)),
            detail: "The answer is remembered. The app can forget it later.".into(),
            buttons: vec!["Allow".into(), "Deny".into()],
            default: 1,
        };
        let parent = self.windows.find(view).map(|v| v.on);
        let pressed = self.ask(move |d, answer| d.message_dialog(parent, dialog, answer));
        Some(pressed.await.ok()? == Some(0))
    }

    async fn system_allows(&self, kind: Kind) -> bool {
        let answer = match permission::consent(kind).await {
            // There is no switch to read.
            Err(_) => return true,
            Ok(Consent::NotDetermined) => match self.app() {
                Ok(app) => permission::ask_consent(app, kind).await,
                Err(_) => return false,
            },
            known => known,
        };
        matches!(answer, Ok(Consent::Granted | Consent::Unknown))
    }
}

impl Desk {
    /// Decides for the platform what pages may use.
    pub fn permission_decider(self: &Arc<Self>) -> DecidePermission {
        let desk = self.clone();
        Arc::new(move |request| {
            let desk = desk.clone();
            Box::pin(async move {
                let view = desk.windows.id_of(request.view);
                desk.media.decide(&*desk, view.as_deref(), request).await
            })
        })
    }
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct SourceOptions {
    thumbnail_width: i64,
}

/// The one argument of the functions about the switch of the system.
fn switch(id: &str, mut args: Args) -> HostResult<Kind> {
    let name: String = args.required("kind")?;
    args.done()?;
    let kind = Kind::parse(&name).filter(|k| k.has_switch());
    kind.ok_or_else(|| {
        HostError::bad_args(format!(
            "{id}: kind must be camera, microphone, screen or location, got {name:?}"
        ))
    })
}

pub fn area(desk: &Arc<Desk>) -> Vec<Registration> {
    /// A function that only needs the decisions.
    fn plain(
        desk: &Arc<Desk>,
        id: &'static str,
        f: fn(&Media, Args) -> HostResult<Payload>,
    ) -> Registration {
        let desk = desk.clone();
        func(id, move |_, args| {
            let desk = desk.clone();
            async move { f(&desk.media, args) }
        })
    }
    let asks = desk.clone();
    vec![
        desk.media.requests.stream("krate/media.requests"),
        desk.media.events.stream("krate/media.events"),
        plain(desk, "krate/media.policy", |media, args| {
            args.done()?;
            let state = media.state();
            let of = |kind| state.policy.get(&kind).copied().unwrap_or(Policy::Prompt);
            let all: BTreeMap<Kind, Policy> = Kind::ALL.map(|k| (k, of(k))).into();
            encode(&all)
        }),
        plain(desk, "krate/media.setPolicy", |media, mut args| {
            let (kind, policy): (String, String) =
                (args.required("kind")?, args.required("policy")?);
            args.done()?;
            let kind = Kind::parse(&kind).ok_or_else(|| unknown(&kind))?;
            let policy = Policy::parse(&policy).ok_or_else(|| {
                HostError::bad_args(format!(
                    "media: unknown policy {policy:?} (use prompt, allow or deny)"
                ))
            })?;
            media.state().policy.insert(kind, policy);
            Ok(Payload::null())
        }),
        plain(desk, "krate/media.decisions", |media, args| {
            args.done()?;
            media.decisions()
        }),
        plain(desk, "krate/media.decide", |media, mut args| {
            let (kind, scope): (String, String) = (args.required("kind")?, args.required("scope")?);
            let allow = args.required("allow")?;
            args.done()?;
            let kind = Kind::parse(&kind).ok_or_else(|| unknown(&kind))?;
            let scope = if scope.is_empty() { APP } else { &scope };
            media.remember(&[kind], scope, allow);
            Ok(Payload::null())
        }),
        plain(desk, "krate/media.reset", |media, mut args| {
            let kind: Option<String> = args.optional("kind")?;
            args.done()?;
            let kind = kind.filter(|k| !k.is_empty());
            let known = |k: String| Kind::parse(&k).ok_or_else(|| unknown(&k));
            media.reset(kind.map(known).transpose()?);
            Ok(Payload::null())
        }),
        plain(desk, "krate/media.respond", |media, mut args| {
            let (id, allow) = (args.required("id")?, args.required("allow")?);
            let remember: Option<String> = args.optional("remember")?;
            args.done()?;
            let remember = match remember.as_deref().unwrap_or_default() {
                "" => None,
                "app" => Some(Remember::App),
                "view" => Some(Remember::View),
                "none" => Some(Remember::Nowhere),
                other => {
                    return Err(HostError::bad_args(format!(
                        "media: remember must be \"app\", \"view\" or \"none\", got {other:?}"
                    )));
                }
            };
            media.answer(id, Verdict { allow, remember })?;
            Ok(Payload::null())
        }),
        func("krate/media.osStatus", |_, args| async move {
            let kind = switch("krate/media.osStatus", args)?;
            encode(&permission::consent(kind).await.map_err(platform_error)?)
        }),
        func("krate/media.osRequest", move |_, args| {
            let desk = asks.clone();
            async move {
                let kind = switch("krate/media.osRequest", args)?;
                let asked = permission::ask_consent(desk.app()?, kind).await;
                encode(&asked.map_err(platform_error)?)
            }
        }),
        super::blocking("krate/media.sources", |mut args| {
            let options: SourceOptions = args.optional("options")?.unwrap_or_default();
            args.done()?;
            let width = u32::try_from(options.thumbnail_width).ok();
            let width = width
                .filter(|w| i64::from(*w) <= MAX_THUMBNAIL)
                .ok_or_else(|| {
                    HostError::bad_args(format!(
                        "krate/media.sources: thumbnailWidth must be between 0 and {MAX_THUMBNAIL}"
                    ))
                })?;
            encode(&sources(width).map_err(platform_error)?)
        }),
        func("krate/media.chooseSource", |_, mut args| async move {
            let _: String = args.required("id")?;
            args.done()?;
            Err(HostError::unsupported(
                "the webview cannot be told which screen or window getDisplayMedia captures; \
                 the system picker decides",
            ))
        }),
    ]
}

#[cfg(test)]
mod tests;
