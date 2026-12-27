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
    /// Writes runtime components as holes the server renders per request:
    /// `<!--krate:hole:rSLOT-->` + the build-time render +
    /// `<!--/krate:hole:rSLOT-->`, or with `:defer` and the `<Suspense>`
    /// fallback inside a Suspense boundary.
    pub runtime_holes: bool,
    /// Writes the markup an external component captures
    /// ([`External::slots`]) after what [`Hooks::external`] gave for it,
    /// each between [`SLOT_OPEN`]`N:ID-->` and [`slot_close`]: the caller
    /// moves it into the component's own render.
    pub island_slots: bool,
    /// Dev builds only: marks component instances for the component
    /// inspector (see [`crate::devmarks`]).
    pub dev_inspect: bool,
}

/// Starts the markup of a slot ([`HtmlOptions::island_slots`]).
pub const SLOT_OPEN: &str = "<!--krate:slot:";

/// Ends the markup of the slot numbered `n`.
pub fn slot_close(n: &str) -> String {
    format!("<!--/krate:slot:{n}-->")
}

/// A runtime component written as a hole.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RuntimeHole {
    pub id: String,
    /// The module that defines the component.
    pub module: String,
    /// Its export ("default" or the name), when it has one.
    pub export: Option<String>,
    /// The props as JavaScript source, when they can be serialized.
    pub props_js: Option<String>,
    pub has_children: bool,
    /// Inside `<Suspense>`: streamed in after the first flush.
    pub defer: bool,
}

impl RuntimeHole {
    /// Whether the server can render it on its own (else the whole page
    /// renders per request).
    pub fn standalone(&self) -> bool {
        self.export.is_some() && self.props_js.is_some() && !self.has_children
    }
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
    /// The error boundaries around the page, outermost first, each as the
    /// number of layouts around it: what is inside one is written between
    /// [`error_open`] and [`ERROR_CLOSE`] (by [`render_document_parts`]).
    pub errors: &'f [usize],
}

/// Ends the content of an error boundary.
pub const ERROR_CLOSE: &str = "<!--/krate:error-->";

/// Starts the content of the page's error boundary `n`.
pub fn error_open(n: usize) -> String {
    format!("<!--krate:error:{n}-->")
}

impl Default for Hooks<'_> {
    fn default() -> Self {
        Hooks {
            external: &|_| None,
            builtin: &|_| None,
            errors: &[],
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
    write_nodes(nodes, opts, hooks, None)
}

/// Render document metadata into the head and leave positional markers in the body.
pub fn render_document(
    nodes: Nodes<'_>,
    opts: HtmlOptions,
    hooks: Hooks<'_>,
    head: &mut String,
) -> String {
    write_nodes(nodes, opts, hooks, Some(head))
}

/// Head content by owner: what the page renders (with the components it
/// calls) and what each layout renders, so a document can let the page's
/// tags win.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HeadParts {
    /// `parts[0]` is the page's; `parts[1..]` its layouts', innermost
    /// first. Each holds hoisted `<title>`, `<meta>` and `<link>` elements
    /// and `<Head>` content in document order.
    pub parts: Vec<String>,
    /// Runtime components written as holes ([`HtmlOptions::runtime_holes`]).
    pub holes: Vec<RuntimeHole>,
    /// The bytes of the output the page's own instance wrote (inside its
    /// layouts), when it rendered once.
    pub page_range: Option<std::ops::Range<usize>>,
}

/// [`render_document`] with the head content split by owner. `page` is the
/// page's instance ([`krate_ir::ir::PageIr::page`]) and `layouts` the
/// number of layouts around it. `<Head>` content is rendered in place of
/// the tag (into its owner's part), hoisted elements as by
/// [`render_document`].
pub fn render_document_parts(
    nodes: Nodes<'_>,
    opts: HtmlOptions,
    hooks: Hooks<'_>,
    page: Option<krate_ir::ir::InstanceId>,
    layouts: usize,
) -> (String, HeadParts) {
    let mut w = Writer::new(opts, hooks, None);
    w.owners = Some(Owners {
        parts: vec![String::new(); layouts + 1],
        page,
        layouts,
        depth: 0,
        owner: layouts,
        page_range: None,
        page_renders: 0,
    });
    w.nodes(nodes, Raw::No);
    let (parts, page_range) = w
        .owners
        .take()
        .map(|o| (o.parts, o.page_range.filter(|_| o.page_renders == 1)))
        .unwrap_or_default();
    let holes = std::mem::take(&mut w.holes);
    (
        w.out,
        HeadParts {
            parts,
            holes,
            page_range,
        },
    )
}

