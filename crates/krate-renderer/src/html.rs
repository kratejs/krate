//! The page's initial render as HTML, with the markers hydration adopts.
//!
//! Hydration renders the page's components again as virtual nodes and
//! binds them to this markup in document order (see the `hydrateRoot`
//! client helper and the runtime's `adoptValue`), so most of the page
//! needs no markers at all. Two structures do:
//!
//! - lists: `<!--k:ID-->` ... `<!--/k:ID-->` around a `.map()` child, and
//!   `<!--k:ID:KEY-->` ... `<!--/k:ID:KEY-->` around each row, where KEY is
//!   `$` followed by the row's key, or its index for rows without one.
//!   The runtime's keyed list adopts server rows by key from these.
//! - islands: `<!--k:ID-->` ... `<!--/k:ID-->` around a component that
//!   hydrates on its own.
//!
//! The rest follows React's server rules as krate-ir lowered them: escaped
//! text and attributes, void and raw-text elements, the leading newline of
//! `<pre>`/`<textarea>` and `dangerouslySetInnerHTML`. Markers are never
//! written inside text-only elements, where they would become text.

use krate_diag::escape::html as escape;
use krate_ir::dom;
use krate_ir::ir::*;

/// Options for [`render`].
#[derive(Clone, Copy, Debug, Default)]
pub struct HtmlOptions {
    /// Writes island boundary markers.
    pub islands: bool,
}

/// The page's initial render.
pub fn render_page(page: &PageIr<'_>, opts: HtmlOptions) -> String {
    render(page.root, opts)
}

/// Renders nodes.
pub fn render(nodes: Nodes<'_>, opts: HtmlOptions) -> String {
    render_with(nodes, opts, &|_| None)
}

/// The markup that stands for a component of another module: an island's
/// host element (with its server-rendered content), or None to write
/// nothing (the client renders it).
pub type ExternalHtml<'f> = &'f dyn Fn(&External<'_>) -> Option<String>;

/// The markup of a built-in tag (`<Image>`, `<Icon>`, ...) that a later
/// stage finished, or None to write the tag's own render.
pub type BuiltinHtml<'f> = &'f dyn Fn(&Builtin<'_>) -> Option<String>;

/// What a render asks its caller for.
#[derive(Clone, Copy)]
pub struct Hooks<'f> {
    pub external: ExternalHtml<'f>,
    pub builtin: BuiltinHtml<'f>,
}

impl Default for Hooks<'_> {
    fn default() -> Self {
        Hooks {
            external: &|_| None,
            builtin: &|_| None,
        }
    }
}

/// [`render_page`], with the markup of external components from `external`.
pub fn render_page_with(
    page: &PageIr<'_>,
    opts: HtmlOptions,
    external: ExternalHtml<'_>,
) -> String {
    render_hooks(
        page.root,
        opts,
        Hooks {
            external,
            ..Hooks::default()
        },
    )
}

/// Renders nodes, asking `hooks` for external components and finished
/// built-in tags.
pub fn render_hooks(nodes: Nodes<'_>, opts: HtmlOptions, hooks: Hooks<'_>) -> String {
    let mut w = Writer {
        out: String::new(),
        opts,
        text_only: 0,
        hooks,
    };
    w.nodes(nodes, Raw::No);
    w.out
}

fn render_with(nodes: Nodes<'_>, opts: HtmlOptions, external: ExternalHtml<'_>) -> String {
    render_hooks(
        nodes,
        opts,
        Hooks {
            external,
            ..Hooks::default()
        },
    )
}

/// The marker key of a list row: `$` + its key, or its index.
pub fn row_key(key: Option<&str>, index: usize) -> String {
    match key {
        Some(k) => format!("${}", encode_key(k)),
        None => index.to_string(),
    }
}

