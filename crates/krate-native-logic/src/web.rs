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
const WINDOW: &str = include_str!("../../krate-script/src/js/40-window.js");
const NET: &str = include_str!("../../krate-script/src/js/50-net.js");

#[derive(Debug)]
pub struct Part {
    /// Also the name of its module and crate.
    pub name: &'static str,
    /// A script that has one of these gets the part.
    triggers: &'static [&'static str],
    /// Parts that have to run before it.
    needs: &'static [&'static str],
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

/// What the passages stand on.
const SHIM: &str = r#"
const n = globalThis[Symbol.for('krate.native')];
// The runtime has neither; what would be freed by them lives as long as the page.
const FinalizationRegistry = class { register() {} unregister() {} };
const WeakRef = class { constructor(value) { this.value = value; } deref() { return this.value; } };
const kId = Symbol('node');
Object.defineProperty(Node.prototype, kId, { get() { return this; }, configurable: true });
const kLocal = Symbol('local');
Object.defineProperty(Node.prototype, kLocal, { get() { return this.localName; }, configurable: true });
const reportError = (e) => n.report(e);
const domError = (name, message) => new DOMException(message, name);
const documentTarget = document;
const windowTarget = globalThis;
const dispatch = (target, ev) => target.dispatchEvent(ev);
const queueTask = (fn) => n.queueTask(fn);
const wrap = (node) => node;
const insertNode = (parent, node, ref) => parent.insertBefore(node, ref);
const removeNode = (node) => node.remove();
function mixin(proto, source) {
  Object.defineProperties(proto, Object.getOwnPropertyDescriptors(source));
}
const expose = (values) => {
  for (const name of Object.keys(values)) {
    Object.defineProperty(globalThis, name, { value: values[name], writable: true, configurable: true });
  }
};
const checkNode = (v, what) => {
  if (v === null || v === undefined || v[kId] === undefined) {
    throw new TypeError(`Failed to execute '${what}' on 'Node': parameter 1 is not of type 'Node'.`);
  }
  return v;
};
"#;

fn exception() -> String {
    passage(CORE, "class DOMException", "// Events.") + "expose({ DOMException });\n"
}

fn rect() -> String {
    passage(DOM, "class DOMRect", "function stateOf") + "expose({ DOMRect });\n"
}

fn observers() -> String {
    passage(
        WINDOW,
        "// Observers that need layout",
        "// Computed style",
    ) + r#"
n.onFrame(() => {
  let ran = false;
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
    let body = passage(DOM, "// MutationObserver bookkeeping", "// A script element starts");
    body + r#"
n.onMutation((type, target, added, removed, previousSibling, nextSibling, attributeName, oldValue) => {
  if (moCount === 0) return;
  moQueue(target, moRecord(type, target, { addedNodes: added, removedNodes: removed, previousSibling, nextSibling, attributeName, oldValue }));
});
expose({ MutationObserver });
"#
}

fn walker() -> String {
    let walkers = passage(DOM, "// Tree walking", "// Ranges and the selection");
    let body = walkers + include_str!("web_range.js");
    body + r#"
const method = (name, value) => Object.defineProperty(Document.prototype, name, { value, writable: true, configurable: true });
method('createTreeWalker', (root, show, filter) => new TreeWalker(root, show, filter));
method('createNodeIterator', (root, show, filter) => new NodeIterator(root, show, filter));
method('createRange', () => new Range());
expose({ NodeFilter, TreeWalker, NodeIterator, Range });
"#
}

fn media() -> String {
    let body = passage(WINDOW, "// Media queries", "function viewportScrolled");
    "class MediaQueryListEvent extends Event {
  constructor(type, init) { super(type, init); this.media = init.media; this.matches = init.matches; }
}
const defineHandlers = (proto, names) => {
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
expose({ MediaQueryList, MediaQueryListEvent, matchMedia: (q) => new MediaQueryList(q) });
"
}

fn storage() -> String {
    passage(WINDOW, "// Storage.", "// Media queries") + "expose({ Storage, localStorage, sessionStorage });\n"
}

fn url() -> String {
    passage(WINDOW, "// URL, parsed", "// Location and history") + "expose({ URL, URLSearchParams });\n"
}

fn net() -> String {
    // Files of the user and what is dragged are not here yet.
    let body = passage(NET, "// Text encoding", "class UserFile")
        + &passage(NET, "class FormData", "");
    // Forms come with their own part; without it a `FormData` starts empty.
    "const defineHandlers = () => {};
if (!String.prototype.toWellFormed) {
  // The runtime's text is well formed where it leaves it.
  Object.defineProperty(String.prototype, 'toWellFormed', { value() { return String(this); }, writable: true, configurable: true });
}
const formEntries = (form, submitter) => globalThis[Symbol.for('krate.formEntries')]?.(form, submitter) ?? [];
"
    .to_string()
        + &body
        + "n.onAnswer(fetchEvent);
expose({ TextEncoder, TextDecoder, TextDecoderStream, TextEncoderStream, btoa, atob, Headers, Blob, File, FormData, ReadableStream, WritableStream, TransformStream, Request, Response, fetch, XMLHttpRequest });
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
    format!(
        "{FORMS_SHIM}\n{collections}\n{state}\n{reflect}\n{controls}\n{FORMS_TAIL}"
    )
}

/// The natives of form controls take the node itself.
const FORMS_SHIM: &str = r#"
const define = (names, cls) => {
  for (const name of names.split(' ')) n.define(name, cls);
  return cls;
};
class SubmitEvent extends Event {
  constructor(type, init) {
    super(type, init);
    Object.defineProperty(this, 'submitter', { value: (init && init.submitter) || null });
  }
}
const kState = Symbol('state');
// The selection is not told to scripts yet.
const watched = { selection: false };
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
  SubmitEvent, HTMLInputElement, HTMLTextAreaElement, HTMLButtonElement, HTMLOptionElement,
  HTMLSelectElement, HTMLLabelElement, HTMLFieldSetElement, HTMLFormElement,
});
"#;

