//! Extensions of WKWebView, which came with macOS 15.4.
//!
//! The classes are looked up at run time, because older systems lack them.

use std::cell::Cell;
use std::path::Path;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, NSObject, NSObjectProtocol};
use objc2::{msg_send, sel};
use objc2_foundation::{NSArray, NSError, NSSet, NSString, NSURL};
use objc2_web_kit::WKWebViewConfiguration;

use super::{Mac, callback};
use crate::dialog::Answer;
use crate::engine::{Extension, Extensions};
use crate::toolkit::Native;
use crate::{Error, Result};

/// `WKWebExtensionContextPermissionStatusGrantedExplicitly`.
const GRANTED: isize = 3;

type Object = Retained<NSObject>;

/// The controller all webviews share, if this system has extensions.
pub struct Controller(Object);

impl Controller {
    pub fn new() -> Option<Self> {
        AnyClass::get(c"WKWebExtension")?;
        AnyClass::get(c"WKWebExtensionContext")?;
        let class = AnyClass::get(c"WKWebExtensionController")?;
        // SAFETY: the plain initializer of the class.
        Some(Self(unsafe { msg_send![class, new] }))
    }

    pub fn attach(&self, config: &WKWebViewConfiguration) {
        if config.respondsToSelector(sel!(setWebExtensionController:)) {
            // SAFETY: the property has the type of the controller.
            unsafe { msg_send![config, setWebExtensionController: &*self.0] }
        }
    }

    fn contexts(&self) -> Vec<Object> {
        // SAFETY: a set of contexts.
        let all: Retained<NSArray<NSObject>> = unsafe {
            let all: Retained<NSSet<NSObject>> = msg_send![&*self.0, extensionContexts];
            all.allObjects()
        };
        all.iter().collect()
    }

    /// Gives an extension what it asks for: the app chose it.
    fn add(&self, extension: &NSObject) -> Result<Extension> {
        let class = AnyClass::get(c"WKWebExtensionContext");
        let class = class.ok_or_else(|| Error::Unsupported("an extension".into()))?;
        // SAFETY: the methods have these types since macOS 15.4.
        unsafe {
            let context: Object = msg_send![class, contextForExtension: extension];
            if let Some(patterns) = AnyClass::get(c"WKWebExtensionMatchPattern") {
                let everywhere: Object = msg_send![patterns, allURLsMatchPattern];
                let () = msg_send![
                    &*context,
                    setPermissionStatus: GRANTED,
                    forMatchPattern: &*everywhere
                ];
            }
            let loaded: std::result::Result<(), Retained<NSError>> =
                msg_send![&*self.0, loadExtensionContext: &*context, error: _];
            loaded.map_err(|e| failed(&e))?;
            Ok(describe(&context))
        }
    }
}

fn failed(e: &NSError) -> Error {
    let why = e.localizedDescription();
    Error::failed(format!("the extension: {why}"))
}

fn describe(context: &NSObject) -> Extension {
    // SAFETY: the properties have these types.
    unsafe {
        let id: Retained<NSString> = msg_send![context, uniqueIdentifier];
        let extension: Object = msg_send![context, webExtension];
        let name: Option<Retained<NSString>> = msg_send![&*extension, displayName];
        Extension {
            id: id.to_string(),
            name: name.map(|n| n.to_string()).unwrap_or_default(),
            enabled: true,
        }
    }
}

fn controller<T>(with: impl FnOnce(&Controller) -> Result<T>) -> Result<T> {
    let core = Mac::current();
    let none = || Error::Unsupported("an extension before macOS 15.4".into());
    with(core.native.extensions.as_ref().ok_or_else(none)?)
}

impl Extensions for Mac {
    fn load(&self, dir: &Path, answer: Answer<Result<Extension>>) -> Result<()> {
        let class = AnyClass::get(c"WKWebExtension");
        let class = class.ok_or_else(|| Error::Unsupported("an extension".into()))?;
        let answer = Cell::new(Some(answer));
        let done = RcBlock::new(move |extension: *mut NSObject, error: *mut NSError| {
            let Some(answer) = answer.take() else { return };
            // SAFETY: WebKit passes an extension or an error.
            let loaded = match unsafe { (extension.as_ref(), error.as_ref()) } {
                (Some(extension), _) => controller(|c| c.add(extension)),
                (None, Some(e)) => Err(failed(e)),
                (None, None) => Err(Error::failed("WebKit loaded no extension")),
            };
            callback((), |_| answer(loaded));
        });
        let url = NSString::from_str(&dir.to_string_lossy());
        let url = NSURL::fileURLWithPath_isDirectory(&url, true);
        // SAFETY: the method has these types; it copies the block and calls
        // it on the main thread.
        unsafe {
            let () = msg_send![
                class,
                extensionWithResourceBaseURL: &*url,
                completionHandler: &*done
            ];
        }
        Ok(())
    }

    fn list(&self, answer: Answer<Result<Vec<Extension>>>) -> Result<()> {
        let all = controller(|c| Ok(c.contexts().iter().map(|c| describe(c)).collect()));
        answer(all);
        Ok(())
    }

    fn remove(&self, id: &str, answer: Answer<Result<bool>>) -> Result<()> {
        answer(controller(|c| {
            let found = c.contexts().into_iter().find(|x| describe(x).id == id);
            let Some(context) = found else {
                return Ok(false);
            };
            // SAFETY: the method has these types.
            let gone: std::result::Result<(), Retained<NSError>> =
                unsafe { msg_send![&*c.0, unloadExtensionContext: &*context, error: _] };
            gone.map(|()| true).map_err(|e| failed(&e))
        }));
        Ok(())
    }
}
