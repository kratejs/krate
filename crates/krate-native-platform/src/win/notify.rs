//! Toasts.
//!
//! An app without a package registers its name, and a scheme of its own whose
//! addresses its toasts launch; see [`krate_native_proto::toast`]. A package
//! brings both in its manifest. This saves the COM server other ways need,
//! and a click works after the app has quit.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use krate_native_proto::toast::{Click, registry_values, scheme};
use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::TypedEventHandler;
use windows::UI::Notifications::{
    ToastActivatedEventArgs, ToastDismissalReason, ToastDismissedEventArgs, ToastFailedEventArgs,
    ToastNotification, ToastNotificationManager, ToastNotifier,
};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegSetKeyValueW};
use windows::core::{HSTRING, IInspectable, Interface, Ref};

use super::{chrome, wide};
use crate::clipboard::file_uri;
use crate::notify::{Notification, NotifyEvent, OnNotify, Sender};
use crate::winlook::user_model_id;
use crate::wintoast::{LOCAL, blocked, document};
use crate::{Error, Result};

pub struct Notifier(Arc<Inner>);

struct Inner {
    sender: Sender,
    on_event: OnNotify,
    toasts: Mutex<Toasts>,
}

#[derive(Default)]
struct Toasts {
    channel: Option<Channel>,
    /// Those with an id that can still be on the screen.
    shown: HashMap<String, ToastNotification>,
}

#[derive(Clone)]
struct Channel {
    notifier: ToastNotifier,
    /// `None` when clicks only reach the app while it runs.
    scheme: Option<String>,
}

/// Writes a text under `HKEY_CURRENT_USER` and creates the key.
fn write(key: &str, name: &str, value: &str) -> Result<()> {
    let value = wide(value);
    let size = (value.len() + 1) * 2;
    // SAFETY: a HSTRING ends with a NUL, which the size counts; the empty one
    // too, for its pointer is to a NUL.
    let done = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            &wide(key),
            &wide(name),
            REG_SZ.0,
            Some(value.as_ptr().cast()),
            size as u32,
        )
    };
    done.ok().map_err(|e| {
        Error::failed(format!(
            "registering the app for notifications: {}",
            e.message()
        ))
    })
}

fn register_scheme(sender: &Sender) -> Result<String> {
    let scheme = scheme(&sender.id);
    let exe =
        std::env::current_exe().map_err(|e| Error::failed(format!("where the program is: {e}")))?;
    for v in registry_values(&scheme, &sender.name, &exe.to_string_lossy()) {
        write(&v.key, v.name, &v.value)?;
    }
    Ok(scheme)
}

impl Channel {
    fn open(sender: &Sender) -> Result<Self> {
        if chrome::packaged() {
            return Ok(Self {
                notifier: ToastNotificationManager::CreateToastNotifier()?,
                scheme: Some(scheme(&sender.id)),
            });
        }
        let id = user_model_id(&sender.id);
        let key = format!(r"Software\Classes\AppUserModelId\{id}");
        write(&key, "DisplayName", &sender.name)?;
        let scheme = register_scheme(sender)
            .inspect_err(|e| {
                eprintln!(
                    "krate-shell: {e}; clicking a notification after the app has quit does nothing"
                );
            })
            .ok();
        Ok(Self {
            notifier: ToastNotificationManager::CreateToastNotifierWithId(&wide(&id))?,
            scheme,
        })
    }
}

impl Inner {
    fn toasts(&self) -> MutexGuard<'_, Toasts> {
        self.toasts.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn channel(&self) -> Result<Channel> {
        let mut toasts = self.toasts();
        if let Some(channel) = &toasts.channel {
            return Ok(channel.clone());
        }
        let channel = Channel::open(&self.sender)?;
        toasts.channel = Some(channel.clone());
        Ok(channel)
    }

    /// Forgets a toast, unless a newer one has taken its id.
    fn forget(&self, id: &str, toast: Option<&ToastNotification>) {
        let mut toasts = self.toasts();
        if toasts.shown.get(id) == toast {
            toasts.shown.remove(id);
        }
    }

    fn ended(&self, id: &str, toast: Option<&ToastNotification>, event: Option<NotifyEvent>) {
        self.forget(id, toast);
        if let Some(event) = event {
            // A panic must not unwind into Windows.
            let tell = std::panic::AssertUnwindSafe(|| (self.on_event)(event));
            let _ = std::panic::catch_unwind(tell);
        }
    }