fn clone() -> String {
    passage(WINDOW, "// Structured clone", "// The navigation timing entry")
        + "expose({ structuredClone });\n"
}

fn parser() -> String {
    passage(DOM, "class DOMParser", "class XMLSerializer")
        .replace("n.parseDocument(", "n.parseDocument(")
        + "expose({ DOMParser });\n"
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

/// In the order they have to run.
pub static PARTS: &[Part] = &[
    Part {
        name: "web_exception",
        triggers: &["DOMException"],
        needs: &[],
        body: exception,
    },
    Part {
        name: "web_rect",
        triggers: &["DOMRect"],
        needs: &[],
        body: rect,
    },
    Part {
        name: "web_clone",
        triggers: &["structuredClone"],
        needs: &["web_exception"],
        body: clone,
    },
    Part {
        name: "web_parser",
        triggers: &["DOMParser"],
        needs: &[],
        body: parser,
    },
    Part {
        name: "web_svg",
        triggers: &["getTotalLength", "getPointAtLength"],
        needs: &[],
        body: svg,
    },
    Part {
        name: "web_observers",
        triggers: &["IntersectionObserver", "ResizeObserver", "checkVisibility"],
        needs: &["web_rect"],
        body: observers,
    },
    Part {
        name: "web_mutation",
        triggers: &["MutationObserver"],
        needs: &[],
        body: mutation,
    },
    Part {
        name: "web_walker",
        triggers: &[
            "createTreeWalker",
            "createNodeIterator",
            "createRange",
            "NodeFilter",
            "TreeWalker",
        ],
        needs: &["web_exception", "web_rect"],
        body: walker,
    },
    Part {
        name: "web_media",
        triggers: &["matchMedia"],
        needs: &[],
        body: media,
    },
    Part {
        name: "web_storage",
        triggers: &["localStorage", "sessionStorage"],
        needs: &[],
        body: storage,
    },
    Part {
        name: "web_url",
        triggers: &["URLSearchParams", "searchParams", "new URL"],
        needs: &[],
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
        needs: &["web_exception", "web_url"],
        body: forms,
    },
    Part {
        name: "web_image",
        triggers: &[
            "Image",
            "naturalWidth",
            "naturalHeight",
            "HTMLImageElement",
        ],
        needs: &["web_url"],
        body: image,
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
            "TextEncoder",
            "atob",
            "btoa",
            "Response",
            "Request",
        ],
        needs: &["web_exception", "web_url"],
        body: net,
    },
    Part {
        name: "web_clipboard",
        triggers: &["clipboard", "ClipboardItem"],
        needs: &["web_exception", "web_net"],
        body: clipboard,
    },
    Part {
        name: "web_canvas",
        triggers: &["getContext", "HTMLCanvasElement", "toDataURL"],
        needs: &[],
        body: canvas,
    },
];

impl Part {
    /// The source of the part, a module.
    pub fn source(&self) -> String {
        format!("{SHIM}\n{}", (self.body)())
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

/// The parts that scripts with these sources need, in the order they run.
pub fn needed<'a>(sources: impl IntoIterator<Item = &'a str>) -> Vec<&'static Part> {
    let mut wanted = std::collections::BTreeSet::new();
    for source in sources {
        for p in PARTS {
            if p.triggers.iter().any(|t| has_word(source, t)) {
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
