//! Read the adapter's NSAccessibility objects on a detached view.
#![allow(unsafe_code)]

use accesskit::{ActivationHandler, TreeUpdate};
use accesskit_macos::Adapter;
use krate_native_renderer::window::Access;
use objc2::{
    MainThreadMarker, msg_send,
    rc::{Retained, autoreleasepool},
    runtime::AnyObject,
};
use objc2_app_kit::NSView;
use objc2_foundation::{NSArray, NSString};
use serde_json::{Value, json};

struct Initial(Option<TreeUpdate>);

impl ActivationHandler for Initial {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        self.0.take()
    }
}

pub struct Inspector {
    adapter: Adapter,
    _view: Retained<NSView>,
}

fn children(nodes: &NSArray<AnyObject>) -> Vec<Value> {
    nodes
        .iter()
        .map(|item| {
            // SAFETY: the adapter returns NSAccessibility elements. The value
            // may be an NSString or NSNumber, both of which provide description.
            unsafe {
                let node = &*item;
                let role: Retained<NSString> = msg_send![node, accessibilityRole];
                let name: Option<Retained<NSString>> = msg_send![node, accessibilityTitle];
                let help: Option<Retained<NSString>> = msg_send![node, accessibilityHelp];
                let subrole: Option<Retained<NSString>> = msg_send![node, accessibilitySubrole];
                let modal: bool = msg_send![node, isAccessibilityModal];
                let value: Option<Retained<AnyObject>> = msg_send![node, accessibilityValue];
                let text = value.map(|v| {
                    let s: Retained<NSString> = msg_send![&*v, description];
                    s.to_string()
                });
                let focused: bool = msg_send![node, isAccessibilityFocused];
                let enabled: bool = msg_send![node, isAccessibilityEnabled];
                let elements: Option<Retained<NSArray<AnyObject>>> =
                    msg_send![node, accessibilityChildren];
                json!({
                    "role": role.to_string(), "name": name.map(|s| s.to_string()),
                    "description": help.map(|s| s.to_string()),
                    "subrole": subrole.map(|s| s.to_string()), "modal": modal,
                    "value": text, "focused": focused, "disabled": !enabled,
                    "children": elements.as_deref().map(children).unwrap_or_default()
                })
            }
        })
        .collect()
}

impl Inspector {
    pub fn new() -> Self {
        let view = NSView::new(MainThreadMarker::new().expect("the main thread"));
        let ptr: *const NSView = &*view;
        // SAFETY: the view remains alive until the adapter is dropped.
        let adapter = unsafe { Adapter::new(ptr.cast_mut().cast(), false, super::Observe) };
        Self {
            adapter,
            _view: view,
        }
    }

    pub fn inspect(&mut self, updates: Vec<Access>) -> Vec<Value> {
        autoreleasepool(|_| {
            for access in updates {
                let mut initial = Initial(Some(access.update));
                self.adapter.view_children(&mut initial);
                if let Some(update) = initial.0 {
                    // A private view has no outside listeners.
                    let _ = self.adapter.update_if_active(|| update);
                }
                let _ = self.adapter.update_view_focus_state(access.focused);
            }
            let nodes = self.adapter.view_children(&mut Initial(None));
            // SAFETY: this array is autoreleased into the surrounding pool.
            children(unsafe { &*nodes.cast::<NSArray<AnyObject>>() })
        })
    }
}
