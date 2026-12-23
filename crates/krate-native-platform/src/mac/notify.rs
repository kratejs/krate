//! Notifications through `UNUserNotificationCenter`.
//!
//! The framework only works for a process in an `.app` bundle with an
//! identifier, and raises an exception in any other. `krate native dev` runs
//! the shell from such a bundle. Its objects may be used on every thread, and
//! it calls back on threads of its own.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use block2::{DynBlock, RcBlock};
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{Bool, ProtocolObject};
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_foundation::{NSArray, NSBundle, NSError, NSObject, NSObjectProtocol, NSSet, NSString};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNErrorCode, UNMutableNotificationContent, UNNotification,
    UNNotificationAction, UNNotificationActionOptions, UNNotificationCategory,
    UNNotificationCategoryOptions, UNNotificationDefaultActionIdentifier,
    UNNotificationDismissActionIdentifier, UNNotificationInterruptionLevel,
    UNNotificationPresentationOptions, UNNotificationRequest, UNNotificationResponse,
    UNNotificationSound, UNUserNotificationCenter, UNUserNotificationCenterDelegate,
};
use tokio::sync::oneshot;

use crate::notify::{Action, Notification, NotifyEvent, OnNotify, Sender};
use crate::{Error, Result};

/// How long the user may take to allow notifications.
const PROMPT: Duration = Duration::from_secs(120);
const PATIENCE: Duration = Duration::from_secs(15);
/// The names of requests without an id, which the app never sees.
const UNNAMED: &str = "krate-auto-";

struct Listener {
    on_event: OnNotify,
}

define_class!(
    // SAFETY: NSObject has no rules for subclasses, and the class does not
    // implement Drop.
    #[unsafe(super(NSObject))]
    #[name = "KrateNotifyDelegate"]
    #[ivars = Listener]
    struct Delegate;

    // SAFETY: NSObjectProtocol has no rules of its own.
    unsafe impl NSObjectProtocol for Delegate {}

    // SAFETY: the methods have the types of the protocol.
    unsafe impl UNUserNotificationCenterDelegate for Delegate {
        /// Without this nothing shows while the app is in front.
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present(
            &self,
            _: &UNUserNotificationCenter,
            notification: &UNNotification,
            done: &DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            let mut how =
                UNNotificationPresentationOptions::Banner | UNNotificationPresentationOptions::List;
            if notification.request().content().sound().is_some() {
                how |= UNNotificationPresentationOptions::Sound;
            }
            done.call((how,));
        }

        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn did_receive(
            &self,
            _: &UNUserNotificationCenter,
            response: &UNNotificationResponse,
            done: &DynBlock<dyn Fn()>,
        ) {
            let id = response.notification().request().identifier();
            let event = event(&response.actionIdentifier(), &id.to_string());
            // A panic must not unwind into the framework.
            let tell = std::panic::AssertUnwindSafe(|| (self.ivars().on_event)(event));
            let _ = std::panic::catch_unwind(tell);
            done.call(());
        }
    }
);

impl Delegate {
    fn new(on_event: OnNotify) -> Retained<Self> {
        let this = Self::alloc().set_ivars(Listener { on_event });
        // SAFETY: the initializer of NSObject.
        unsafe { msg_send![super(this), init] }
    }
}

fn event(action: &NSString, request: &str) -> NotifyEvent {
    // SAFETY: constants of the framework.
    let (click, dismiss) = unsafe {
        (
            UNNotificationDefaultActionIdentifier,
            UNNotificationDismissActionIdentifier,
        )
    };
    let closed = action == dismiss;
    NotifyEvent {
        id: if request.starts_with(UNNAMED) {
            String::new()
        } else {
            request.into()
        },
        action: if closed || action == click {
            String::new()
        } else {
            action.to_string()
        },
        closed,
    }
}

/// Why this process can send no notifications.
fn unbundled() -> Option<Error> {
    let bundle = NSBundle::mainBundle();
    let app = bundle.bundlePath().to_string();
    if bundle.bundleIdentifier().is_some() && app.trim_end_matches('/').ends_with(".app") {
        return None;
    }
    Some(Error::Unsupported(
        "a notification from a program outside an .app bundle with an identifier (run the app \
         with `krate native dev` or from its packaged .app)"
            .into(),
    ))
}

