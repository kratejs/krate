//! The border between compiled page logic and the native renderer.
//!
//! The logic of an app is a library that is built with the app and loaded by
//! a renderer that was built long before, by another compiler. So nothing of
//! Rust crosses: each interface is one function of the C ABI that takes the
//! number of an operation and its arguments as plain words. The operations are
//! written once, as a trait, and `interface!` makes both sides from it.
//!
//! - [`Host`] is what the logic asks of the renderer: the document, layout,
//!   the clock, requests, storage.
//! - [`Logic`] is what the renderer asks of the logic: run the scripts of a
//!   page, an event, a task, a frame.
//!
//! Rules both sides rely on:
//!
//! 1. One document, one thread. The logic only calls the host while the host
//!    calls the logic.
//! 2. The host never calls the logic from inside an operation, but for
//!    `Host::editing` and the events of an edit. What any other
//!    operation causes (a change of the focus, a scroll) is told by its answer
//!    or by a later call, and the logic sends the events.
//! 3. A node is a [`Node`] number until the host says it is gone: the logic
//!    drops detached trees itself with `drop_tree`, and nobody else does.
//! 4. A panic never unwinds over the border: the function that serves an
//!    interface catches it and says so. One of the host goes on as a panic of
//!    the logic; one that reaches the renderer ends the compiled code of that
//!    document, which the renderer then loads again on the script engine.
//! 5. Operations are only added, at the end of a trait, and [`VERSION`] grows
//!    with every change. A renderer loads logic of its own version only.

mod pack;
mod wire;

pub use pack::{pack, unpack};
pub use wire::{Arg, Fault, Reply, Table, Word, panic_message};

/// Changes with every change of an interface here.
pub const VERSION: u32 = 8;

/// The function a library of page logic exports, by this name.
pub const ENTRY: &str = "krate_logic_entry";
/// The function a library may export so that the next call of [`ENTRY`] finds
/// the part of its work done that no document is needed for.
pub const AHEAD: &str = "krate_logic_ahead";
/// Does that work. Any thread may call it, also while a document runs; for
/// another version it does nothing.
pub type Ahead = unsafe extern "C" fn(version: u32);
/// Takes the renderer's `Host` and gives a `Logic`, or null when the versions
/// differ.
pub type Entry = unsafe extern "C" fn(version: u32, host: *const Table) -> *const Table;

/// A node of the document: its slot and version, as `blitz_dom::NodeId::as_u64`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
#[repr(transparent)]
pub struct Node(pub u64);

/// The answer of an operation nobody wrote yet.
#[cold]
pub fn missing(what: &str) -> ! {
    panic!("the native renderer has no `{what}` for compiled pages yet")
}

