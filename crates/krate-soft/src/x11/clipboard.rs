//! A selection of X11, with every format an app offers: `CLIPBOARD`, and the one of a
//! drag. A thread with a connection of its own answers other programs.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use bytes::Bytes;
use krate_native_platform::clipboard::{Entry, RTF, TEXT};
use krate_native_platform::{Error, Result};
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ChangeWindowAttributesAux, ConnectionExt as _, CreateWindowAux, EventMask,
    PropMode, Property, SELECTION_NOTIFY_EVENT, SelectionNotifyEvent, SelectionRequestEvent,
    Window, WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        TARGETS,
        TIMESTAMP,
        INCR,
        UTF8_STRING,
        KRATE_CLIPBOARD,
    }
}

/// How long another program may take for the next part of what it offers.
const PATIENCE: Duration = Duration::from_secs(2);
/// More than this is sent in parts.
const PART: usize = 200 << 10;

/// The names under which programs look for a format.
pub(super) fn targets(format: &str) -> Vec<&str> {
    match format {
        TEXT => vec![
            "UTF8_STRING",
            "text/plain;charset=utf-8",
            TEXT,
            "STRING",
            "TEXT",
        ],
        RTF => vec![RTF, "application/rtf"],
        other => vec![other],
    }
}

/// The format a target stands for; `None` for what is not data.
pub(super) fn format_of(target: &str) -> Option<&str> {
    Some(match target {
        "TARGETS" | "TIMESTAMP" | "MULTIPLE" | "SAVE_TARGETS" | "DELETE" => return None,
        "UTF8_STRING" | "STRING" | "TEXT" | "COMPOUND_TEXT" | "text/plain;charset=utf-8" => TEXT,
        "application/rtf" => RTF,
        other => other,
    })
}

/// A part of what another program sends: a type and bytes, or nothing.
type Part = Option<(Atom, Vec<u8>)>;

struct Shared {
    conn: RustConnection,
    window: Window,
    /// The name of the selection.
    selection: Atom,
    atoms: Atoms,
    /// What this app offers, while it has the clipboard.
    offered: Mutex<Option<Vec<Entry>>>,
    parts: Mutex<Option<Sender<Part>>>,
}

pub struct Clipboard(Arc<Shared>);

fn lock<T>(of: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

fn failed(e: impl std::fmt::Display) -> Error {
    Error::failed(format!("the clipboard: {e}"))
}

impl Clipboard {
    pub fn connect(selection: &str) -> std::result::Result<Self, String> {
        let (conn, screen) = x11rb::connect(None).map_err(|e| e.to_string())?;
        let root = conn.setup().roots.get(screen).ok_or("no screen")?.root;
        let atoms = Atoms::new(&conn).map_err(|e| e.to_string())?;
        let atoms = atoms.reply().map_err(|e| e.to_string())?;
        let selection = conn.intern_atom(false, selection.as_bytes());
        let selection = selection.map_err(|e| e.to_string())?.reply();
        let selection = selection.map_err(|e| e.to_string())?.atom;
        let window = conn.generate_id().map_err(|e| e.to_string())?;
        let how = CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE);
        let kind = WindowClass::INPUT_ONLY;
        conn.create_window(0, window, root, 0, 0, 1, 1, 0, kind, 0, &how)
            .map_err(|e| e.to_string())?;
        let _ = conn.flush();
        let shared = Arc::new(Shared {
            conn,
            window,
            selection,
            atoms,
            offered: Mutex::default(),
            parts: Mutex::default(),
        });
        let serving = shared.clone();
        std::thread::Builder::new()
            .name("krate-clipboard".into())
            .spawn(move || serving.serve())
            .map_err(|e| e.to_string())?;
        Ok(Self(shared))
    }

    pub fn write(&self, entries: Vec<Entry>) -> Result<()> {
        let s = &self.0;
        let empty = entries.is_empty();
        *lock(&s.offered) = (!empty).then_some(entries);
        let owner = if empty { x11rb::NONE } else { s.window };
        let clipboard = s.selection;
        s.conn
            .set_selection_owner(owner, clipboard, x11rb::CURRENT_TIME)
            .map_err(failed)?;
        let now = s.conn.get_selection_owner(clipboard).map_err(failed)?;
        let now = now.reply().map_err(failed)?.owner;
        if now != owner && !empty {
            *lock(&s.offered) = None;
            return Err(Error::failed("another program holds the clipboard"));
        }
        Ok(())
    }

    pub fn read(&self, format: &str) -> Result<Option<Bytes>> {
        if let Some(own) = &*lock(&self.0.offered) {
            let found = own.iter().find(|e| e.format == format);
            return Ok(found.map(|e| e.data.clone()));
        }
        for target in targets(format) {
            let target = self.0.atom(target)?;
            if let Some((_, data)) = self.0.ask(target)?.filter(|(_, d)| !d.is_empty()) {
                return Ok(Some(data.into()));
            }
        }
        Ok(None)
    }

    pub fn formats(&self) -> Result<Vec<String>> {
        if let Some(own) = &*lock(&self.0.offered) {
            return Ok(own.iter().map(|e| e.format.clone()).collect());
        }
        let Some((_, list)) = self.0.ask(self.0.atoms.TARGETS)? else {
            return Ok(Vec::new());
        };
        let mut formats: Vec<String> = Vec::new();
        for atom in list.as_chunks::<4>().0 {
            let name = self.0.conn.get_atom_name(u32::from_ne_bytes(*atom));
            let Some(name) = name.ok().and_then(|c| c.reply().ok()) else {
                continue;
            };
            let name = String::from_utf8_lossy(&name.name).into_owned();
            if let Some(format) = format_of(&name)
                && !formats.iter().any(|f| f == format)
            {
                formats.push(format.into());
            }
        }
        Ok(formats)
    }
}