/// What the framework answers in a completion handler.
type Answer<T> = std::result::Result<T, Refused>;

struct Refused {
    /// The user, or somebody for them, does not want notifications.
    denied: bool,
    message: String,
}

/// # Safety
/// The error is null or an error that lives.
unsafe fn refused(e: *mut NSError) -> Option<Refused> {
    // SAFETY: as promised by the caller.
    let e = unsafe { e.as_ref() }?;
    Some(Refused {
        denied: e.domain().to_string() == "UNErrorDomain"
            && e.code() == UNErrorCode::NotificationsNotAllowed.0,
        message: e.localizedDescription().to_string(),
    })
}

/// Sends an answer from a block, which could in theory run twice.
fn once<T: Send>(tx: oneshot::Sender<T>) -> impl Fn(T) {
    let tx = Mutex::new(Some(tx));
    move |value| {
        if let Some(tx) = tx.lock().unwrap_or_else(PoisonError::into_inner).take() {
            // Whoever asked may have given up.
            let _ = tx.send(value);
        }
    }
}

/// The buttons of a category belong to its name, and notifications of an
/// earlier run may still be there, so the name is made of the buttons.
fn category(actions: &[Action]) -> String {
    let list = serde_json::to_string(actions).unwrap_or_default();
    format!("krate.actions.{list}")
}

pub struct Notifier {
    /// The center does not hold on to it.
    _delegate: Option<Retained<Delegate>>,
    app_id: String,
    /// Asking for permission, one at a time. A refusal is asked again,
    /// because the user can change it in the settings.
    allowed: tokio::sync::Mutex<bool>,
    unnamed: AtomicU64,
    categories: Mutex<BTreeMap<String, Vec<Action>>>,
}

// SAFETY: the delegate is only kept alive here, and its one field may be used
// on every thread.
unsafe impl Send for Notifier {}
// SAFETY: as above.
unsafe impl Sync for Notifier {}

impl Notifier {
    /// Listens at once: the click that started the app comes while it
    /// launches.
    pub fn new(sender: Sender, on_event: OnNotify) -> Self {
        static TAKEN: AtomicBool = AtomicBool::new(false);
        let delegate = (unbundled().is_none() && !TAKEN.swap(true, Ordering::Relaxed)).then(|| {
            let delegate = Delegate::new(on_event);
            UNUserNotificationCenter::currentNotificationCenter()
                .setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            delegate
        });
        Self {
            _delegate: delegate,
            app_id: sender.id,
            allowed: tokio::sync::Mutex::new(false),
            unnamed: AtomicU64::new(1),
            categories: Mutex::default(),
        }
    }

    pub async fn available(&self) -> bool {
        unbundled().is_none()
    }

    fn error(&self, what: &str, why: &Refused) -> Error {
        if why.denied {
            return Error::Denied(format!(
                "notifications are turned off for {}: allow them in System Settings > \
                 Notifications and try again",
                self.app_id
            ));
        }
        Error::failed(format!("{what}: {}", why.message))
    }

    async fn allow(&self) -> Result<()> {
        let mut allowed = self.allowed.lock().await;
        if *allowed {
            return Ok(());
        }
        let (tx, rx) = oneshot::channel::<Answer<()>>();
        ask(tx);
        let Ok(Ok(answer)) = tokio::time::timeout(PROMPT, rx).await else {
            return Err(Error::failed(format!(
                "nobody answered whether {} may send notifications",
                self.app_id
            )));
        };
        answer.map_err(|e| self.error("asking to send notifications", &e))?;
        *allowed = true;
        Ok(())
    }

    /// The framework replaces the whole set, so every category there was is
    /// told again.
    fn register(&self, name: &str, actions: &[Action]) {
        let mut all = self
            .categories
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if all.contains_key(name) {
            return;
        }
        all.insert(name.to_owned(), actions.to_vec());
        let made: Vec<_> = all.iter().map(|(name, a)| make_category(name, a)).collect();
        UNUserNotificationCenter::currentNotificationCenter()
            .setNotificationCategories(&NSSet::from_retained_slice(&made));
    }