    fn show(self: &Arc<Self>, n: &Notification) -> Result<()> {
        let channel = self.channel()?;
        // Unknown until the first toast of the app, which is an error here.
        if let Ok(setting) = channel.notifier.Setting()
            && let Some(why) = blocked(setting.0)
        {
            return Err(Error::failed(why));
        }
        let icon = Path::new(&n.icon);
        let icon = if icon.is_absolute() {
            file_uri(icon)
        } else {
            String::new()
        };
        let xml = XmlDocument::new()?;
        xml.LoadXml(&HSTRING::from(document(
            n,
            &icon,
            channel.scheme.as_deref(),
        )))?;
        let toast = ToastNotification::CreateToastNotification(&xml)?;
        listen(&toast, &n.id, &Arc::downgrade(self))?;
        let before = if n.id.is_empty() {
            None
        } else {
            self.toasts().shown.insert(n.id.clone(), toast.clone())
        };
        if let Some(before) = before {
            // It may be gone already.
            let _ = channel.notifier.Hide(&before);
        }
        channel.notifier.Show(&toast).map_err(|e| {
            self.forget(&n.id, Some(&toast));
            Error::from(e)
        })
    }

    fn hide(&self, id: &str) -> Result<()> {
        let toast = self.toasts().shown.remove(id);
        match toast {
            Some(toast) => Ok(self.channel()?.notifier.Hide(&toast)?),
            None => Ok(()),
        }
    }
}

fn closed(id: &str) -> NotifyEvent {
    NotifyEvent {
        id: id.into(),
        action: String::new(),
        closed: true,
    }
}

/// Windows calls these on threads of its own. A click on a toast with a
/// scheme starts the program instead, which passes the click on.
fn listen(toast: &ToastNotification, id: &str, to: &Weak<Inner>) -> windows::core::Result<()> {
    let (inner, name) = (to.clone(), id.to_owned());
    toast.Activated(&TypedEventHandler::new(
        move |toast: Ref<'_, ToastNotification>, args: Ref<'_, IInspectable>| {
            let launch = args
                .as_ref()
                .and_then(|a| a.cast::<ToastActivatedEventArgs>().ok())
                .and_then(|a| a.Arguments().ok());
            let click = launch.and_then(|l| Click::parse(LOCAL, &l.to_string()));
            let event = click.map(|c| NotifyEvent {
                id: c.id,
                action: c.action,
                closed: false,
            });
            if let Some(inner) = inner.upgrade() {
                inner.ended(&name, toast.as_ref(), event);
            }
            Ok(())
        },
    ))?;
    let (inner, name) = (to.clone(), id.to_owned());
    toast.Dismissed(&TypedEventHandler::new(
        move |toast: Ref<'_, ToastNotification>, args: Ref<'_, ToastDismissedEventArgs>| {
            let reason = args.as_ref().and_then(|a| a.Reason().ok());
            // One the app took back itself is not news.
            let event =
                (reason != Some(ToastDismissalReason::ApplicationHidden)).then(|| closed(&name));
            if let Some(inner) = inner.upgrade() {
                inner.ended(&name, toast.as_ref(), event);
            }
            Ok(())
        },
    ))?;
    let (inner, name) = (to.clone(), id.to_owned());
    toast.Failed(&TypedEventHandler::new(
        move |toast: Ref<'_, ToastNotification>, args: Ref<'_, ToastFailedEventArgs>| {
            let code = args.as_ref().and_then(|a| a.ErrorCode().ok());
            eprintln!(
                "krate-shell: Windows did not show the notification {name:?} (0x{:08x})",
                code.map_or(0, |c| c.0)
            );
            if let Some(inner) = inner.upgrade() {
                inner.ended(&name, toast.as_ref(), Some(closed(&name)));
            }
            Ok(())
        },
    ))?;
    Ok(())
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    let done = tokio::task::spawn_blocking(f).await;
    done.unwrap_or_else(|e| Err(Error::failed(e.to_string())))
}

impl Notifier {
    pub fn new(sender: Sender, on_event: OnNotify) -> Self {
        Self(Arc::new(Inner {
            sender,
            on_event,
            toasts: Mutex::default(),
        }))
    }

    pub async fn available(&self) -> bool {
        true
    }

    pub async fn send(&self, n: Notification) -> Result<()> {
        let inner = self.0.clone();
        blocking(move || inner.show(&n)).await
    }

    pub async fn close(&self, id: &str) -> Result<()> {
        let (inner, id) = (self.0.clone(), id.to_owned());
        blocking(move || inner.hide(&id)).await
    }
}