impl Shared {
    fn atom(&self, name: &str) -> Result<Atom> {
        let asked = self.conn.intern_atom(false, name.as_bytes());
        Ok(asked.map_err(failed)?.reply().map_err(failed)?.atom)
    }

    /// Asks the program that has the clipboard for one target.
    fn ask(&self, target: Atom) -> Result<Part> {
        let owner = self.conn.get_selection_owner(self.selection);
        if owner.map_err(failed)?.reply().map_err(failed)?.owner == x11rb::NONE {
            return Ok(None);
        }
        let (parts, came) = channel();
        *lock(&self.parts) = Some(parts);
        let property = self.atoms.KRATE_CLIPBOARD;
        let _ = self.conn.delete_property(self.window, property);
        self.conn
            .convert_selection(
                self.window,
                self.selection,
                target,
                property,
                x11rb::CURRENT_TIME,
            )
            .map_err(failed)?;
        self.conn.flush().map_err(failed)?;
        let got = self.collect(&came);
        *lock(&self.parts) = None;
        Ok(got)
    }

    fn collect(&self, came: &Receiver<Part>) -> Part {
        let (kind, first) = came.recv_timeout(PATIENCE).ok()??;
        if kind != self.atoms.INCR {
            return Some((kind, first));
        }
        // Many parts, up to an empty one.
        let mut all = Vec::new();
        loop {
            let (kind, part) = came.recv_timeout(PATIENCE).ok()??;
            if part.is_empty() {
                return Some((kind, all));
            }
            all.extend(part);
        }
    }

    /// Takes what is in the property out of it, which asks for the next part.
    fn take(&self) -> Part {
        let (window, property) = (self.window, self.atoms.KRATE_CLIPBOARD);
        let asked = self
            .conn
            .get_property(true, window, property, AtomEnum::ANY, 0, u32::MAX / 4);
        let reply = asked.ok()?.reply().ok()?;
        (reply.type_ != x11rb::NONE).then_some((reply.type_, reply.value))
    }

    fn tell(&self, part: Part) {
        if let Some(parts) = &*lock(&self.parts) {
            let _ = parts.send(part);
        }
    }

