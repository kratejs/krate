//! Ported from `sdk/media/manager_test.go`.

use std::sync::Mutex;

use krate_native_platform::{ORIGIN, ViewRef};

use super::*;
use crate::registry::{Ctx, Emitter, Export};

/// A desk whose user, system and permissions the test plays.
struct Fake {
    refused: Option<(&'static str, &'static str)>,
    user: Mutex<Option<bool>>,
    prompts: Mutex<Vec<Vec<Kind>>>,
    system: Mutex<Vec<Kind>>,
}

fn around() -> Fake {
    Fake {
        refused: None,
        user: Mutex::new(Some(true)),
        prompts: Mutex::default(),
        system: Mutex::default(),
    }
}

impl Fake {
    fn user_says(&self, answer: Option<bool>) {
        *self.user.lock().expect("alive") = answer;
    }

    fn prompts(&self) -> Vec<Vec<Kind>> {
        std::mem::take(&mut self.prompts.lock().expect("alive"))
    }
}

impl Around for Fake {
    fn allows(&self, view: &str, permission: &str) -> bool {
        self.refused != Some((view, permission))
    }

    async fn prompt(&self, _: &str, kinds: &[Kind]) -> Option<bool> {
        self.prompts.lock().expect("alive").push(kinds.to_vec());
        *self.user.lock().expect("alive")
    }

    async fn system_allows(&self, kind: Kind) -> bool {
        !self.system.lock().expect("alive").contains(&kind)
    }
}

fn media(policy: &[(&str, &str)], no_remember: bool, file: Option<PathBuf>) -> Arc<Media> {
    let policy = policy.iter();
    let spec = MediaSpec {
        policy: policy
            .map(|(k, p)| (k.to_string(), p.to_string()))
            .collect(),
        no_remember,
        ..MediaSpec::default()
    };
    Arc::new(Media::new("App", Some(&spec), file))
}

fn request(id: u64, kinds: &[Kind]) -> PermissionRequest {
    PermissionRequest {
        id,
        view: ViewRef(1),
        origin: ORIGIN.into(),
        kinds: kinds.to_vec(),
    }
}

impl Media {
    /// Whether a view may, and why.
    async fn ends(&self, around: &Fake, view: &str, kinds: &[Kind]) -> (bool, String) {
        let mut events = listen(&self.events);
        let allowed = self.decide(around, Some(view), request(7, kinds)).await;
        let event = events.recv().await.expect("an event");
        let event: serde_json::Value = serde_json::from_str(event.json()).expect("json");
        assert_eq!(event["allowed"], allowed);
        assert_eq!(event["pending"], false);
        (allowed, event["reason"].as_str().expect("a reason").into())
    }
}

/// Listens before it returns.
fn listen(topic: &Arc<Topic>) -> tokio::sync::mpsc::Receiver<Payload> {
    let Export::Stream(f) = topic.stream("krate/media.events").export else {
        unreachable!("a stream")
    };
    let (out, values) = Emitter::channel();
    tokio::spawn(f(Ctx::default(), Payload::no_args(), out));
    values
}

fn yes(reason: &str) -> (bool, String) {
    (true, reason.into())
}

fn no(reason: &str) -> (bool, String) {
    (false, reason.into())
}

use Kind::{Camera, Location, Microphone, Screen};

#[tokio::test]
async fn the_permissions_of_a_view_come_first() {
    let mut fake = around();
    fake.refused = Some(("v2", "media"));
    let all = [("camera", "allow"), ("location", "allow")];
    let m = media(&all, false, None);
    assert_eq!(m.ends(&fake, "v2", &[Camera]).await, no("scope"));
    assert_eq!(m.ends(&fake, "main", &[Camera]).await, yes("policy"));
    fake.refused = Some(("main", "location"));
    let both = m.ends(&fake, "main", &[Camera, Location]).await;
    assert_eq!(both, no("scope"), "one without a permission is enough");
    let other = m.ends(&fake, "main", &[Kind::Other]).await;
    assert_eq!(other, no("unsupported"));
    assert_eq!(m.ends(&fake, "main", &[]).await, no("unsupported"));
    assert!(!m.decide(&fake, None, request(1, &[Camera])).await);
    let m = media(&[("camera", "deny")], false, None);
    assert_eq!(m.ends(&fake, "main", &[Camera]).await, no("policy"));
    assert!(fake.prompts().is_empty());
}

