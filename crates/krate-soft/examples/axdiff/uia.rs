//! Ask UI Automation for the tree belonging to a private, never shown HWND.
#![allow(unsafe_code)]

use accesskit::{ActivationHandler, TreeUpdate};
use accesskit_windows::SubclassingAdapter;
use krate_native_renderer::window::Access;
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Interface, Result, w};

impl ActivationHandler for super::Observe {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        None
    }
}

fn snapshot(node: &IUIAutomationElement, walker: &IUIAutomationTreeWalker) -> Result<Value> {
    // SAFETY: these interfaces are used only on the client MTA.
    unsafe {
        let mut children = Vec::new();
        let mut next = walker.GetFirstChildElement(node);
        while let Ok(child) = next {
            children.push(snapshot(&child, walker)?);
            next = walker.GetNextSiblingElement(&child);
        }
        let role = node.CurrentControlType()?;
        let value = if role == UIA_EditControlTypeId {
            let pattern: IUIAutomationValuePattern =
                node.GetCurrentPatternAs(UIA_ValuePatternId)?;
            Some(pattern.CurrentValue()?.to_string())
        } else {
            None
        };
        let description = node
            .cast::<IUIAutomationElement6>()?
            .CurrentFullDescription()?;
        Ok(json!({
            "role": role.0, "name": node.CurrentName()?.to_string(), "value": value,
            "focused": node.CurrentHasKeyboardFocus()?.as_bool(),
            "description": description.to_string(), "required": node.CurrentIsRequiredForForm()?.as_bool(),
            "disabled": !node.CurrentIsEnabled()?.as_bool(),
            "children": children
        }))
    }
}

pub struct Inspector {
    window: HWND,
    adapter: SubclassingAdapter,
}

impl Inspector {
    pub fn new() -> Self {
        // SAFETY: an invisible window created and destroyed on this thread.
        let window = unsafe {
            CreateWindowExW(
                Default::default(),
                w!("STATIC"),
                w!("axdiff"),
                WS_POPUP,
                0,
                0,
                400,
                300,
                None,
                None,
                None,
                None,
            )
        }
        .expect("hidden window");
        let adapter = SubclassingAdapter::new(window, super::Observe, super::Observe);
        let client = Self { window, adapter };
        // Ask for the placeholder so the adapter starts accepting updates.
        client.read();
        client
    }

    fn read(&self) -> Value {
        let handle = self.window.0 as usize;
        let client = std::thread::spawn(move || {
            // SAFETY: the owner keeps this HWND alive and pumps its messages.
            unsafe {
                CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
                let tree = {
                    let uia: IUIAutomation =
                        CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).unwrap();
                    let root = uia.ElementFromHandle(HWND(handle as _)).unwrap();
                    snapshot(&root, &uia.RawViewWalker().unwrap()).unwrap()
                };
                CoUninitialize();
                tree
            }
        });
        let end = Instant::now() + Duration::from_secs(60);
        while !client.is_finished() {
            assert!(Instant::now() < end, "UI Automation did not return");
            let mut msg = MSG::default();
            // SAFETY: dispatch only messages for this test window.
            unsafe {
                while PeekMessageW(&mut msg, Some(self.window), 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&msg);
                }
            }
            std::thread::yield_now();
        }
        client.join().unwrap()
    }

    pub fn inspect(&mut self, updates: Vec<Access>) -> Vec<Value> {
        for access in updates {
            assert!(access.focused);
            // SAFETY: report host focus to this private adapter only.
            // No desktop focus change or input is requested.
            unsafe { SendMessageW(self.window, WM_SETFOCUS, None, None) };
            let _ = self
                .adapter
                .update_if_active(|| access.update)
                .expect("UIA activation");
        }
        vec![self.read()]
    }
}

impl Drop for Inspector {
    fn drop(&mut self) {
        // SAFETY: this thread owns the hidden window.
        unsafe { DestroyWindow(self.window).unwrap() }
    }
}