fn write_nodes(
    nodes: Nodes<'_>,
    opts: HtmlOptions,
    hooks: Hooks<'_>,
    head: Option<&mut String>,
) -> String {
    let mut w = Writer::new(opts, hooks, head);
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
            '%' | '-' | '>' | '<' | '!' | '\0' | '\r' => {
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

struct Writer<'f, 'h> {
    head: Option<&'h mut String>,
    /// Head content split by owner ([`render_document_parts`]).
    owners: Option<Owners>,
    /// The bytes of hoisted elements so far: the next one's id.
    hoisted: usize,
    foreign: usize,
    out: String,
    opts: HtmlOptions,
    text_only: u32,
    hooks: Hooks<'f>,
    /// Rendered fallbacks of the `<Suspense>` boundaries entered.
    suspense: Vec<String>,
    holes: Vec<RuntimeHole>,
    /// The slots written so far.
    slots: usize,
    /// Dev inspector: the keys of the instances being written, outermost
    /// first.
    dev_stack: Vec<String>,
}

/// Which part of the head the content being rendered belongs to.
struct Owners {
    parts: Vec<String>,
    page: Option<krate_ir::ir::InstanceId>,
    layouts: usize,
    /// Layout instances entered.
    depth: usize,
    /// The current part.
    owner: usize,
    /// Where the page instance's output is, and how often it rendered.
    page_range: Option<std::ops::Range<usize>>,
    page_renders: usize,
}

impl<'f, 'h> Writer<'f, 'h> {
    fn new(opts: HtmlOptions, hooks: Hooks<'f>, head: Option<&'h mut String>) -> Self {
        Writer {
            hoisted: head.as_ref().map_or(0, |h| h.len()),
            head,
            owners: None,
            foreign: 0,
            out: String::new(),
            opts,
            text_only: 0,
            hooks,
            suspense: Vec::new(),
            holes: Vec::new(),
            slots: 0,
            dev_stack: Vec::new(),
        }
    }

    /// Renders an instance's body between the marks of the error
    /// boundaries it is the content of.
    fn owned(&mut self, i: &krate_ir::ir::Instance<'_>, f: impl FnOnce(&mut Self)) {
        let around = self.owners.as_ref().and_then(|o| {
            if o.page == Some(i.id) {
                Some(o.layouts)
            } else {
                (i.layout && o.owner != 0).then_some(o.depth)
            }
        });
        let errors = self.hooks.errors;
        let own = || (0..errors.len()).filter(|&n| Some(errors[n]) == around);
        for n in own() {
            self.out.push_str(&error_open(n));
        }
        self.owned_body(i, f);
        for _ in own() {
            self.out.push_str(ERROR_CLOSE);
        }
    }

    /// Renders an instance's body with the head owner it sets, and with
    /// the marks of a dev build on its output: the inspector's and the
    /// instance's call site.
    fn owned_body(&mut self, i: &krate_ir::ir::Instance<'_>, f: impl FnOnce(&mut Self)) {
        if !self.opts.dev_inspect && i.call.is_empty() || self.text_only > 0 {
            return self.owned_head(i, f);
        }
        let inspected = self.opts.dev_inspect.then(|| {
            crate::devmarks::DevComponent::of(i, self.dev_stack.last().map(String::as_str))
        });
        if let Some(c) = &inspected {
            self.dev_stack.push(c.key.clone());
        }
        let start = self.out.len();
        self.owned_head(i, f);
        if inspected.is_some() {
            self.dev_stack.pop();
        }
        let old_len = self.out.len();
        let mut marked = crate::devmarks::mark_call(&self.out[start..], i.call);
        if let Some(c) = &inspected {
            marked = crate::devmarks::mark_roots(&marked, &c.encode());
        }
        let delta = marked.len() as isize - (old_len - start) as isize;
        self.out.truncate(start);
        self.out.push_str(&marked);
        if let Some(o) = self.owners.as_mut() {
            if o.page == Some(i.id) {
                o.page_range = Some(start..self.out.len());
            } else if delta != 0
                && let Some(r) = &mut o.page_range
                && r.start >= start
            {
                r.start = (r.start as isize + delta) as usize;
                r.end = (r.end as isize + delta) as usize;
            }
        }
    }

    fn owned_head(&mut self, i: &krate_ir::ir::Instance<'_>, f: impl FnOnce(&mut Self)) {
        let Some(o) = self.owners.as_mut() else {
            return f(self);
        };
        let saved = (o.depth, o.owner);
        let is_page = o.page == Some(i.id);
        if is_page {
            o.owner = 0;
        } else if i.layout && o.owner != 0 {
            o.depth += 1;
            o.owner = o.layouts.saturating_sub(o.depth - 1).max(1).min(o.layouts);
        }
        let start = self.out.len();
        f(self);
        let end = self.out.len();
        if let Some(o) = self.owners.as_mut() {
            (o.depth, o.owner) = saved;
            if is_page {
                o.page_range = Some(start..end);
                o.page_renders += 1;
            }
        }
    }

    /// Where a hoisted element goes, if anywhere.
    fn hoist_sink(&mut self) -> Option<&mut String> {
        match &mut self.owners {
            Some(o) => o.parts.get_mut(o.owner),
            None => self.head.as_deref_mut(),
        }
    }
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
            Node::Element(e) => {
                let foreign = usize::from(matches!(e.tag, "svg" | "math" | "noscript"));
                self.foreign += foreign;
                if self.foreign == 0 && e.hoistable && self.hoist_sink().is_some() {
                    let id = self.hoisted;
                    let start = self.out.len();
                    self.element(e);
                    let mut tag = self.out.split_off(start);
                    tag.insert_str(1 + e.tag.len(), &format!(" data-khead=\"{id}\""));
                    self.hoisted += tag.len();
                    if let Some(sink) = self.hoist_sink() {
                        sink.push_str(&tag);
                    }
                    self.out.push_str(&format!("<!--krate-head:{id}-->"));
                } else {
                    self.element(e);
                }
                self.foreign -= foreign;
            }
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
                let mut id = l.region.slot.to_string();
                // Rows that are one element each need no markers: the
                // runtime takes their keys from the items (`;1`).
                if let Initial::Known(items) = l.items
                    && !items.is_empty()
                    && self.text_only == 0
                    && items.iter().all(|it| single_element(it.nodes))
                {
                    id.push_str(";1");
                    self.marker(&format!("k:{id}"));
                    for it in items {
                        self.nodes(it.nodes, raw);
                    }
                    self.marker(&format!("/k:{id}"));
                    return;
                }
                self.marker(&format!("k:{id}"));
                if let Initial::Known(items) = l.items {
                    let mut occurrences = std::collections::HashMap::new();
                    for (i, it) in items.iter().enumerate() {
                        let mut key = row_key(it.key, i);
                        // Match the duplicate namespace in runtime list reconciliation.
                        if let Some(raw) = it.key {
                            let count = occurrences.entry(raw).or_insert(0usize);
                            if *count > 0 {
                                key = format!("!{count}:{key}");
                            }
                            *count += 1;
                        }
                        self.marker(&format!("k:{id}:{key}"));
                        self.nodes(it.nodes, raw);
                        self.marker(&format!("/k:{id}:{key}"));
                    }
                }
                self.marker(&format!("/k:{id}"));
            }
            Node::Component(i) => match i.boundary {
                Some(b)
                    if self.opts.runtime_holes
                        && b.kind == BoundaryKind::Runtime
                        && self.text_only == 0 =>
                {
                    let id = format!("r{}", b.slot);
                    let defer = self.suspense.last().cloned();
                    self.holes.push(RuntimeHole {
                        id: id.clone(),
                        module: b.module.to_owned(),
                        export: b.export.map(str::to_owned),
                        props_js: b.props_js.map(str::to_owned),
                        has_children: b.has_children,
                        defer: defer.is_some(),
                    });
                    match defer {
                        Some(fallback) => {
                            self.out.push_str(&format!("<!--krate:hole:{id}:defer-->"));
                            self.out.push_str(&fallback);
                        }
                        None => {
                            self.out.push_str(&format!("<!--krate:hole:{id}-->"));
                            if self.opts.dev_inspect {
                                // A runtime component has no element at
                                // build time: it renders per request.
                                let mut c = crate::devmarks::DevComponent::of(
                                    i,
                                    self.dev_stack.last().map(String::as_str),
                                );
                                c.region = id.clone();
                                self.out.push_str(&c.comment());
                            }
                            self.owned_head(i, |w| w.nodes(i.body, raw));
                        }
                    }
                    self.out.push_str(&format!("<!--/krate:hole:{id}-->"));
                }
                Some(b) if self.opts.islands && b.kind == BoundaryKind::Island => {
                    self.marker(&format!("k:{}", b.slot));
                    self.owned(i, |w| w.nodes(i.body, raw));
                    self.marker(&format!("/k:{}", b.slot));
                }
                _ => {
                    match i.recovery {
                        Some(BoundaryState::Recovered) => self.marker("krate-catch:retry"),
                        Some(BoundaryState::Healthy) => self.marker("krate-catch:"),
                        None => {}
                    }
                    self.owned(i, |w| w.nodes(i.body, raw));
                    if matches!(i.recovery, Some(BoundaryState::Recovered)) {
                        self.marker("/krate-catch");
                    }
                }
            },
            Node::Slot(s) => self.nodes(s.nodes, raw),
            Node::Builtin(b) if b.kind == BuiltinKind::Suspense => {
                if self.opts.runtime_holes && b.runtime {
                    // The content renders, its runtime components as
                    // deferred holes showing the fallback until they stream in.
                    self.marker(&format!("k:{}:content", b.slot));
                    let saved = std::mem::take(&mut self.out);
                    self.nodes(b.fallback, raw);
                    let fallback = std::mem::replace(&mut self.out, saved);
                    self.suspense.push(fallback);
                    self.nodes(b.children, raw);
                    self.suspense.pop();
                    self.marker(&format!("/k:{}:content", b.slot));
                } else {
                    let side = if b.suspended { "fallback" } else { "content" };
                    self.marker(&format!("k:{}:{side}", b.slot));
                    self.nodes(b.render, raw);
                    self.marker(&format!("/k:{}:{side}", b.slot));
                }
            }
            Node::Builtin(b) if b.kind == BuiltinKind::Head && self.owners.is_some() => {
                // `<Head>` content goes to its owner's part as it is (not
                // hoisted again).
                let saved_out = std::mem::take(&mut self.out);
                let saved_owners = self.owners.take();
                self.nodes(b.children, raw);
                self.owners = saved_owners;
                let html = std::mem::replace(&mut self.out, saved_out);
                if let Some(sink) = self.hoist_sink() {
                    sink.push_str(&html);
                }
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
                    if self.opts.island_slots {
                        for (id, nodes) in x.slots {
                            let n = self.slots.to_string();
                            self.slots += 1;
                            self.out.push_str(&format!("{SLOT_OPEN}{n}:{id}-->"));
                            self.nodes(nodes, raw);
                            self.out.push_str(&slot_close(&n));
                        }
                    }
                }
            }
            Node::Portal(p) => {
                self.out.push_str(&krate_ir::html::portal_open(p));
                self.nodes(p.children, raw);
                self.out.push_str("</template>");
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
        let content_start = self.out.len();
        let raw = match e.tag {
            "script" => Raw::Script,
            "style" => Raw::Style,
            _ => Raw::No,
        };
        let text_only = dom::is_text_only(e.tag);
        self.text_only += u32::from(text_only);
        self.nodes(children, raw);
        self.text_only -= u32::from(text_only);
        // HTML strips one leading LF even when several children emitted the text.
        if dom::drops_leading_newline(e.tag) && self.out[content_start..].starts_with('\n') {
            self.out.insert(content_start, '\n');
        }
        self.end(e.tag);
    }

    fn end(&mut self, tag: &str) {
        self.out.push_str("</");
        self.out.push_str(tag);
        self.out.push('>');
    }
}

/// Whether nodes render as exactly one element (no text or comment beside
/// it, no markers of their own around it).
fn single_element(nodes: Nodes<'_>) -> bool {
    match nodes {
        [Node::Element(_)] => true,
        [Node::Component(i)] => i.boundary.is_none() && single_element(i.body),
        [Node::Slot(s)] => single_element(s.nodes),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::row_key;

    #[test]
    fn pre_preserves_newline_before_dynamic_siblings() {
        let page = crate::PageSource {
            path: "page.tsx".into(),
            source: include_str!("../tests/fixtures/review/adoption_boundaries.tsx").into(),
        };
        let html = crate::render_page(&krate_ir::IrContext::default(), &page).html;
        assert!(html.contains("<pre>\n\n b  </pre>"), "{html}");
    }

    #[test]
    fn comment_keys_survive_html_input_preprocessing() {
        assert_eq!(
            row_key(Some("a\0b\r\n%00--!"), 0),
            "$a%00b%0D\n%2500%2D%2D%21"
        );
    }
}
