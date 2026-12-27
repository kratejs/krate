//! The parts of the platform that compiled pages take from the platform layer
//! of the script engine, so that both behave alike by construction.
//!
//! A part is a module made of passages of `krate-script/src/js`, with the few
//! names they stand on defined over the runtime's functions (see
//! `krate_js_rt`'s `dom/web.rs`). Only the parts whose names an app's scripts
//! have are compiled into its library. Nodes, events and lists are not here:
//! the runtime has those in Rust.

const CORE: &str = include_str!("../../krate-script/src/js/10-core.js");
const DOM: &str = include_str!("../../krate-script/src/js/20-dom.js");
const HTML: &str = include_str!("../../krate-script/src/js/30-html.js");
const SHADOW: &str = include_str!("../../krate-script/src/js/35-shadow.js");
const WINDOW: &str = include_str!("../../krate-script/src/js/40-window.js");
const ANIMATIONS: &str = include_str!("../../krate-script/src/js/45-animations.js");
const NET: &str = include_str!("../../krate-script/src/js/50-net.js");
const BOOT: &str = include_str!("../../krate-script/src/js/60-boot.js");

#[derive(Debug)]
pub struct Part {
    /// Also the name of its module and crate.
    pub name: &'static str,
    /// A script that has one of these gets the part.
    triggers: &'static [&'static str],
    /// Parts that have to run before it.
    needs: &'static [&'static str],
    /// All that it gives: names of the window, and members of a class as
    /// `Class.member`. It runs when a script asks for one of them. Empty for a
    /// part that has to be there from the start.
    pub late: &'static [&'static str],
    body: fn() -> String,
}

/// The lines from the one that starts with `from` to the one before the line
/// that starts with `to`.
fn passage(file: &str, from: &str, to: &str) -> String {
    let at = |mark: &str, after: usize| {
        let found = file[after..]
            .match_indices(mark)
            .map(|m| after + m.0)
            .find(|i| *i == 0 || file.as_bytes()[i - 1] == b'\n');
        found.unwrap_or_else(|| panic!("the platform layer has no line `{mark}`"))
    };
    let start = at(from, 0);
    let end = if to.is_empty() {
        file.len()
    } else {
        at(to, start)
    };
    file[start..end].to_string()
}

/// What the passages stand on, by name. One may use those before it.
const SHIM: &[(&str, &str)] = &[
    (
        "n",
        r#"const n = globalThis[Symbol.for('krate.native')];"#,
    ),
    (
        "kId",
        r#"const kId = Symbol('node');
Object.defineProperty(Node.prototype, kId, { get() { return this; }, configurable: true });"#,
    ),
    (
        "kLocal",
        r#"const kLocal = Symbol('local');
Object.defineProperty(Node.prototype, kLocal, { get() { return this.localName; }, configurable: true });"#,
    ),
    (
        "reportError",
        r#"const reportError = (e) => n.report(e);"#,
    ),
    (
        "domError",
        r#"const domError = (name, message) => new DOMException(message, name);"#,
    ),
    (
        "documentTarget",
        r#"const documentTarget = document;"#,
    ),
    (
        "windowTarget",
        r#"const windowTarget = globalThis;"#,
    ),
    (
        "dispatch",
        r#"const dispatch = (target, ev) => (ev._trusted ? n.dispatchTrusted(target, ev) : target.dispatchEvent(ev));"#,
    ),
    (
        "queueTask",
        r#"const queueTask = (fn) => n.queueTask(fn);"#,
    ),
    (
        "wrap",
        r#"const wrap = (node) => (typeof node === 'number' ? n.nodeOf(node) : node);"#,
    ),
    (
        "insertNode",
        r#"const insertNode = (parent, node, ref) => parent.insertBefore(node, ref);"#,
    ),
    (
        "removeNode",
        r#"const removeNode = (node) => node.remove();"#,
    ),
    (
        "mixin",
        r#"function mixin(proto, source) {
  Object.defineProperties(proto, Object.getOwnPropertyDescriptors(source));
}"#,
    ),
    (
        "expose",
        r#"const expose = (values) => {
  for (const name of Object.keys(values)) {
    Object.defineProperty(globalThis, name, { value: values[name], writable: true, configurable: true });
  }
};"#,
    ),
    (
        "checkNode",
        r#"const checkNode = (v, what) => {
  if (v === null || v === undefined || v[kId] === undefined) {
    throw new TypeError(`Failed to execute '${what}' on 'Node': parameter 1 is not of type 'Node'.`);
  }
  return v;
};"#,
    ),
];

/// As much of the shim as the text of a part names.
fn shim(body: &str) -> String {
    let mut out = body.to_string();
    for (name, text) in SHIM.iter().rev() {
        if has_word(&out, name) {
            out.insert_str(0, &format!("{text}\n"));
        }
    }
    out
}

