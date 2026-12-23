//! What pages ask WebKit for, and the camera portal of a sandbox.
//!
//! Linux has no switch for the camera, the microphone or the location. The
//! portals stand between a sandbox and the devices; WebKit itself talks to
//! those of the screen and the location.

use std::ffi::{c_int, c_void};
use std::time::Duration;

use super::ffi::Ptr;
use super::window::View;
use super::{Owned, api, bus, callback, connect, portal};
use crate::main_only::MainOnly;
use crate::permission::{Consent, Kind, Source, decide};
use crate::{AppHandle, Error, ORIGIN, Result, ViewRef};

/// How long the user may think about it.
const PATIENCE: Duration = Duration::from_secs(120);

pub fn watch(view: &View) {
    let handler = on_request as *const c_void;
    connect(view.widget(), "permission-request", handler, view.id.0);
}

/// What a request is about. `None` stays with WebKit, such as the lock of the
/// pointer. The names of devices are for nobody: a page sees them once it may
/// use one, as in other browsers.
fn kinds(request: Ptr) -> Option<Vec<Kind>> {
    let w = &api().webkit;
    // SAFETY: WebKit passes a live request; the functions about devices are
    // only asked of a request for them.
    unsafe {
        let is = |class| (api().gobject.g_type_check_instance_is_a)(request, class) != 0;
        if is((w.webkit_user_media_permission_request_get_type)()) {
            let mut kinds = Vec::new();
            for (kind, wanted) in [
                (
                    Kind::Microphone,
                    w.webkit_user_media_permission_is_for_audio_device,
                ),
                (
                    Kind::Camera,
                    w.webkit_user_media_permission_is_for_video_device,
                ),
                (
                    Kind::Screen,
                    w.webkit_user_media_permission_is_for_display_device,
                ),
            ] {
                if wanted(request) != 0 {
                    kinds.push(kind);
                }
            }
            if kinds.is_empty() {
                kinds.push(Kind::Other);
            }
            return Some(kinds);
        }
        if is((w.webkit_geolocation_permission_request_get_type)()) {
            return Some(vec![Kind::Location]);
        }
        if is((w.webkit_notification_permission_request_get_type)()) {
            return Some(vec![Kind::Notifications]);
        }
        let clipboard = w.webkit_clipboard_permission_request_get_type;
        if clipboard.is_some_and(|class| is(class())) {
            return Some(vec![Kind::ClipboardRead]);
        }
        is((w.webkit_device_info_permission_request_get_type)()).then(Vec::new)
    }
}

unsafe extern "C" fn on_request(_: Ptr, request: Ptr, view: Ptr) -> c_int {
    callback(0, |gtk| {
        let Some(kinds) = kinds(request) else {
            return 0;
        };
        let view = ViewRef(view as usize as u64);
        let handle = gtk.handle.clone();
        // SAFETY: WebKit passes a live request.
        let held = MainOnly::new(unsafe { Owned::share(request) }, handle.clone());
        decide(&gtk.options, view, ORIGIN.into(), kinds, move |allow| {
            handle.post(move |_| {
                let Some(request) = held.take() else { return };
                let w = &api().webkit;
                let answer = if allow {
                    w.webkit_permission_request_allow
                } else {
                    w.webkit_permission_request_deny
                };
                // SAFETY: held by the reference.
                unsafe { answer(request.0) };
            });
        });
        1
    })
}

/// The portal remembers the answer, so asking it again is silent.
pub async fn consent(kind: Kind) -> Result<Consent> {
    if kind == Kind::Camera && bus::sandboxed() {
        return Ok(Consent::NotDetermined);
    }
    Ok(Consent::Unknown)
}

pub async fn ask_consent(_: &AppHandle, _: Kind) -> Result<Consent> {
    ask_portal(PATIENCE).await
}

async fn ask_portal(patience: Duration) -> Result<Consent> {
    let bus = bus::session("the camera").await?;
    let asked = portal::request(
        &bus,
        "org.freedesktop.portal.Camera",
        "AccessCamera",
        patience,
        |options| (options,),
    );
    match asked.await {
        Ok(Some((0, _))) => Ok(Consent::Granted),
        Ok(Some(_)) => Ok(Consent::Denied),
        Ok(None) => Ok(Consent::NotDetermined),
        Err(e) if bus::nobody(&e) || e.to_string().contains("UnknownMethod") => {
            Err(Error::Unsupported("the camera portal".into()))
        }
        Err(e) => Err(Error::failed(format!("the camera portal: {e}"))),
    }
}

pub fn sources(_: u32) -> Result<Vec<Source>> {
    Err(Error::Unsupported(
        "a list of screens and windows (the picker of getDisplayMedia still works)".into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::linux::portal::{Answer, fake::respond};
    use std::sync::atomic::{AtomicU32, Ordering};
    use zbus::Connection;
    use zbus::message::Header;
    use zbus::zvariant::OwnedObjectPath;

    /// Answers with each number once, and then not at all.
    struct Fake(AtomicU32);

    #[zbus::interface(name = "org.freedesktop.portal.Camera")]
    impl Fake {
        async fn access_camera(
            &self,
            options: Answer,
            #[zbus(header)] from: Header<'_>,
            #[zbus(connection)] bus: &Connection,
        ) -> OwnedObjectPath {
            let code = self.0.fetch_add(1, Ordering::Relaxed);
            if code < 2 {
                respond(bus, &from, &options, code, Answer::new()).await;
            }
            OwnedObjectPath::try_from("/request").expect("a path")
        }
    }

    #[tokio::test]
    async fn the_camera_portal_answers() {
        if std::env::var_os("KRATE_TEST_BUS").is_none() {
            return;
        }
        let _turn = bus::portal_turn().await;
        let service = bus::session("a test").await.expect("a bus");
        let ask = || ask_portal(Duration::from_secs(120));
        let missing = ask().await;
        assert!(matches!(missing, Err(Error::Unsupported(_))), "{missing:?}");
        let fake = Fake(AtomicU32::new(0));
        let server = service.object_server();
        server.at(portal::PATH, fake).await.expect("an object");
        service.request_name(portal::NAME).await.expect("the name");
        assert_eq!(ask().await, Ok(Consent::Granted));
        assert_eq!(ask().await, Ok(Consent::Denied));
        let nobody = ask_portal(Duration::from_millis(500)).await;
        assert_eq!(nobody, Ok(Consent::NotDetermined), "nobody answers");
    }
}