/// What an inline script of the site is known by: a hash of its text, the same
/// for the build and for the page (FNV-1a).
pub fn script_hash(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

const SCRIPT: &str = "data:text/javascript";

/// The address `Host::run_beside` takes for a script that has only a text.
pub fn script_url(text: &str, module: bool) -> String {
    let mut out = format!("{SCRIPT}{},", if module { ";type=module" } else { "" });
    for b in text.bytes() {
        match b {
            b'0'..=b'9' | b'a'..=b'z' | b'A'..=b'Z' => out.push(b as char),
            b => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// The text in such an address, and whether it is a module.
pub fn script_text(url: &str) -> Option<(String, bool)> {
    let (kind, text) = url.strip_prefix(SCRIPT)?.split_once(',')?;
    let mut out = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let [b, after @ ..] = rest {
        let hex = |b: u8| (b as char).to_digit(16);
        match after {
            [a, c, more @ ..] if *b == b'%' => {
                out.push((hex(*a)? * 16 + hex(*c)?) as u8);
                rest = more;
            }
            _ => {
                out.push(*b);
                rest = after;
            }
        }
    }
    Some((String::from_utf8(out).ok()?, kind == ";type=module"))
}

/// `insert` answers with one of these.
pub mod inserted {
    pub const DONE: u32 = 0;
    /// The node contains the parent.
    pub const CYCLE: u32 = 1;
    /// The reference is no child of the parent.
    pub const NO_CHILD: u32 = 2;
    /// The parent takes no children, or the node cannot be one.
    pub const WRONG_KIND: u32 = 3;
}

/// Bits `Logic::event` answers with, as `krate_doc::Hooked`.
pub mod outcome {
    pub const PREVENTED: u32 = 1;
    pub const HANDLED: u32 = 2;
}

interface! {
    /// What page logic asks of the renderer. The implementation for a
    /// `krate_doc` document is `krate_js_rt::doc_host`.
    trait Host, HostOp, RemoteHost, serve_host, unwinds = true {
        // The tree.
        /// `nodeType`; 11 for a fragment, 0 for a node that is gone.
        fn node_type(node: Node) -> u32;
        fn local_name(node: Node) -> String;
        fn namespace(node: Node) -> String;
        fn document() -> Node;
        fn root_element() -> Option<Node>;
        fn parent(node: Node) -> Option<Node>;
        /// The label the engine keeps in an `input` is no child.
        fn child_count(node: Node, elements: bool) -> u32;
        fn child_at(node: Node, index: u32, elements: bool) -> Option<Node>;
        fn children(node: Node) -> Vec<Node>;
        fn first_child(node: Node, elements: bool) -> Option<Node>;
        fn last_child(node: Node, elements: bool) -> Option<Node>;
        fn next_sibling(node: Node, elements: bool) -> Option<Node>;
        fn previous_sibling(node: Node, elements: bool) -> Option<Node>;
        /// The ancestors, the nearest first.
        fn ancestors(node: Node) -> Vec<Node>;
        fn is_connected(node: Node) -> bool;
        fn contains(node: Node, other: Node) -> bool;
        /// The bits of `compareDocumentPosition`.
        fn compare(a: Node, b: Node) -> u32;

        // Making and moving nodes. New nodes are detached.
        fn create_element(namespace: &str, name: &str) -> Node;
        fn create_text(text: &str) -> Node;
        fn create_comment(text: &str) -> Node;
        fn create_fragment() -> Node;
        /// The contents of a `template`.
        fn template_contents(node: Node) -> Option<Node>;
        fn clone_node(node: Node, deep: bool) -> Node;
        /// Inserts a node, or what a fragment holds; see [`inserted`].
        fn insert(parent: Node, node: Node, before: Option<Node>) -> u32;
        /// Whether it had a parent. The tree stays until `drop_tree`.
        fn remove(node: Node) -> bool;
        /// Frees a detached tree.
        fn drop_tree(root: Node) -> ();
        fn parse_fragment(context: Option<Node>, html: &str) -> Node;
        fn parse_document(html: &str) -> Node;
        fn inner_html(node: Node) -> String;
        fn outer_html(node: Node) -> String;

        // Text and attributes.
        /// Of a text or comment.
        fn data(node: Node) -> Option<String>;
        fn set_data(node: Node, text: &str) -> ();
        fn text(node: Node) -> String;
        /// Writes the text of an element whose only child is a text, or that
        /// has none. False when it has other children: remove those first.
        fn set_text(node: Node, text: &str) -> bool;
        fn attribute(node: Node, name: &str) -> Option<String>;
        fn set_attribute(node: Node, name: &str, value: &str) -> ();
        fn set_attribute_ns(node: Node, namespace: &str, name: &str, value: &str) -> ();
        fn remove_attribute(node: Node, name: &str) -> ();
        /// Name and value in turns.
        fn attributes(node: Node) -> Vec<String>;

        // Selectors. No list means that the selector does not parse.
        /// At most `limit` nodes under `scope`; 0 for all.
        fn query(scope: Node, selector: &str, limit: u32) -> Option<Vec<Node>>;
        fn closest(node: Node, selector: &str) -> Option<Vec<Node>>;
        /// 1, 0, or -1 when the selector does not parse.
        fn matches(node: Node, selector: &str) -> i32;
        fn element_by_id(id: &str) -> Option<Node>;

        // Form controls.
        fn value(node: Node) -> Option<String>;
        /// The text is laid out with the page, not here.
        fn set_value(node: Node, text: &str) -> ();
        fn checked(node: Node) -> Option<bool>;
        fn set_checked(node: Node, on: bool) -> ();
        fn option_selected(node: Node) -> Option<bool>;
        fn set_option_selected(node: Node, on: bool) -> ();
        /// Start and end in UTF-16 units; empty for other controls.
        fn selection(node: Node) -> Vec<f64>;
        fn set_selection(node: Node, start: u32, end: u32) -> ();

        // The focus. The logic sends the events.
        fn active() -> Option<Node>;
        /// 1 when the focus moved, 0 when the node had it, -1 when it cannot.
        fn focus(node: Node) -> i32;
        fn blur() -> ();
        fn tab_index(node: Node) -> Option<i32>;

        // Layout and style. These bring style and layout up to date first.
        fn flush() -> ();
        /// x, y, width and height in the viewport.
        fn rect(node: Node) -> Vec<f64>;
        /// Left, top, width, height of `offset*`, and the offset parent.
        fn offsets(node: Node) -> Vec<f64>;
        /// Left, top, width, height of `client*`.
        fn client(node: Node) -> Vec<f64>;
        /// Content width and height, border box width and height, and the left
        /// and top padding.
        fn boxes(node: Node) -> Vec<f64>;
        /// Left, top, width, height of `scroll*`.
        fn scroll(node: Node) -> Vec<f64>;
        fn set_scroll(node: Node, x: f64, y: f64) -> ();
        fn scroll_into_view(node: Node, block: &str, inline: &str) -> ();
        fn element_at(x: f64, y: f64) -> Option<Node>;
        fn style(node: Node, property: &str) -> String;
        fn set_style(node: Node, property: &str, value: &str) -> ();
        fn css_supports(property: &str, value: &str) -> bool;
        /// Width, height, scroll x and y, scale, 1 for a dark scheme.
        fn viewport() -> Vec<f64>;
        fn scroll_to(x: f64, y: f64) -> ();

        // Dialogs and popovers.
        fn set_modal(node: Node, on: bool) -> ();
        fn is_modal(node: Node) -> bool;
        fn dialog_focus(node: Node) -> Node;
        fn set_previous_focus(node: Node, previous: Option<Node>) -> ();
        fn take_previous_focus(node: Node) -> Option<Node>;
        /// `auto`, `manual`, or nothing.
        fn popover_kind(node: Node) -> Option<String>;
        fn popover_open(node: Node) -> bool;
        fn set_popover_open(node: Node, open: bool, invoker: Option<Node>) -> ();
        /// The open popovers above one, the topmost first.
        fn popovers_until(node: Option<Node>) -> Vec<Node>;
        fn popover_ancestor(node: Node) -> Option<Node>;

        // The page and what is around it.
        fn now() -> f64;
        fn epoch() -> f64;
        /// Asks for `Logic::pump` in so many milliseconds, 0 for soon.
        fn wake(ms: f64) -> ();
        fn request_frame() -> ();
        fn random(bytes: u32) -> Vec<u8>;
        fn user_agent() -> String;
        fn log(level: u32, message: &str) -> ();
        fn url() -> String;
        /// `href`, `protocol`, `host`, `hostname`, `port`, `pathname`,
        /// `search`, `hash` and `origin`; empty when it is no address.
        fn parse_url(url: &str, base: Option<&str>) -> Vec<String>;
        /// The same after writing one of them, by its place in that list.
        fn set_url_part(url: &str, part: u32, value: &str) -> Vec<String>;
        /// Moves the address without a load.
        fn push_state(url: &str, state: &str, replace: bool) -> ();
        fn state() -> Option<String>;
        fn history_go(delta: i32) -> ();
        fn history_length() -> u32;
        fn navigate(url: &str, replace: bool) -> ();
        /// 0 is `localStorage`, 1 `sessionStorage`; name and value in turns.
        fn storage(kind: u32) -> Vec<String>;
        fn store(kind: u32, key: Option<&str>, value: Option<&str>) -> ();
        fn cookies() -> String;
        fn set_cookie(text: &str) -> ();
        /// The headers are name and value in lines. Answers come through
        /// `Logic::answer`.
        fn fetch(id: u32, method: &str, url: &str, headers: &str, body: Option<&[u8]>) -> ();
        fn fetch_abort(id: u32) -> ();
        fn clipboard() -> Option<String>;
        fn set_clipboard(text: &str) -> ();
        /// `alert`, `confirm` and `prompt`; no answer is a dismissal.
        fn dialog(kind: u32, message: &str, default: &str) -> Option<String>;
        fn open_external(url: &str) -> ();
        fn close() -> ();

        // Scripts that were not compiled, see `krate_native_logic::plan`.
        /// Runs a script in an engine beside the logic, on the same document.
        fn run_beside(url: &str) -> ();

        // Added after the first ones; new operations go here.
        /// Left, top, right and bottom of what the scroll containers around an
        /// element leave of its box; empty when it has none.
        fn visible_rect(node: Node) -> Vec<f64>;
        /// 1 when the node has a box, 2 when it is rendered without one
        /// (`display: contents`), 0 when it or an ancestor is `display: none`.
        fn rendered(node: Node) -> u32;
        /// Writes a `style` attribute as the engine serializes its block, after
        /// a write of `cssText`.
        fn normalize_style(node: Node) -> ();
        fn set_indeterminate(node: Node, on: bool) -> ();
        /// Width and height of the picture at an address; empty when there is
        /// none.
        fn image_size(url: &str) -> Vec<f64>;
        /// What a field of a kind keeps of a value.
        fn sanitize_value(node: Node, kind: &str, text: &str) -> String;
        /// The value of a number or date field some steps away.
        fn stepped_value(node: Node, text: &str, by: f64) -> Option<String>;
        /// 1 for each of range underflow, overflow, step mismatch and bad input.
        fn value_faults(node: Node, kind: &str, text: &str) -> Vec<f64>;
        fn date_number(kind: &str, text: &str) -> f64;
        fn date_text(kind: &str, number: f64) -> String;

        // Selection, ranges, commands, transfers and the other clipboard formats.
        /// `krate_doc::editing::script`, by the name of the operation. `strings`
        /// is made by [`pack`], the answer too. The one operation from inside
        /// which the host calls the logic (`Logic::user_event`).
        fn editing(name: &str, numbers: &[f64], strings: &[u8]) -> Vec<u8>;

        /// Whether there is a file at an address: what tells `load` from
        /// `error` for a link or a script that a script made.
        fn exists(url: &str) -> bool;
        /// `history.scrollRestoration`: with `manual` the page itself scrolls
        /// when the session goes to another entry of its document.
        fn scroll_restoration(manual: bool) -> ();

        /// Which targets of a `ResizeObserver` changed, by their places in the list.
        /// `known` has 1 for the border box, width and height of each.
        fn resized(targets: &[Node], known: &[f64]) -> Vec<f64>;
        /// The same of an `IntersectionObserver`, whose root is `within` or the
        /// window. `known` has the threshold a target is past and 1 when it
        /// intersects; `root` left, top, right and bottom. Nine numbers for each that
        /// changed: its place, its box, and what shows of it, NaN for nothing.
        fn crossed(targets: &[Node], known: &[f64], within: Option<Node>, root: &[f64], thresholds: &[f64]) -> Vec<f64>;

        /// Keeps the bytes of a `blob:` URL where the document and `fetch`
        /// find them, until it is dropped.
        fn blob_put(url: &str, media: &str, body: &[u8]) -> ();
        fn blob_drop(url: &str) -> ();
        /// A link with `download` was clicked.
        fn download(url: &str, name: &str) -> ();
        /// `setPointerCapture`, or with `on` false `releasePointerCapture`.
        fn capture_pointer(node: Node, pointer: u32, on: bool) -> ();
        fn has_pointer_capture(node: Node, pointer: u32) -> bool;
        /// Opens the picker of a date or time field.
        fn show_picker(node: Node) -> ();
        fn svg_text_metrics(node: Node) -> Vec<f64>;
    }
}

interface! {
    /// What the renderer asks of the logic of an app, in the place of
    /// `krate_script::Script`.
    trait Logic, LogicOp, RemoteLogic, serve_logic, unwinds = false {
        /// Starts the scripts of a page, by its path in the site. False when
        /// the library has no logic for it.
        fn open(page: &str) -> bool;
        /// Runs a script that is in the document or was put into it.
        fn run(url: &str) -> bool;
        /// An event of the user or the engine, before its default action. `data`
        /// has x, y, button, buttons, modifiers, detail, delta x and y, as far
        /// as the kind has them; `text` the key or what was typed. See [`outcome`].
        fn event(kind: &str, target: Node, cancelable: bool, data: &[f64], text: &str) -> u32;
        /// Tasks and timers that are due. The milliseconds to the next, or -1.
        fn pump() -> f64;
        /// Animation callbacks, then observers. Whether a callback ran.
        fn frame() -> bool;
        /// The size or the colour scheme of the viewport changed.
        fn environment_changed(resized: bool) -> ();
        fn scrolled() -> ();
        /// A part of an answer: 0 head (`status`, headers as lines in `text`),
        /// 1 chunk, 2 end, 3 error (`text`).
        fn answer(id: u32, part: u32, status: u32, text: &str, bytes: &[u8]) -> ();
        fn traversed(url: &str, state: &str) -> ();
        /// Calls a method of the object a script of the page or the shell put
        /// at `Symbol.for(object)`, with the arguments in a JSON list: what the
        /// renderer does with a line of script on an engine. False when there is
        /// none.
        fn tell(object: &str, method: &str, arguments: &str) -> bool;
        /// The document goes away.
        fn unload() -> ();
        /// Collects what nothing reaches; between tasks only.
        fn collect() -> ();
        /// Objects, strings, wrappers of nodes, detached trees.
        fn heap() -> Vec<f64>;
        /// Runs the first `count` scripts of a page, those that come before
        /// its first picture. `open` runs the others. False when the library
        /// has no logic for the page.
        fn open_first(page: &str, count: u32) -> bool;
        /// Frees what the page holds without running any of its code: after a
        /// fault.
        fn discard() -> ();
        /// An event of editing, the clipboard, dragging or a selection, which the
        /// renderer may say from inside `Host::editing`. `numbers` and `strings`
        /// as `krate_js_rt` reads them; true when a listener prevented what comes
        /// next.
        fn user_event(name: &str, numbers: &[f64], strings: &[u8]) -> bool;
        /// The page has shown nothing new for a moment and nobody waits for it:
        /// time to clear up what an interaction left. It takes milliseconds at
        /// most, and nothing when there is little to do.
        fn still() -> ();
    }
}