/// Percent-encodes what cannot appear in a comment marker (the runtime
/// decodes keys with decodeURIComponent).
fn encode_key(k: &str) -> String {
    let mut out = String::with_capacity(k.len());
    for c in k.chars() {
        match c {
            '%' | '-' | '>' | '<' | '!' => {
                let mut buf = [0u8; 4];
                for b in c.encode_utf8(&mut buf).bytes() {
                    out.push_str(&format!("%{b:02X}"));
                }
            }
            _ => out.push(c),
        }
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Raw {
    No,
    Script,
    Style,
}

struct Writer<'f> {
    out: String,
    opts: HtmlOptions,
    text_only: u32,
    hooks: Hooks<'f>,
}

impl Writer<'_> {
    fn marker(&mut self, value: &str) {
        if self.text_only == 0 {
            self.out.push_str("<!--");
            self.out.push_str(value);
            self.out.push_str("-->");
        }
    }

    fn text(&mut self, t: &str, raw: Raw) {
        match raw {
            Raw::No => self.out.push_str(&escape(t)),
            Raw::Script => self.out.push_str(&dom::script_text(t)),
            Raw::Style => self.out.push_str(&dom::style_text(t)),
        }
    }

    fn nodes(&mut self, nodes: Nodes<'_>, raw: Raw) {
        for n in nodes {
            self.node(n, raw);
        }
    }

    fn node(&mut self, n: &Node<'_>, raw: Raw) {
        match n {
            Node::Element(e) => self.element(e),
            Node::Text(t) => self.text(t, raw),
            Node::DynText(d) => {
                if let Initial::Known(t) = d.initial {
                    self.text(t, raw);
                }
            }
            Node::DynChild(d) => {
                if let Initial::Known(c) = d.initial {
                    self.nodes(c, raw);
                }
            }
            Node::Cond(c) => self.nodes(c.initial, raw),
            Node::List(l) => {
                let id = l.region.slot.to_string();
                self.marker(&format!("k:{id}"));
                if let Initial::Known(items) = l.items {
                    for (i, it) in items.iter().enumerate() {
                        let key = row_key(it.key, i);
                        self.marker(&format!("k:{id}:{key}"));
                        self.nodes(it.nodes, raw);
                        self.marker(&format!("/k:{id}:{key}"));
                    }
                }
                self.marker(&format!("/k:{id}"));
            }
            Node::Component(i) => match i.boundary {
                Some(b) if self.opts.islands && b.kind == BoundaryKind::Island => {
                    self.marker(&format!("k:{}", b.slot));
                    self.nodes(i.body, raw);
                    self.marker(&format!("/k:{}", b.slot));
                }
                _ => self.nodes(i.body, raw),
            },
            Node::Slot(s) => self.nodes(s.nodes, raw),
            Node::Builtin(b) if b.kind == BuiltinKind::Suspense => {
                let side = if b.fallback.is_empty() {
                    "content"
                } else {
                    "fallback"
                };
                self.marker(&format!("k:{}:{side}", b.slot));
                self.nodes(b.render, raw);
                self.marker(&format!("/k:{}:{side}", b.slot));
            }
            Node::Builtin(b) => match (self.text_only == 0)
                .then(|| (self.hooks.builtin)(b))
                .flatten()
            {
                Some(html) => self.out.push_str(&html),
                None => self.nodes(b.render, raw),
            },
            Node::External(x) => {
                if self.text_only == 0
                    && let Some(html) = (self.hooks.external)(x)
                {
                    self.out.push_str(&html);
                }
            }
        }
    }

    fn element(&mut self, e: &Element<'_>) {
        self.out.push('<');
        self.out.push_str(e.tag);
        for a in e.attrs {
            let v = match a.value {
                AttrValue::Static(v) => Some(v),
                AttrValue::Dynamic(d) => d.initial.known().flatten(),
            };
            if let Some(v) = v {
                self.out.push(' ');
                self.out.push_str(a.name);
                self.out.push_str("=\"");
                self.out.push_str(&escape(v));
                self.out.push('"');
            }
        }
        let children = match e.content {
            Content::Void => {
                self.out.push_str("/>");
                return;
            }
            Content::Children(c) => c,
            Content::InnerHtml(h) => {
                self.out.push('>');
                let html = match h {
                    InnerHtml::Static(s) => Some(s),
                    InnerHtml::Dynamic { initial, .. } => initial,
                };
                if let Some(h) = html {
                    if dom::drops_leading_newline(e.tag) && h.starts_with('\n') {
                        self.out.push('\n');
                    }
                    self.out.push_str(h);
                }
                self.end(e.tag);
                return;
            }
        };
        self.out.push('>');
        if dom::drops_leading_newline(e.tag) && starts_with_newline(children) {
            self.out.push('\n');
        }
        let raw = match e.tag {
            "script" => Raw::Script,
            "style" => Raw::Style,
            _ => Raw::No,
        };
        let text_only = dom::is_text_only(e.tag);
        self.text_only += u32::from(text_only);
        self.nodes(children, raw);
        self.text_only -= u32::from(text_only);
        self.end(e.tag);
    }

    fn end(&mut self, tag: &str) {
        self.out.push_str("</");
        self.out.push_str(tag);
        self.out.push('>');
    }
}

fn starts_with_newline(children: Nodes<'_>) -> bool {
    match children {
        [Node::Text(t)] => t.starts_with('\n'),
        [Node::DynText(d)] => matches!(d.initial, Initial::Known(t) if t.starts_with('\n')),
        _ => false,
    }
}
