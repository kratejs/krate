//! Global shortcuts through Carbon's hot keys, the one part of Carbon that
//! nothing replaces. They need no permission of the user.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;

use super::{Mac, callback};
use crate::hotkey::{HotKeys, carbon_key};
use crate::shortcut::Shortcut;
use crate::{Error, Event, Result};

type Ref = *mut c_void;

/// `EventHotKeyID`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct HotKeyId {
    signature: u32,
    id: u32,
}

/// `EventTypeSpec`.
#[repr(C)]
struct EventType {
    class: u32,
    kind: u32,
}

type Handler = unsafe extern "C" fn(Ref, Ref, Ref) -> i32;

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn GetApplicationEventTarget() -> Ref;
    fn InstallEventHandler(
        target: Ref,
        handler: Handler,
        count: usize,
        types: *const EventType,
        data: Ref,
        out: *mut Ref,
    ) -> i32;
    fn RegisterEventHotKey(
        code: u32,
        modifiers: u32,
        id: HotKeyId,
        target: Ref,
        options: u32,
        out: *mut Ref,
    ) -> i32;
    fn UnregisterEventHotKey(key: Ref) -> i32;
    fn GetEventParameter(
        event: Ref,
        name: u32,
        kind: u32,
        actual_kind: *mut u32,
        size: usize,
        actual_size: *mut usize,
        out: Ref,
    ) -> i32;
}

const fn code(text: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*text)
}

const SIGNATURE: u32 = code(b"KRT3");
const KEYBOARD: u32 = code(b"keyb");
const HOT_KEY_PRESSED: u32 = 5;
const DIRECT_OBJECT: u32 = code(b"----");
const HOT_KEY_ID: u32 = code(b"hkid");

const COMMAND: u32 = 1 << 8;
const SHIFT: u32 = 1 << 9;
const OPTION: u32 = 1 << 11;
const CONTROL: u32 = 1 << 12;

const EXISTS: i32 = -9878;
const INVALID: i32 = -9879;

struct HotKey {
    code: u32,
    modifiers: u32,
    key: Ref,
}

#[derive(Default)]
pub struct Keys {
    all: RefCell<HotKeys<HotKey>>,
    listening: Cell<bool>,
}

unsafe extern "C" fn on_event(_: Ref, event: Ref, _: Ref) -> i32 {
    let mut id = HotKeyId::default();
    // SAFETY: the parameter of this kind of event has the type asked for.
    let read = unsafe {
        GetEventParameter(
            event,
            DIRECT_OBJECT,
            HOT_KEY_ID,
            std::ptr::null_mut(),
            size_of::<HotKeyId>(),
            std::ptr::null_mut(),
            (&raw mut id).cast(),
        )
    };
    if read == 0 && id.signature == SIGNATURE {
        callback((), |core| {
            let name = core.native.shortcuts.all.borrow().name(id.id);
            if let Some(id) = name {
                core.emit(Event::Shortcut { id });
            }
        });
    }
    0
}

fn failed(status: i32, keys: &Shortcut) -> Error {
    Error::failed(match status {
        EXISTS => format!("the shortcut {keys} is taken, by this app or another one"),
        INVALID => format!("macOS takes no shortcut like {keys}"),
        other => format!("registering the shortcut {keys} failed (status {other})"),
    })
}

impl Mac {
    pub fn add_shortcut(&self, name: &str, keys: &Shortcut) -> Result<()> {
        let (code, plus) = carbon_key(&keys.key)
            .ok_or_else(|| Error::failed(format!("unknown shortcut key {:?}", keys.key)))?;
        let modifiers = [
            (keys.meta, COMMAND),
            (keys.shift || plus, SHIFT),
            (keys.alt, OPTION),
            (keys.control, CONTROL),
        ];
        let modifiers = modifiers.iter().filter(|(on, _)| *on).map(|(_, m)| m).sum();
        let mut all = self.shortcuts.all.borrow_mut();
        // Carbon lets a program register the same keys twice.
        if all.any(|k| (k.code, k.modifiers) == (code, modifiers)) {
            return Err(failed(EXISTS, keys));
        }
        let number = all.next();
        let mut key = std::ptr::null_mut();
        // SAFETY: called on the main thread; the handler has the type Carbon
        // wants and lives as long as the process.
        unsafe {
            let target = GetApplicationEventTarget();
            if !self.shortcuts.listening.get() {
                let pressed = EventType {
                    class: KEYBOARD,
                    kind: HOT_KEY_PRESSED,
                };
                let null = std::ptr::null_mut();
                let status = InstallEventHandler(
                    target,
                    on_event,
                    1,
                    &raw const pressed,
                    null,
                    &raw mut key,
                );
                if status != 0 {
                    return Err(failed(status, keys));
                }
                self.shortcuts.listening.set(true);
            }
            let id = HotKeyId {
                signature: SIGNATURE,
                id: number,
            };
            let status = RegisterEventHotKey(code, modifiers, id, target, 0, &raw mut key);
            if status != 0 {
                return Err(failed(status, keys));
            }
        }
        let made = HotKey {
            code,
            modifiers,
            key,
        };
        all.add(number, name, made);
        Ok(())
    }

    pub fn drop_shortcut(&self, name: &str) {
        let gone = self.shortcuts.all.borrow_mut().remove(name);
        self.release_keys(gone);
    }

    pub fn drop_all_shortcuts(&self) {
        let gone = self.shortcuts.all.borrow_mut().clear();
        self.release_keys(gone);
    }

    fn release_keys(&self, keys: impl IntoIterator<Item = (u32, HotKey)>) {
        for (_, k) in keys {
            // SAFETY: registered above and given back once.
            unsafe { UnregisterEventHotKey(k.key) };
        }
    }
}