/// The text of the members of a class or an object literal of the platform
/// layer, as an object literal.
///
/// # Panics
/// When the layer lacks one of them.
fn members(file: &str, owner: &str, names: &str) -> String {
    use oxc_ast::ast::{ClassElement, Expression, ObjectPropertyKind, Statement};
    let allocator = oxc_allocator::Allocator::default();
    let program = oxc_parser::Parser::new(&allocator, file, oxc_span::SourceType::mjs())
        .parse()
        .program;
    let mut found: Vec<(String, oxc_span::Span)> = Vec::new();
    for statement in &program.body {
        match statement {
            Statement::ClassDeclaration(c) if c.id.as_ref().is_some_and(|i| i.name == owner) => {
                for element in &c.body.body {
                    if let ClassElement::MethodDefinition(m) = element
                        && !m.r#static
                        && let Some(name) = m.key.static_name()
                        && let Some(name) = name.as_str()
                    {
                        found.push((name.to_string(), m.span));
                    }
                }
            }
            Statement::VariableDeclaration(v) => {
                for d in &v.declarations {
                    if d.id.get_identifier_name().is_some_and(|n| n == owner)
                        && let Some(Expression::ObjectExpression(o)) = &d.init
                    {
                        for property in &o.properties {
                            let (key, span) = match property {
                                ObjectPropertyKind::ObjectProperty(p) => (&p.key, p.span),
                                ObjectPropertyKind::MethodProperty(p) => (&p.key, p.span),
                                ObjectPropertyKind::SpreadProperty(_) => continue,
                            };
                            if let Some(name) = key.static_name()
                                && let Some(name) = name.as_str()
                            {
                                found.push((name.to_string(), span));
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    let mut out = String::from("{\n");
    for name in names.split_whitespace() {
        let mut any = false;
        for (_, span) in found.iter().filter(|f| f.0 == name) {
            any = true;
            out.push_str(&file[span.start as usize..span.end as usize]);
            out.push_str(",\n");
        }
        assert!(any, "the platform layer has no `{owner}.{name}`");
    }
    out.push('}');
    out
}

/// The event classes, the engine's, over the runtime's `Event`.
fn events() -> String {
    let classes = passage(CORE, "// Defines read-only attributes", "// Uncaught exceptions");
    format!(
        "n.eventFields();
{classes}
// Over what the runtime keeps of an event.
Object.defineProperties(Event.prototype, Object.getOwnPropertyDescriptors({{
  get composed() {{ return !!(this._i && this._i.composed); }},
  get returnValue() {{ return !this.defaultPrevented; }},
  set returnValue(v) {{ if (!v) this.preventDefault(); }},
  initEvent(type, bubbles, cancelable) {{ n.initEvent(this, String(type), !!bubbles, !!cancelable); }},
}}));
expose({{
  CustomEvent, UIEvent, MouseEvent, PointerEvent, WheelEvent, DragEvent, KeyboardEvent, InputEvent,
  CompositionEvent, FocusEvent, SubmitEvent, ErrorEvent, PromiseRejectionEvent, PopStateEvent,
  HashChangeEvent, StorageEvent, MediaQueryListEvent, PageTransitionEvent, ToggleEvent,
  AnimationEvent, TransitionEvent, ClipboardEvent, ProgressEvent, MessageEvent,
  Touch, TouchList, TouchEvent,
}});
"
    )
}

/// Defines of `source` what `target` does not have.
const ADD: &str = "
const add = (target, source) => {
  for (const name of Object.keys(source)) {
    if (!Object.hasOwn(target, name)) Object.defineProperty(target, name, Object.getOwnPropertyDescriptor(source, name));
  }
};
";

/// Members of elements, documents and nodes that no other part has.
fn dom() -> String {
    let attributes = passage(DOM, "class Attr {", "// The last one that was valid");
    let aria = passage(DOM, "for (const aria of [", "// Tree walking");
    let element = members(
        DOM,
        "Element",
        "prefix slot role shadowRoot getAttributeNS getAttributeNode setAttributeNode \
         removeAttributeNS hasAttributeNS webkitMatchesSelector",
    );
    let node = members(DOM, "Node", "lookupNamespaceURI isDefaultNamespace");
    let document = members(
        DOM,
        "Document",
        "compatMode characterSet charset contentType referrer cookie dir designMode styleSheets \
         scrollingElement hasFocus documentURI currentScript getElementsByName elementFromPoint \
         elementsFromPoint createAttribute createEvent write writeln open close",
    );
    let text = members(DOM, "Text", "wholeText");
    let fonts = passage(WINDOW, "class FontFace {", "const screen = {");
    let implementation = passage(DOM, "class DOMImplementation", "class Document extends Node");
    format!(
        "{ADD}
const HTML_NS = 'http://www.w3.org/1999/xhtml';
const currentScript = null;
{attributes}
Object.defineProperty(Element.prototype, 'attributes', {{ get() {{ return new NamedNodeMap(this); }}, configurable: true }});
add(Element.prototype, {element});
{aria}
add(Node.prototype, {node});
add(Text.prototype, {text});
{implementation}
add(Document.prototype, {document});
// The faces the sheets declare are not listed here.
n.fontFaces = () => [];
{fonts}
add(Document.prototype, {{ get fonts() {{ return fontFaceSet; }} }});
add(Document.prototype, {{
  get implementation() {{ return new DOMImplementation(); }},
  get doctype() {{ return null; }},
  get images() {{ return this.getElementsByTagName('img'); }},
  get scripts() {{ return this.getElementsByTagName('script'); }},
  get links() {{ return this.querySelectorAll('a[href],area[href]'); }},
  adoptNode(node) {{ checkNode(node, 'adoptNode'); if (node.parentNode !== null) node.remove(); return node; }},
  moveBefore(node, ref) {{ this.insertBefore(node, ref === undefined ? null : ref); }},
}});
add(DocumentFragment.prototype, {{
  moveBefore(node, ref) {{ this.insertBefore(node, ref === undefined ? null : ref); }},
  getElementById(id) {{ return this.querySelector(`#${{CSS.escape(String(id))}}`); }},
}});
expose({{ Attr, NamedNodeMap, DOMImplementation, HTMLDocument: Document }});
"
    )
}

/// The answers of a page without shadow trees and custom elements. Many scripts
/// only ask whether they are inside of one. What makes one keeps a page on the
/// engine (`refuses` in `lacks.txt`), so nothing is a `ShadowRoot`; when the
/// planner missed it, the call moves the page there.
fn shadow() -> String {
    let named = passage(SHADOW, "const RESERVED", "function react(");
    format!(
        "{named}
class ShadowRoot extends DocumentFragment {{
  constructor() {{
    super();
    throw new TypeError('Illegal constructor');
  }}
}}
const waits = new Map();
class CustomElementRegistry {{
  get() {{ return undefined; }}
  getName() {{ return null; }}
  define() {{ n.refuse('customElements.define'); }}
  upgrade() {{ n.refuse('customElements.upgrade'); }}
  whenDefined(name) {{
    name = String(name);
    if (!customName(name)) return Promise.reject(domError('SyntaxError', `\"${{name}}\" is not a valid custom element name`));
    if (!waits.has(name)) waits.set(name, new Promise(() => {{}}));
    return waits.get(name);
  }}
}}
const customElements = new CustomElementRegistry();
Object.defineProperty(Element.prototype, 'attachShadow', {{ value: function attachShadow() {{ n.refuse('attachShadow'); }}, writable: true, configurable: true }});
Object.defineProperty(Element.prototype, 'assignedSlot', {{ get() {{ return null; }}, configurable: true }});
Object.defineProperty(Text.prototype, 'assignedSlot', {{ get() {{ return null; }}, configurable: true }});
expose({{ ShadowRoot, CustomElementRegistry, customElements }});
"
    )
}

/// `crypto`, a part of its own: many scripts only want an id of it.
fn crypto() -> String {
    let crypto = passage(WINDOW, "const crypto = {", "const refused = ");
    format!(
        "{crypto}
class Crypto {{}}
Object.setPrototypeOf(crypto, Crypto.prototype);
expose({{ Crypto, crypto }});
"
    )
}

/// The window's classes and what it has besides timers and frames.
fn window() -> String {
    let own = members(
        BOOT,
        "windowProps",
        "frames name length closed opener frameElement isSecureContext crossOriginIsolated \
         alert confirm prompt open close stop print focus blur postMessage scroll scrollBy scrollTo",
    );
    let scroll = passage(BOOT, "function scrollWindow", "const windowProps");
    let getters = members(
        BOOT,
        "windowGetters",
        "outerWidth outerHeight pageXOffset pageYOffset devicePixelRatio screenX screenY screenLeft \
         screenTop origin innerWidth innerHeight scrollX scrollY",
    );
    let screen = passage(WINDOW, "const screen = {", "");
    let navigator = members(
        WINDOW,
        "navigator",
        "appName appVersion product vendor languages cookieEnabled hardwareConcurrency \
         maxTouchPoints webdriver sendBeacon",
    );
    let navigation = passage(WINDOW, "// The navigation timing entry", "const performance = {");
    let performance = members(
        WINDOW,
        "performance",
        "mark measure clearMarks clearMeasures getEntries getEntriesByType getEntriesByName toJSON",
    );
    format!(
        "{ADD}
n.userAgent = () => navigator.userAgent;
n.epoch = () => performance.timeOrigin;
const documentTargetBase = document;
const trusted = (ev) => {{ ev._trusted = true; return ev; }};
const locationOrigin = () => location.origin;
{scroll}
add(globalThis, {own});
const getters = {getters};
for (const k of Object.keys(getters)) {{
  Object.defineProperty(globalThis, k, {{ get: getters[k], set() {{}}, configurable: true, enumerable: true }});
}}
{screen}
globalThis.screen = screen;
add(navigator, {navigator});
{navigation}
add(performance, {performance});
class Window extends EventTarget {{}}
class History {{}}
class Location {{}}
class Navigator {{}}
class Performance extends EventTarget {{}}
class Screen {{}}
Object.defineProperty(globalThis, 'event', {{ set() {{}} }});
for (const name of ['addEventListener', 'removeEventListener', 'dispatchEvent']) delete globalThis[name];
for (const name of Object.getOwnPropertyNames(globalThis)) {{
  if (!name.startsWith('on') || name === 'onerror' || name === 'onunhandledrejection') continue;
  Object.defineProperty(Window.prototype, name, Object.getOwnPropertyDescriptor(globalThis, name));
  delete globalThis[name];
}}
Object.setPrototypeOf(history, History.prototype);
Object.setPrototypeOf(location, Location.prototype);
Object.setPrototypeOf(navigator, Navigator.prototype);
Object.setPrototypeOf(performance, Performance.prototype);
Object.setPrototypeOf(screen, Screen.prototype);
const byName = (name) => (typeof name === 'string' && name !== '' ? document.getElementById(name) : null);
Object.setPrototypeOf(Window.prototype, new Proxy(Object.create(EventTarget.prototype), {{
  get: (held, name, receiver) => (name in held ? Reflect.get(held, name, receiver) : (byName(name) ?? undefined)),
  has: (held, name) => name in held || byName(name) !== null,
  set: (held, name, value, receiver) => Reflect.defineProperty(receiver, name, {{ value, writable: true, enumerable: true, configurable: true }}),
}}));
Object.setPrototypeOf(globalThis, Window.prototype);
expose({{ Window, History, Location, Navigator, Performance, Screen }});
"
    )
}

/// The class of each element, the engine's.
fn elements() -> String {
    let state = passage(DOM, "function stateOf", "class Element extends");
    let reflect = passage(HTML, "function reflect", "function focusableByDefault");
    let own = members(
        HTML,
        "HTMLElement",
        "draggable inert innerText outerText nonce autofocus",
    );
    let text_classes = passage(HTML, "class SVGTextContentElement extends", "class MathMLElement extends");
    let svg = members(
        HTML,
        "SVGElement",
        "className ownerSVGElement viewportElement getBBox",
    );
    let plain = passage(HTML, "function plain(", "// Links:").replace(
        "define(names, cls);\n  globalThis",
        "Object.defineProperty(cls, 'name', { value: className, configurable: true });\n  define(names, cls);\n  globalThis",
    )
    .replace(
        "return liveList(HTMLCollection.prototype, () => [...this.querySelectorAll('option')]);",
        "return this.getElementsByTagName('option');",
    );
    let anchor = members(HTML, "HTMLAnchorElement", "toString text");
    let anchor_reflect = passage(
        HTML,
        "reflect(HTMLAnchorElement.prototype, 'href'",
        "// A stylesheet link that enters",
    );
    let link_reflect = passage(
        HTML,
        "reflect(HTMLLinkElement.prototype, 'href'",
        "// An image a script gives",
    );
    let script_reflect = passage(
        HTML,
        "reflect(HTMLScriptElement.prototype, 'src'",
        "// A script made by a script",
    );
    let media = passage(HTML, "class HTMLMediaElement", "// Dialogs open");
    let dialog = members(HTML, "HTMLDialogElement", "show returnValue");
    let constructors = members(BOOT, "windowProps", "Option");
    format!(
        "{ADD}
const define = (names, cls) => {{
  for (const name of names.split(' ')) n.define(name, cls);
  return cls;
}};
const kState = Symbol('state');
const documentTargetNodes = document;
{state}
{reflect}
add(HTMLElement.prototype, {own});
for (const p of ['dir', 'accessKey', 'enterKeyHint', 'inputMode']) reflect(HTMLElement.prototype, p, p.toLowerCase());
Object.defineProperties(SVGElement.prototype, Object.getOwnPropertyDescriptors({svg}));
class HTMLUnknownElement extends HTMLElement {{}}
define('*', HTMLUnknownElement);
{plain}
// No slot has anything without a shadow tree.
HTMLSlotElement.prototype.assignedNodes = function assignedNodes() {{ return []; }};
HTMLSlotElement.prototype.assignedElements = function assignedElements() {{ return []; }};
class HTMLAnchorElement extends HTMLElement {{}}
add(HTMLAnchorElement.prototype, {anchor});
{anchor_reflect}
class HTMLLinkElement extends HTMLElement {{
  get sheet() {{ return null; }}
}}
{link_reflect}
class HTMLTemplateElement extends HTMLElement {{}}
define('template', HTMLTemplateElement);
class HTMLScriptElement extends HTMLElement {{
  get text() {{ return this.textContent; }}
  set text(v) {{ this.textContent = v; }}
  get async() {{ return this.hasAttribute('async'); }}
  set async(v) {{ this.toggleAttribute('async', !!v); }}
  static supports(type) {{ return type === 'classic' || type === 'module' || type === 'importmap'; }}
}}
{script_reflect}
define('script', HTMLScriptElement);
{media}
class HTMLDialogElement extends HTMLElement {{}}
add(HTMLDialogElement.prototype, {dialog});
reflect(HTMLDialogElement.prototype, 'open', 'open', 'bool');
define('dialog', HTMLDialogElement);
class SVGGraphicsElement extends SVGElement {{}}
class SVGSVGElement extends SVGGraphicsElement {{}}
{text_classes}
class MathMLElement extends Element {{}}
// The part of the paths has its members on `SVGElement`; theirs is between.
Object.setPrototypeOf(SVGGeometryElement.prototype, SVGGraphicsElement.prototype);
Object.setPrototypeOf(SVGGeometryElement, SVGGraphicsElement);
class SVGPathElement extends SVGGeometryElement {{}}
for (const name of Object.getOwnPropertyNames(SVGGeometryElement.prototype)) {{
  if (name !== 'constructor') delete SVGElement.prototype[name];
}}
define('svg:svg', SVGSVGElement);
define('svg:text', SVGTextElement);
define('svg:path', SVGPathElement);
add(globalThis, {constructors});
globalThis.Option.prototype = HTMLOptionElement.prototype;

// What the runtime has on `Element` belongs to these.
const move = (from, names, classes) => {{
  for (const name of names.split(' ')) {{
    const found = Object.getOwnPropertyDescriptor(from, name);
    if (found === undefined) continue;
    for (const cls of classes) {{
      if (!Object.hasOwn(cls.prototype, name)) Object.defineProperty(cls.prototype, name, found);
    }}
    delete from[name];
  }}
}};
move(Element.prototype, 'close showModal requestClose', [HTMLDialogElement]);
move(Element.prototype, 'relList', [HTMLAnchorElement, HTMLLinkElement]);
move(Element.prototype, 'content', [HTMLTemplateElement]);
Object.defineProperty(HTMLTemplateElement.prototype, 'content', {{ set: undefined }});
move(Element.prototype, 'files', [HTMLInputElement]);
move(Element.prototype, 'select selectionStart selectionEnd selectionDirection setSelectionRange setRangeText', [HTMLInputElement, HTMLTextAreaElement]);
move(Element.prototype, 'elements', [HTMLFormElement, HTMLFieldSetElement]);
move(Element.prototype, 'form', [HTMLInputElement, HTMLTextAreaElement, HTMLSelectElement, HTMLButtonElement, HTMLOptionElement, HTMLLabelElement, HTMLFieldSetElement]);
for (const name of 'checked defaultChecked defaultSelected defaultValue disabled hash host hostname href htmlFor multiple name open origin pathname placeholder port protocol readOnly rel required search selected src type value download'.split(' ')) {{
  delete Element.prototype[name];
}}
expose({{ HTMLUnknownElement, HTMLAnchorElement, HTMLAreaElement, HTMLLinkElement, HTMLTemplateElement, HTMLScriptElement, HTMLMediaElement, HTMLVideoElement, HTMLAudioElement, HTMLDetailsElement, HTMLDialogElement, SVGGraphicsElement, SVGSVGElement, SVGPathElement, SVGTextElement, SVGTextContentElement, SVGTextPositioningElement, MathMLElement }});
"
    )
}

fn exception() -> String {
    passage(CORE, "class DOMException", "// Events.") + "expose({ DOMException });\n"
}

fn rect() -> String {
    passage(DOM, "class DOMRect", "function stateOf") + "expose({ DOMRect, DOMRectReadOnly });\n"
}

fn observers() -> String {
    passage(WINDOW, "// Observers that need layout", "// Computed style")
        + r#"
n.onFrame(() => {
  let ran = false;
  if (waitingObservers.size > 0) wakeObservers();
  if (resizeObservers.size > 0) ran = deliverResize() || ran;
  if (intersectionObservers.size > 0) ran = deliverIntersections() || ran;
  n.observing(resizeObservers.size + intersectionObservers.size > 0);
  return ran;
});
Object.defineProperty(Element.prototype, 'checkVisibility', {
  value() { return n.rendered(this) !== 0; }, writable: true, configurable: true,
});
expose({ ResizeObserver, IntersectionObserver });
"#
}

fn mutation() -> String {
    let body = passage(
        DOM,
        "// MutationObserver bookkeeping",
        "// A script element starts",
    );
    body + r#"
n.onMutation((type, target, added, removed, previousSibling, nextSibling, attributeName, oldValue) => {
  if (moCount === 0) return;
  moQueue(target, moRecord(type, target, { addedNodes: added, removedNodes: removed, previousSibling, nextSibling, attributeName, oldValue }));
});
expose({ MutationObserver });
"#
}

fn walker() -> String {
    let body = passage(DOM, "// Tree walking", "// Ranges and the selection");
    body + r#"
const method = (name, value) => Object.defineProperty(Document.prototype, name, { value, writable: true, configurable: true });
method('createTreeWalker', (root, show, filter) => new TreeWalker(root, show, filter));
method('createNodeIterator', (root, show, filter) => new NodeIterator(root, show, filter));
expose({ NodeFilter, TreeWalker, NodeIterator });
"#
}

fn media() -> String {
    let body = passage(WINDOW, "// Media queries", "function viewportScrolled");
    "const defineHandlers = (proto, names) => {
  for (const name of names) {
    const slot = Symbol(name);
    Object.defineProperty(proto, `on${name}`, {
      get() { return this[slot] === undefined ? null : this[slot]; },
      set(fn) {
        if (this[slot]) this.removeEventListener(name, this[slot]);
        this[slot] = typeof fn === 'function' ? fn : null;
        if (this[slot]) this.addEventListener(name, this[slot]);
      },
      configurable: true,
    });
  }
};
"
    .to_string()
        + &body
        + "n.onEnvironment(() => environmentChanged(false));
expose({ MediaQueryList, matchMedia: (q) => new MediaQueryList(q) });
"
}

fn storage() -> String {
    passage(WINDOW, "// Storage.", "// Media queries")
        + "expose({ Storage, localStorage, sessionStorage });\n"
}

fn url() -> String {
    format!(
        "{URL_SHIM}{}expose({{ URL, URLSearchParams }});\n",
        passage(WINDOW, "// URL, parsed", "// Location and history")
    )
}

/// What `createObjectURL` stands on, without the part that has `crypto`.
const URL_SHIM: &str = r#"
const locationOrigin = () => location.origin;
const crypto = {
  randomUUID() {
    const hex = Array.from(n.random(16), (b) => (b + 256).toString(16).slice(1)).join('');
    return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-4${hex.slice(13, 16)}-a${hex.slice(17, 20)}-${hex.slice(20)}`;
  },
};
"#;

/// Apart from the rest of the network: the client runtime makes one at the
/// start of every page.
fn encoder() -> String {
    passage(NET, "// Text encoding", "function toBytes") + "expose({ TextEncoder });\n"
}

fn net() -> String {
    // Files of the user and what is dragged are not here yet.
    let body =
        passage(NET, "// Text encoding", "class UserFile") + &passage(NET, "class FormData", "");
    // Forms come with their own part; without it a `FormData` starts empty.
    // The handler properties are slots that the runtime asks for.
    "const defineHandlers = (proto, names) => {
  for (const name of names) proto[`on${name}`] = null;
};
if (!String.prototype.toWellFormed) {
  // The runtime's text is well formed where it leaves it.
  Object.defineProperty(String.prototype, 'toWellFormed', { value() { return String(this); }, writable: true, configurable: true });
}
const formEntries = (form, submitter) => globalThis[Symbol.for('krate.formEntries')]?.(form, submitter) ?? [];
"
    .to_string()
        + &body
        + "n.onAnswer(fetchEvent);
expose({ TextDecoder, TextDecoderStream, TextEncoderStream, btoa, atob, Headers, Blob, File, FormData, ReadableStream, WritableStream, TransformStream, Request, Response, fetch, XMLHttpRequest, XMLHttpRequestEventTarget });
"
}

fn canvas() -> String {
    // The engine draws no canvas: a page gets no context. These are the lines
    // of its `HTMLCanvasElement`, on one that has no element classes.
    let found = passage(HTML, "class HTMLCanvasElement", "define('canvas'");
    assert!(found.contains("return null;") && found.contains("'data:,'"));
    r#"class HTMLCanvasElement extends HTMLElement {
  getContext() { return null; }
  toDataURL() { return 'data:,'; }
}
for (const [name, fallback] of [['width', 300], ['height', 150]]) {
  Object.defineProperty(HTMLCanvasElement.prototype, name, {
    get() {
      const i = parseInt(this.getAttribute(name), 10);
      return Number.isNaN(i) ? fallback : i;
    },
    set(v) { this.setAttribute(name, String(Math.trunc(Number(v)) || 0)); },
    enumerable: true,
    configurable: true,
  });
}
n.define('canvas', HTMLCanvasElement);
expose({ HTMLCanvasElement });
"#
    .to_string()
}

fn forms() -> String {
    let collections = passage(DOM, "// Collections.", "function selectorError");
    let state = passage(DOM, "function stateOf", "class Element extends");
    let reflect = passage(HTML, "function reflect", "function focusableByDefault");
    let controls = passage(HTML, "// Form controls.", "// Activation behaviour");
    format!("{FORMS_SHIM}\n{collections}\n{state}\n{reflect}\n{controls}\n{FORMS_TAIL}")
}

/// The natives of form controls take the node itself.
const FORMS_SHIM: &str = r#"
const define = (names, cls) => {
  for (const name of names.split(' ')) n.define(name, cls);
  return cls;
};
const kState = Symbol('state');
// Lists of files are the part of transfers, which a script that says `files` has.
const fileList = (files) => n.fileList(files);
// A value a script sets moves the caret, which somebody may listen for: once
// in a task, however often.
const watched = { selection: true };
const telling = new Set();
const userEvent = (o) => {
  if (telling.has(o.target)) return;
  telling.add(o.target);
  n.queueTask(() => {
    telling.delete(o.target);
    const ev = new Event(o.type, { bubbles: o.bubbles });
    ev._trusted = true;
    dispatch(o.target, ev);
  });
};
const navigateTo = (href) => n.navigate(href);
"#;

const FORMS_TAIL: &str = r#"
// An element that keeps state beside an attribute writes it its own way.
for (const cls of [HTMLInputElement, HTMLOptionElement]) {
  const plain = { set: Element.prototype.setAttribute, remove: Element.prototype.removeAttribute };
  if (cls.prototype._setAttr === undefined) continue;
  Object.defineProperty(cls.prototype, 'setAttribute', {
    value(name, value) {
      name = String(name).toLowerCase();
      if (name === 'value' || name === 'checked' || name === 'selected') this._setAttr(name, String(value));
      else plain.set.call(this, name, value);
    },
    writable: true, configurable: true,
  });
  Object.defineProperty(cls.prototype, 'removeAttribute', {
    value(name) {
      name = String(name).toLowerCase();
      if ((name === 'value' || name === 'checked') && this._delAttr !== undefined) this._delAttr(name);
      else plain.remove.call(this, name);
    },
    writable: true, configurable: true,
  });
}
globalThis[Symbol.for('krate.formEntries')] = formEntries;
Object.defineProperty(Document.prototype, 'forms', {
  get() { return staticList([...this.querySelectorAll('form')]); }, configurable: true,
});
expose({
  HTMLInputElement, HTMLTextAreaElement, HTMLButtonElement, HTMLOptionElement,
  HTMLSelectElement, HTMLLabelElement, HTMLFieldSetElement, HTMLFormElement,
});
"#;

fn clone() -> String {
    passage(
        WINDOW,
        "// Structured clone",
        "// The navigation timing entry",
    ) + "expose({ structuredClone });\n"
}

fn parser() -> String {
    passage(DOM, "class DOMParser", "") + "expose({ DOMParser, XMLSerializer });\n"
}

fn svg() -> String {
    let geometry = passage(HTML, "// Path measuring", "class SVGPathElement extends");
    format!(
        "const SVGGraphicsElement = SVGElement;\n{geometry}
for (const [name, member] of Object.entries(Object.getOwnPropertyDescriptors(SVGGeometryElement.prototype))) {{
  if (name !== 'constructor') Object.defineProperty(SVGElement.prototype, name, member);
}}
expose({{ SVGGeometryElement }});
"
    )
}

fn image() -> String {
    let state = passage(DOM, "function stateOf", "class Element extends");
    let reflect = passage(HTML, "function reflect", "function focusableByDefault");
    let image = passage(
        HTML,
        "// An image a script gives",
        "class HTMLTemplateElement",
    );
    format!(
        "const define = (name, cls) => n.define(name, cls);
const kState = Symbol('state');
{state}\n{reflect}\n{image}
Object.defineProperty(HTMLImageElement.prototype, 'setAttribute', {{
  value(name, value) {{ this._setAttr(String(name).toLowerCase(), String(value)); }},
  writable: true, configurable: true,
}});
const Image = function Image(width, height) {{
  const img = document.createElement('img');
  if (width !== undefined) img.setAttribute('width', width);
  if (height !== undefined) img.setAttribute('height', height);
  return img;
}};
Image.prototype = HTMLImageElement.prototype;
expose({{ Image, HTMLImageElement }});
"
    )
}

/// The natives of `krate_doc::editing::script`, under the names the engine's
/// layer calls them by.
const EDITING_SHIM: &str = r#"
const many = (name) => (...args) => n.editing(name, ...args);
const one = (name) => (...args) => n.editing(name, ...args)[0];
"#;

fn ranges() -> String {
    let ranges = passage(DOM, "// Ranges and the selection", "class DOMImplementation");
    let selection = passage(DOM, "class Selection {", "class DOMParser");
    format!(
        "{EDITING_SHIM}{RANGES_SHIM}\n{ranges}\n{selection}\n{RANGES_TAIL}"
    )
}

const RANGES_SHIM: &str = r#"
for (const name of ['selGet', 'placeGet', 'rangeRects', 'rangeDelete', 'rangeExtract', 'caretAt']) n[name] = many(name);
for (const name of ['selSet', 'selClear', 'selDelete', 'selModify', 'selText', 'place', 'placeSet', 'placeFree',
  'placeCompare', 'length', 'rangeText', 'rangeClone', 'replaceText', 'exec', 'execSupported', 'execEnabled',
  'execOn', 'execValue']) n[name] = one(name);
n.connected = (node) => (node.isConnected ? 1 : 0);
const mainDocId = document;
const watched = { selection: false };
"#;

const RANGES_TAIL: &str = r#"
const method = (name, value) => Object.defineProperty(Document.prototype, name, { value, writable: true, configurable: true });
method('createRange', () => new Range());
method('getSelection', () => selection);
method('execCommand', (command, ui, value) => !!n.exec(String(command), value === undefined || value === null ? '' : String(value)));
method('queryCommandSupported', (command) => !!n.execSupported(String(command)));
method('queryCommandEnabled', (command) => !!n.execEnabled(String(command)));
method('queryCommandState', (command) => !!n.execOn(String(command)));
method('queryCommandValue', (command) => n.execValue(String(command)));
method('queryCommandIndeterm', () => false);
method('caretRangeFromPoint', (x, y) => {
  const at = n.caretAt(Number(x), Number(y));
  if (at.length === 0) return null;
  const r = new Range();
  r.setStart(nodeOf(at[0]), at[1]);
  return r;
});
method('caretPositionFromPoint', (x, y) => {
  const r = document.caretRangeFromPoint(x, y);
  if (r === null) return null;
  return { offsetNode: r.startContainer, offset: r.startOffset, getClientRect: () => r.getBoundingClientRect() };
});
expose({ Range, StaticRange, Selection, getSelection: () => selection });
"#;

fn editing() -> String {
    let transfers = passage(NET, "// A file of the user", "class ClipboardItem");
    let select = passage(HTML, "// `select` comes in a task", "class HTMLInputElement");
    let events = passage(HTML, "const later = new Set();", "// An edit moved nodes");
    let index = passage(DOM, "const indexProp = ", "const liveHandler");
    let selectable = passage(HTML, "const SELECTABLE", "const DATES");
    let control = passage(HTML, "const TextControl = ", "// A value a script sets moves")
        .replace("SELECTABLE.has(this.type)", "SELECTABLE.has(kindOf(this))")
        .replace("n.setValue(this[kId], ", "putValue(this, ");
    format!("{EDITING_SHIM}{EVENTS_SHIM}\n{index}\n{transfers}\n{select}\n{events}\n{selectable}\n{control}\n{EVENTS_TAIL}")
}

const EVENTS_SHIM: &str = r#"
for (const name of ['dtTypes', 'dtEffects', 'dtItems', 'dtFile']) n[name] = many(name);
for (const name of ['dtNew', 'dtFree', 'dtGet', 'dtSet', 'dtClear', 'dtSetEffect', 'dtRemove', 'dtAddFile', 'dtImage', 'dtFileKeep']) n[name] = one(name);
n.inputFiles = many('inputFiles');
n.fileList = (files) => fileList(files);
n.dtFileBytes = (handle) => n.editing('dtFileBytes', handle);
const nodeOf = (id) => n.nodeOf(id);
const StaticRange = globalThis.StaticRange;
const isTextControl = (el) => el.localName === 'textarea' || el.localName === 'input';
// What the engine keeps beside a control is the document's here.
const stateOf = () => ({});
"#;

const EVENTS_TAIL: &str = r#"
n.onUser((o) => {
  // A transfer is a number here; `userEvent` asks for its object.
  return userEvent(o);
});
// The kind of a text control: what has none is text.
const kindOf = (el) => {
  if (el.localName === 'textarea') return 'textarea';
  if (el.localName !== 'input') return '';
  const type = (el.getAttribute('type') || '').toLowerCase();
  return ['hidden', 'checkbox', 'radio', 'file', 'submit', 'image', 'reset', 'button', 'email', 'number', 'date', 'month', 'week', 'time', 'datetime-local', 'color', 'range'].includes(type) ? type : 'text';
};
n.fieldSel = many('fieldSel');
n.setSel = one('setSel');
const putValue = (el, value) => { el.value = value; };
mixin(Element.prototype, TextControl);
// Without the forms, which have their own `files`.
const kFiles = Symbol('files');
Object.defineProperty(Element.prototype, 'files', {
  get() {
    if (this.localName !== 'input' || (this.getAttribute('type') || '').toLowerCase() !== 'file') return null;
    const s = this[kFiles] || (this[kFiles] = {});
    n.givenFiles(this, s);
    return s.files || fileList([]);
  },
  configurable: true,
});
expose({ DataTransfer, DataTransferItem, DataTransferItemList, FileList, StaticRange });
"#;

fn popovers() -> String {
    let toggles = passage(HTML, "// Popovers (the HTML standard", "// A popovertarget button");
    let rest = passage(HTML, "// A popovertarget button", "function followLink");
    let members = passage(HTML, "  get popover() {", "  get innerText() {");
    format!(
        "{EDITING_SHIM}{POPOVER_SHIM}\n{toggles}\n{rest}\nconst members = {{\n{}}};\n{POPOVER_TAIL}",
        members.replace("\n  }\n", "\n  },\n")
    )
}

const POPOVER_SHIM: &str = r#"
for (const name of ['popHideUntil', 'topLayer']) n[name] = many(name);
for (const name of ['popOpen', 'popSet', 'popAncestor', 'setPrevFocus', 'takePrevFocus', 'autofocusIn', 'isModal']) n[name] = one(name);
n.popKind = one('popKind');
n.popInvoked = (node) => { const found = n.editing('popInvoked', node); return found.length === 0 ? undefined : found; };
"#;

const POPOVER_TAIL: &str = r#"
Object.defineProperties(HTMLElement.prototype, Object.getOwnPropertyDescriptors(members));
n.onPopover((kind, target) => {
  if (kind === 'invoke') return invokePopover(target);
  if (kind === 'escape') {
    const open = n.topLayer().length > 0;
    closeWatcher();
    return open;
  }
  return lightDismiss(kind, target);
});
"#;

fn clipboard() -> String {
    let item = passage(NET, "class ClipboardItem", "class FormData");
    let board = passage(WINDOW, "const refused = ", "const navigator = ");
    format!(
        "{item}\n{board}
Object.defineProperty(navigator, 'clipboard', {{ value: clipboard, enumerable: true, configurable: true }});
expose({{ ClipboardItem }});
"
    )
}

/// The animations of scripts, the engine's whole file. Its door to the
/// document is that of the editing operations.
fn animations() -> String {
    format!(
        "{ANIMATIONS_SHIM}\n{ANIMATIONS}
n.onFrame(() => {{
  startAnimations();
  return false;
}});
expose({{
  Animation, AnimationEffect, AnimationPlaybackEvent, AnimationTimeline, CSSAnimation, CSSTransition,
  DocumentTimeline, KeyframeEffect,
}});
"
    )
}

const ANIMATIONS_SHIM: &str = r#"
n.anim = (read, numbers, strings) => n.editing(read ? 'animRead' : 'anim', ...strings, ...numbers);
"#;

/// In the order they have to run.
pub static PARTS: &[Part] = &[
    Part {
        name: "web_exception",
        triggers: &["DOMException"],
        needs: &[],
        late: &["DOMException"],
        body: exception,
    },
    Part {
        name: "web_events",
        triggers: &[
            "UIEvent", "MouseEvent", "PointerEvent", "WheelEvent", "KeyboardEvent", "InputEvent",
            "FocusEvent", "CompositionEvent", "CustomEvent", "createEvent", "initEvent",
            "clientX", "clientY", "pageX", "pageY", "offsetX", "offsetY", "screenX", "screenY",
            "movementX", "movementY", "getModifierState", "relatedTarget", "altKey", "ctrlKey",
            "metaKey", "shiftKey", "button", "buttons", "detail", "deltaX", "deltaY", "key",
            "code", "keyCode", "charCode", "which", "repeat", "isComposing", "pointerId",
            "pointerType", "isPrimary", "pressure", "inputType", "returnValue", "composed",
            "AT_TARGET", "BUBBLING_PHASE", "CAPTURING_PHASE", "Touch", "TouchList", "TouchEvent",
            "touches", "targetTouches", "changedTouches",
        ],
        needs: &[],
        late: &[
            "CustomEvent",
            "UIEvent",
            "MouseEvent",
            "PointerEvent",
            "WheelEvent",
            "DragEvent",
            "KeyboardEvent",
            "InputEvent",
            "CompositionEvent",
            "FocusEvent",
            "SubmitEvent",
            "ErrorEvent",
            "PromiseRejectionEvent",
            "PopStateEvent",
            "HashChangeEvent",
            "StorageEvent",
            "MediaQueryListEvent",
            "PageTransitionEvent",
            "ToggleEvent",
            "AnimationEvent",
            "TransitionEvent",
            "ClipboardEvent",
            "ProgressEvent",
            "MessageEvent",
            "Touch",
            "TouchList",
            "TouchEvent",
            "Event.composed",
            "Event.returnValue",
            "Event.initEvent",
        ],
        body: events,
    },
    Part {
        name: "web_rect",
        triggers: &["DOMRect", "DOMRectReadOnly", "getBoundingClientRect", "getClientRects"],
        needs: &[],
        late: &["DOMRect", "DOMRectReadOnly"],
        body: rect,
    },
    Part {
        name: "web_clone",
        triggers: &["structuredClone"],
        needs: &["web_exception"],
        late: &["structuredClone"],
        body: clone,
    },
    Part {
        name: "web_parser",
        triggers: &["DOMParser", "XMLSerializer"],
        needs: &[],
        late: &["DOMParser", "XMLSerializer"],
        body: parser,
    },
    Part {
        name: "web_svg",
        triggers: &["getTotalLength", "getPointAtLength"],
        needs: &[],
        late: &[],
        body: svg,
    },
    Part {
        name: "web_observers",
        triggers: &["IntersectionObserver", "ResizeObserver", "checkVisibility"],
        needs: &["web_rect"],
        late: &[
            "ResizeObserver",
            "IntersectionObserver",
            "Element.checkVisibility",
        ],
        body: observers,
    },
    Part {
        name: "web_mutation",
        triggers: &["MutationObserver"],
        needs: &[],
        late: &["MutationObserver"],
        body: mutation,
    },
    Part {
        name: "web_walker",
        triggers: &[
            "createTreeWalker",
            "createNodeIterator",
            "NodeFilter",
            "TreeWalker",
        ],
        needs: &["web_exception", "web_rect"],
        late: &[
            "NodeFilter",
            "TreeWalker",
            "NodeIterator",
            "Document.createTreeWalker",
            "Document.createNodeIterator",
        ],
        body: walker,
    },
    Part {
        name: "web_media",
        triggers: &["matchMedia"],
        needs: &["web_events"],
        late: &["MediaQueryList", "matchMedia"],
        body: media,
    },
    Part {
        name: "web_storage",
        triggers: &["localStorage", "sessionStorage"],
        needs: &[],
        late: &["Storage", "localStorage", "sessionStorage"],
        body: storage,
    },
    Part {
        name: "web_url",
        triggers: &["URLSearchParams", "searchParams", "new URL"],
        needs: &[],
        late: &["URL", "URLSearchParams"],
        body: url,
    },
    Part {
        name: "web_forms",
        triggers: &[
            "submit",
            "requestSubmit",
            "checkValidity",
            "reportValidity",
            "setCustomValidity",
            "validity",
            "validationMessage",
            "selectedIndex",
            "selectedOptions",
            "FormData",
            "HTMLFormElement",
            "HTMLInputElement",
            "HTMLTextAreaElement",
            "HTMLSelectElement",
            "HTMLButtonElement",
            "HTMLOptionElement",
            "HTMLLabelElement",
            "forms",
        ],
        needs: &["web_events", "web_exception", "web_url"],
        late: &[],
        body: forms,
    },
    Part {
        name: "web_image",
        triggers: &["Image", "naturalWidth", "naturalHeight", "HTMLImageElement"],
        needs: &["web_url"],
        late: &[],
        body: image,
    },
    Part {
        name: "web_encoder",
        triggers: &["TextEncoder"],
        needs: &[],
        late: &["TextEncoder"],
        body: encoder,
    },
    Part {
        name: "web_net",
        triggers: &[
            "fetch",
            "XMLHttpRequest",
            "FormData",
            "Blob",
            "Headers",
            "ReadableStream",
            "TransformStream",
            "WritableStream",
            "TextDecoder",
            "atob",
            "btoa",
            "Response",
            "Request",
        ],
        needs: &["web_exception", "web_url"],
        late: &[
            "TextDecoder",
            "TextDecoderStream",
            "TextEncoderStream",
            "btoa",
            "atob",
            "Headers",
            "Blob",
            "File",
            "FormData",
            "ReadableStream",
            "WritableStream",
            "TransformStream",
            "Request",
            "Response",
            "fetch",
            "XMLHttpRequest", "XMLHttpRequestEventTarget",
        ],
        body: net,
    },
    Part {
        name: "web_clipboard",
        triggers: &["clipboard", "ClipboardItem"],
        needs: &["web_exception", "web_net"],
        late: &["ClipboardItem", "navigator.clipboard"],
        body: clipboard,
    },
    Part {
        name: "web_ranges",
        triggers: &[
            "createRange",
            "Range",
            "StaticRange",
            "Selection",
            "getSelection",
            "execCommand",
            "queryCommandState",
            "queryCommandEnabled",
            "queryCommandValue",
            "queryCommandSupported",
            "caretRangeFromPoint",
            "caretPositionFromPoint",
            "getTargetRanges",
        ],
        needs: &["web_exception", "web_rect"],
        late: &[
            "Range",
            "StaticRange",
            "Selection",
            "getSelection",
            "Document.createRange",
            "Document.getSelection",
            "Document.execCommand",
            "Document.queryCommandSupported",
            "Document.queryCommandEnabled",
            "Document.queryCommandState",
            "Document.queryCommandValue",
            "Document.queryCommandIndeterm",
            "Document.caretRangeFromPoint",
            "Document.caretPositionFromPoint",
        ],
        body: ranges,
    },
    Part {
        name: "web_editing",
        triggers: &[
            "files",
            "setSelectionRange",
            "setRangeText",
            "selectionDirection",
            "select()",
            "clipboardData",
            "dataTransfer",
            "DataTransfer",
            "ClipboardEvent",
            "DragEvent",
            "inputType",
            "beforeinput",
            "selectionchange",
            "onselectionchange",
            "paste",
            "onpaste",
            "oncopy",
            "oncut",
            "drop",
            "ondrop",
            "dragstart",
            "dragover",
            "dragenter",
            "dragend",
        ],
        needs: &["web_events", "web_ranges", "web_net"],
        // It hears what the user does from the start.
        late: &[],
        body: editing,
    },
    Part {
        name: "web_popover",
        triggers: &[
            "popover",
            "popovertarget",
            "popoverTargetElement",
            "showPopover",
            "hidePopover",
            "togglePopover",
        ],
        needs: &["web_events", "web_exception"],
        // So does this one.
        late: &[],
        body: popovers,
    },
    Part {
        name: "web_canvas",
        triggers: &["getContext", "HTMLCanvasElement", "toDataURL"],
        needs: &[],
        late: &[],
        body: canvas,
    },
    Part {
        name: "web_dom",
        triggers: &[
            "NamedNodeMap", "Attr", "createAttribute", "getAttributeNode",
            "setAttributeNode", "getAttributeNS", "hasAttributeNS", "removeAttributeNS", 
            "shadowRoot", "webkitMatchesSelector", "moveBefore",
            "implementation", "DOMImplementation", "createEvent", "compatMode", "cookie",
            "referrer", "characterSet", "charset", "contentType", "documentURI", "doctype",
            "designMode", "styleSheets", "scrollingElement", "hasFocus", "images", "scripts",
            "links", "adoptNode", "elementFromPoint", "elementsFromPoint",
            "HTMLDocument", "lookupNamespaceURI",
            "isDefaultNamespace", "wholeText", "fonts", "currentScript", "ariaLabel", "ariaHidden", "ariaExpanded",
            "ariaSelected", "ariaChecked", "ariaDisabled", "ariaPressed", "ariaCurrent",
            "ariaControls", "ariaDescribedBy", "ariaLabelledBy", "ariaLive", "ariaModal",
            "ariaOrientation", "ariaValueNow", "ariaValueMin", "ariaValueMax", "ariaHasPopup",
            "ariaBusy", "ariaInvalid", "ariaRequired", "ariaReadOnly",
        ],
        needs: &["web_events", "web_exception"],
        late: &[],
        body: dom,
    },
    Part {
        name: "web_shadow",
        triggers: &[
            "ShadowRoot",
            "CustomElementRegistry",
            "customElements",
            "assignedSlot",
            "attachShadow",
        ],
        needs: &["web_exception"],
        late: &[
            "ShadowRoot",
            "CustomElementRegistry",
            "customElements",
            "Element.assignedSlot",
            "Element.attachShadow",
            "Text.assignedSlot",
        ],
        body: shadow,
    },
    Part {
        name: "web_crypto",
        triggers: &["crypto", "Crypto"],
        needs: &["web_exception"],
        late: &["Crypto", "crypto"],
        body: crypto,
    },
    Part {
        name: "web_window",
        triggers: &[
            "screen.width",
            "screen.height",
            "window.screen",
            "window.frames",
            "Window",
            "History",
            "Location",
            "Navigator",
            "Screen",
            "Performance",
            "alert",
            "confirm",
            "prompt",
            "opener",
            "frameElement",
            "isSecureContext",
            "crossOriginIsolated",
            "postMessage",
            "scrollBy",
            "pageXOffset",
            "pageYOffset",
            "devicePixelRatio",
            "outerWidth",
            "outerHeight",
            "screenX",
            "screenY",
            "screenLeft",
            "screenTop",
            "sendBeacon",
            "appVersion",
            "languages",
            "vendor",
            "hardwareConcurrency",
            "maxTouchPoints",
            "cookieEnabled",
            "webdriver",
            "getEntriesByType",
            "getEntriesByName",
            "window.open",
            "window.close",
            "window.focus",
            "window.blur",
            "window.name",
            "window.length",
            "window.origin",
            "window.scroll",
            "window.stop",
            "window.print",
            "window.closed",
        ],
        needs: &["web_events", "web_exception", "web_clone"],
        late: &[],
        body: window,
    },
    Part {
        name: "web_elements",
        triggers: &[
            "HTMLElement",
            "HTMLUnknownElement",
            "HTMLHtmlElement",
            "HTMLHeadElement",
            "HTMLBodyElement",
            "HTMLDivElement",
            "HTMLSpanElement",
            "HTMLParagraphElement",
            "HTMLHeadingElement",
            "HTMLPreElement",
            "HTMLQuoteElement",
            "HTMLUListElement",
            "HTMLOListElement",
            "HTMLLIElement",
            "HTMLTableElement",
            "HTMLTableRowElement",
            "HTMLTableCellElement",
            "HTMLTableSectionElement",
            "HTMLMetaElement",
            "HTMLStyleElement",
            "HTMLIFrameElement",
            "HTMLAnchorElement",
            "HTMLAreaElement",
            "HTMLLinkElement",
            "HTMLTemplateElement",
            "HTMLScriptElement",
            "HTMLMediaElement",
            "HTMLVideoElement",
            "HTMLAudioElement",
            "HTMLDetailsElement",
            "HTMLDialogElement",
            "HTMLDataListElement",
            "HTMLSlotElement",
            "assignedNodes",
            "assignedElements",
            "SVGGraphicsElement",
            "SVGSVGElement",
            "SVGTextElement",
            "SVGTextContentElement",
            "SVGTextPositioningElement",
            "getComputedTextLength",
            "MathMLElement",
            "Option",
            "draggable",
            "inert",
            "innerText",
            "outerText",
            "nonce",
            "autofocus",
            "accessKey",
            "enterKeyHint",
            "inputMode",
            "ownerSVGElement",
            "viewportElement",
            "getBBox",
            "currentTime",
            "canPlayType",
            "hreflang",
            "referrerPolicy",
            "fetchPriority",
            "crossOrigin",
            "integrity",
            "noModule",
            "srcdoc",
            "colSpan",
            "rowSpan",
            "dateTime",
            "srclang",
            "username",
            "poster",
            "playsInline",
            "autoplay",
            "muted",
            ".dir",
            "document.dir",
        ],
        needs: &[
            "web_events", "web_exception", "web_rect", "web_url", "web_forms", "web_image",
            "web_canvas", "web_svg",
        ],
        late: &[],
        body: elements,
    },
    // Last: its members have the names of those of media and streams, which
    // `provides.txt` gives to the parts before it.
    Part {
        name: "web_animations",
        triggers: &[
            "animate", "getAnimations", "Animation", "KeyframeEffect", "DocumentTimeline",
            "timeline",
        ],
        needs: &["web_exception"],
        late: &[
            "Animation",
            "AnimationEffect",
            "AnimationPlaybackEvent",
            "AnimationTimeline",
            "CSSAnimation",
            "CSSTransition",
            "DocumentTimeline",
            "KeyframeEffect",
            "Element.animate",
            "Element.getAnimations",
            "Document.getAnimations",
            "Document.timeline",
        ],
        body: animations,
    },
];

impl Part {
    /// The source of the part, a module.
    pub fn source(&self) -> String {
        shim(&(self.body)())
    }

    /// The Rust of its module, for a build that has the parts built in.
    pub fn rust(&self) -> String {
        module(&self.url(), &self.source())
    }

    /// The address its module has among the scripts of a site.
    pub fn url(&self) -> String {
        format!("krate:{}.js", self.name)
    }
}

/// The Rust of a module that imports nothing.
///
/// # Panics
/// On a construct the compiler does not have.
pub fn module(url: &str, source: &str) -> String {
    let allocator = oxc_allocator::Allocator::default();
    let parsed = oxc_parser::Parser::new(&allocator, source, oxc_span::SourceType::mjs()).parse();
    let scoping = oxc_semantic::SemanticBuilder::new()
        .build(&parsed.program)
        .semantic
        .into_scoping();
    let links = Default::default();
    let out = crate::compile::compile(&parsed.program, &scoping, source, url, &links);
    assert!(out.unsupported.is_empty(), "{url}: {:?}", out.unsupported);
    out.code
}

/// Whether `source` has `word` not as a part of a longer one.
fn has_word(source: &str, word: &str) -> bool {
    let part = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'$';
    source.match_indices(word).any(|(i, _)| {
        let b = source.as_bytes();
        (i == 0 || !part(b[i - 1])) && b.get(i + word.len()).is_none_or(|c| !part(*c))
    })
}

/// For each part the names only it has; see the test of the two DOMs.
pub const PROVIDES: &str = include_str!("provides.txt");

/// Whether a source names something that only the part `name` has.
fn names_one_of(source: &str, name: &str) -> bool {
    let found = PROVIDES.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix(' '));
    found.is_some_and(|all| all.split(' ').any(|word| has_word(source, word)))
}

/// Whether one of the members that only the part `name` gives is read or
/// written: `loop` of a media element, which no script names otherwise.
fn has_member_of(members: &std::collections::BTreeSet<String>, name: &str) -> bool {
    let found = PROVIDES
        .lines()
        .find_map(|l| l.strip_prefix(name)?.strip_prefix(".members "));
    found.is_some_and(|all| all.split(' ').any(|word| members.contains(word)))
}

/// Without `typeof customElements !== "undefined" ? customElements : null`, as
/// it is in Krate's runtime and so in every page: that is right without a
/// registry too, and does not have to bring one.
fn without_a_question(source: &str) -> std::borrow::Cow<'_, str> {
    let mut out = std::borrow::Cow::Borrowed(source);
    if has_word(source, "customElements") {
        for q in ['"', '\'', '`'] {
            for asked in [
                format!("typeof customElements<{q}u{q}?customElements:null"),
                format!("typeof customElements!=={q}undefined{q}?customElements:null"),
                format!("typeof customElements !== {q}undefined{q} ? customElements : null"),
            ] {
                if out.contains(&asked) {
                    out = out.replace(&asked, "null").into();
                }
            }
        }
    }
    out
}

/// The parts that scripts with these sources need, in the order they run.
pub fn needed<'a>(sources: impl IntoIterator<Item = &'a str>) -> Vec<&'static Part> {
    let mut wanted = std::collections::BTreeSet::new();
    for source in sources {
        let members = crate::lacks::member_names(source);
        let asks = without_a_question(source);
        for p in PARTS {
            // The registry is what `getName` and `whenDefined` are asked of.
            let named = if p.name == "web_shadow" {
                p.triggers.iter().any(|t| has_word(&asks, t))
            } else {
                p.triggers.iter().any(|t| has_word(source, t))
                    || names_one_of(source, p.name)
                    || has_member_of(&members, p.name)
            };
            if named {
                wanted.insert(p.name);
            }
        }
    }
    // A part only needs parts before it.
    for p in PARTS.iter().rev() {
        if wanted.contains(p.name) {
            wanted.extend(p.needs);
        }
    }
    PARTS.iter().filter(|p| wanted.contains(p.name)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a part puts into the window and is not named would only be there
    /// after something else of the part was used.
    #[test]
    fn a_part_that_runs_late_names_all_it_gives() {
        let mut wrong = Vec::new();
        for p in PARTS.iter().filter(|p| !p.late.is_empty()) {
            let body = (p.body)();
            let given = body.split("expose({").nth(1).expect("the names it gives");
            // Up to the end of the object: no value here has a brace in it.
            let given = given.split('}').next().unwrap_or_default();
            let given: std::collections::BTreeSet<&str> = given
                .split(',')
                .map(|n| n.split(':').next().unwrap_or_default().trim())
                .filter(|n| !n.is_empty())
                .collect();
            let named = p.late.iter().copied().filter(|n| !n.contains('.'));
            let named: std::collections::BTreeSet<&str> = named.collect();
            if given != named {
                wrong.push(format!("{}: gives {given:?}, names {named:?}", p.name));
            }
            // Members it adds to classes that are not its own.
            let direct = ["Element", "Document", "Node", "HTMLElement"]
                .map(|class| (class, format!("defineProperty({class}.prototype, '")));
            let methods = ("Document", "\nmethod('".to_string());
            for (class, adds) in direct.into_iter().chain([methods]) {
                for (i, _) in body.match_indices(&adds) {
                    let member = body[i + adds.len()..]
                        .split('\'')
                        .next()
                        .unwrap_or_default();
                    let name = format!("{class}.{member}");
                    if !p.late.contains(&name.as_str()) {
                        wrong.push(format!("{}: {name}", p.name));
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }
}