    pub async fn send(&self, n: Notification) -> Result<()> {
        if let Some(e) = unbundled() {
            return Err(e);
        }
        self.allow().await?;
        let id = if n.id.is_empty() {
            let number = self.unnamed.fetch_add(1, Ordering::Relaxed);
            // Those of an earlier run stay where they are.
            format!("{UNNAMED}{}-{number}", std::process::id())
        } else {
            n.id.clone()
        };
        let (tx, rx) = oneshot::channel();
        autoreleasepool(|_| {
            let category = category(&n.actions);
            self.register(&category, &n.actions);
            post(&id, &category, &n, tx);
        });
        match tokio::time::timeout(PATIENCE, rx).await {
            Ok(Ok(answer)) => answer.map_err(|e| self.error("sending the notification", &e)),
            _ => Err(Error::failed("the notification service does not answer")),
        }
    }

    pub async fn close(&self, id: &str) -> Result<()> {
        if let Some(e) = unbundled() {
            return Err(e);
        }
        autoreleasepool(|_| {
            let center = UNUserNotificationCenter::currentNotificationCenter();
            let ids = NSArray::from_retained_slice(&[NSString::from_str(id)]);
            center.removePendingNotificationRequestsWithIdentifiers(&ids);
            center.removeDeliveredNotificationsWithIdentifiers(&ids);
        });
        Ok(())
    }
}

fn ask(tx: oneshot::Sender<Answer<()>>) {
    let answer = once(tx);
    let done = RcBlock::new(move |granted: Bool, e: *mut NSError| {
        // SAFETY: the error of a completion handler.
        let refused = unsafe { refused(e) };
        answer(match refused {
            Some(e) => Err(e),
            None if granted.as_bool() => Ok(()),
            None => Err(Refused {
                denied: true,
                message: String::new(),
            }),
        });
    });
    UNUserNotificationCenter::currentNotificationCenter()
        .requestAuthorizationWithOptions_completionHandler(
            UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound,
            &done,
        );
}

fn make_category(name: &str, actions: &[Action]) -> Retained<UNNotificationCategory> {
    let button = |a: &Action| {
        UNNotificationAction::actionWithIdentifier_title_options(
            &NSString::from_str(&a.id),
            &NSString::from_str(&a.label),
            UNNotificationActionOptions::empty(),
        )
    };
    let buttons: Vec<_> = actions.iter().map(button).collect();
    // Without the option the app does not hear of a dismissal.
    UNNotificationCategory::categoryWithIdentifier_actions_intentIdentifiers_options(
        &NSString::from_str(name),
        &NSArray::from_retained_slice(&buttons),
        &NSArray::new(),
        UNNotificationCategoryOptions::CustomDismissAction,
    )
}

/// The icon and the time are up to macOS.
fn post(id: &str, category: &str, n: &Notification, tx: oneshot::Sender<Answer<()>>) {
    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str(&n.title));
    content.setBody(&NSString::from_str(&n.body));
    if !n.silent {
        content.setSound(Some(&UNNotificationSound::defaultSound()));
    }
    content.setCategoryIdentifier(&NSString::from_str(category));
    // The level called critical needs a permission from Apple.
    match n.urgency {
        ..=0 => content.setInterruptionLevel(UNNotificationInterruptionLevel::Passive),
        1 => {}
        2.. => content.setInterruptionLevel(UNNotificationInterruptionLevel::TimeSensitive),
    }
    let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
        &NSString::from_str(id),
        &content,
        None,
    );
    let answer = once(tx);
    let done = RcBlock::new(move |e: *mut NSError| {
        // SAFETY: the error of a completion handler.
        answer(unsafe { refused(e) }.map_or(Ok(()), Err));
    });
    UNUserNotificationCenter::currentNotificationCenter()
        .addNotificationRequest_withCompletionHandler(&request, Some(&done));
}