#[tokio::test]
async fn the_answers_of_the_user_are_remembered() {
    let dir = tempfile::tempdir().expect("a directory");
    let file = dir.path().join("new").join("permissions.json");
    let fake = around();
    let m = media(&[], false, Some(file.clone()));
    let both = m.ends(&fake, "main", &[Camera, Microphone, Camera]).await;
    assert_eq!(both, yes("prompt"));
    assert_eq!(fake.prompts(), [[Camera, Microphone]]);
    for kind in [Camera, Microphone] {
        assert_eq!(m.ends(&fake, "main", &[kind]).await, yes("remembered"));
    }
    fake.user_says(Some(false));
    let more = m.ends(&fake, "main", &[Camera, Location]).await;
    assert_eq!(more, no("prompt"));
    assert_eq!(fake.prompts(), [[Location]], "only about the new one");

    // The next start.
    let m = media(&[], false, Some(file.clone()));
    assert_eq!(m.ends(&fake, "v2", &[Location]).await, no("remembered"));
    assert_eq!(m.state().app.len(), 3);
    m.reset(Some(Location));
    assert_eq!(m.state().app.len(), 2);
    m.reset(None);
    fake.user_says(None);
    let nobody = m.ends(&fake, "main", &[Camera]).await;
    assert_eq!(nobody, no("no handler"));
    let m = media(&[], false, Some(file.clone()));
    assert!(m.state().app.is_empty());

    std::fs::write(&file, r#"{"decisions":[{"kind":"camera","allow":true,"at":"2026-12-22T10:00:00Z"},{"kind":"new","allow":true,"at":""}]}"#)
        .expect("written");
    let m = media(&[], false, Some(file.clone()));
    let json = m.decisions().expect("a list").json().to_owned();
    assert!(json.contains("2026-12-22T10:00:00.000Z"), "{json}");
    assert_eq!(m.state().app.len(), 1);
    std::fs::write(&file, "{").expect("written");
    assert!(media(&[], false, Some(file)).state().app.is_empty());
}

#[tokio::test]
async fn the_system_can_refuse_what_the_app_allows() {
    let fake = around();
    let all = [
        ("camera", "allow"),
        ("screen", "allow"),
        ("clipboardRead", "allow"),
    ];
    let m = media(&all, false, None);
    fake.system
        .lock()
        .expect("alive")
        .extend([Camera, Kind::ClipboardRead]);
    assert_eq!(m.ends(&fake, "main", &[Camera]).await, no("os"));
    assert_eq!(m.ends(&fake, "main", &[Screen]).await, yes("policy"));
    let no_switch = m.ends(&fake, "main", &[Kind::ClipboardRead]).await;
    assert_eq!(no_switch, yes("policy"));
}

#[tokio::test(start_paused = true)]
async fn whoever_listens_decides() {
    let fake = around();
    let m = media(&[("camera", "deny")], false, None);
    let mut requests = listen(&m.requests);
    tokio::task::yield_now().await;
    let answer = |allow, remember| {
        let m = m.clone();
        async move { m.answer(7, Verdict { allow, remember }) }
    };
    for (allow, remember, then) in [
        (true, Some(Remember::Nowhere), None),
        (true, Some(Remember::View), Some("main")),
        (false, None, Some(APP)),
    ] {
        let decide = m.ends(&fake, "main", &[Camera]);
        let respond = async {
            let r = requests.recv().await.expect("a request");
            assert!(r.json().contains(r#""pending":true"#), "{}", r.json());
            answer(allow, remember).await.expect("it waits");
        };
        let (ended, ()) = tokio::join!(decide, respond);
        assert_eq!(ended, (allow, "handler".into()));
        let state = m.state();
        let of_view = state.views.get("main").is_some_and(|v| !v.is_empty());
        assert_eq!(of_view, then == Some("main"));
        assert_eq!(state.app.contains_key(&Camera), then == Some(APP));
        drop(state);
        m.forget("main");
    }
    m.reset(None);
    assert_eq!(m.ends(&fake, "main", &[Camera]).await, no("timeout"));
    let late = answer(true, None).await.expect_err("too late");
    assert_eq!(late.code, "not_found");
    drop(requests);
}

#[test]
fn the_question_names_what_is_wanted() {
    assert_eq!(describe(&[Camera]), "your camera");
    assert_eq!(
        describe(&[Camera, Microphone, Location]),
        "your camera, your microphone and your location"
    );
}