    fn serve(&self) {
        // What is sent in parts, by the window and the property it goes to.
        let mut sending: HashMap<(Window, Atom), (Atom, Bytes)> = HashMap::new();
        let mut in_parts = false;
        while let Ok(event) = self.conn.wait_for_event() {
            match event {
                Event::SelectionRequest(e) => {
                    let property = if e.property == x11rb::NONE {
                        e.target
                    } else {
                        e.property
                    };
                    let given = self.give(&e, property);
                    if let Some(Some((kind, data))) = &given {
                        sending.insert((e.requestor, property), (*kind, data.clone()));
                    }
                    let answer = SelectionNotifyEvent {
                        response_type: SELECTION_NOTIFY_EVENT,
                        sequence: 0,
                        time: e.time,
                        requestor: e.requestor,
                        selection: e.selection,
                        target: e.target,
                        property: if given.is_some() {
                            property
                        } else {
                            x11rb::NONE
                        },
                    };
                    let none = EventMask::NO_EVENT;
                    let _ = self.conn.send_event(false, e.requestor, none, answer);
                }
                Event::SelectionClear(_) => *lock(&self.offered) = None,
                Event::SelectionNotify(e) => {
                    let part = if e.property == x11rb::NONE {
                        None
                    } else {
                        self.take()
                    };
                    in_parts = part.as_ref().is_some_and(|(k, _)| *k == self.atoms.INCR);
                    self.tell(part);
                }
                Event::PropertyNotify(e) if e.window == self.window => {
                    if in_parts
                        && e.state == Property::NEW_VALUE
                        && e.atom == self.atoms.KRATE_CLIPBOARD
                    {
                        let part = self.take();
                        in_parts = part.as_ref().is_some_and(|(_, d)| !d.is_empty());
                        self.tell(part);
                    }
                }
                Event::PropertyNotify(e) if e.state == Property::DELETE => {
                    let to = (e.window, e.atom);
                    if let Some((kind, data)) = sending.get_mut(&to) {
                        let part = data.split_to(data.len().min(PART));
                        let (kind, last) = (*kind, part.is_empty());
                        self.put(to, kind, &part);
                        if last {
                            sending.remove(&to);
                        }
                    }
                }
                _ => {}
            }
            let _ = self.conn.flush();
        }
    }

    fn put(&self, (window, property): (Window, Atom), kind: Atom, data: &[u8]) {
        let replace = PropMode::REPLACE;
        let _ = self
            .conn
            .change_property8(replace, window, property, kind, data);
    }

    /// Hands another program what it asks for. The inner value is what is left to
    /// send in parts.
    fn give(&self, e: &SelectionRequestEvent, property: Atom) -> Option<Option<(Atom, Bytes)>> {
        let to = (e.requestor, property);
        let entries = lock(&self.offered).clone()?;
        let (replace, atom) = (PropMode::REPLACE, AtomEnum::ATOM);
        if e.target == self.atoms.TARGETS {
            let names = entries.iter().flat_map(|e| targets(&e.format));
            let mut all = vec![self.atoms.TARGETS];
            all.extend(names.filter_map(|n| self.atom(n).ok()));
            self.conn
                .change_property32(replace, to.0, to.1, atom, &all)
                .ok()?;
            return Some(None);
        }
        let name = self.conn.get_atom_name(e.target).ok()?.reply().ok()?.name;
        let name = String::from_utf8_lossy(&name).into_owned();
        let entry = entries
            .into_iter()
            .find(|e| targets(&e.format).contains(&&*name))?;
        // Text answers in the encoding it has.
        let kind = if e.target == u32::from(AtomEnum::STRING) || name == "TEXT" {
            self.atoms.UTF8_STRING
        } else {
            e.target
        };
        if entry.data.len() <= PART {
            self.put(to, kind, &entry.data);
            return Some(None);
        }
        let watch = ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE);
        self.conn.change_window_attributes(to.0, &watch).ok()?;
        let size = u32::try_from(entry.data.len()).unwrap_or(u32::MAX);
        self.conn
            .change_property32(replace, to.0, to.1, self.atoms.INCR, &[size])
            .ok()?;
        Some(Some((kind, entry.data)))
    }
}
