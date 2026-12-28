//! Static HTML for the IR's initial render, as React's
//! renderToStaticMarkup writes it.
//!
//! The lowering already applied React's prop rules, so this writes what
//! the IR says: escaped text and attribute values, void elements,
//! raw-text `<script>` and `<style>` content, `dangerouslySetInnerHTML`
//! and the leading newline of `<pre>`, `<listing>` and `<textarea>`.
//! Adjacent text nodes are written back to back (React separates them
//! with `<!-- -->` only when streaming).
//!
//! With [`RenderOptions::markers`], dynamic regions are wrapped in
//! `<!--k:sN-->` / `<!--/k:sN-->` comments and elements with dynamic
//! attributes or bindings carry `data-k="sN"`, which is what hydration
//! (Stage 5) anchors to.

use krate_diag::escape::html as escape;

use crate::dom;
use crate::ir::*;

/// Options for [`render`].
#[derive(Clone, Copy, Debug, Default)]
pub struct RenderOptions {
    /// Writes hydration markers around dynamic regions.
    pub markers: bool,
}

/// The page's initial render.
pub fn render_page(page: &PageIr<'_>, opts: RenderOptions) -> String {
    render(page.root, opts)
}

/// Renders nodes.
pub fn render(nodes: Nodes<'_>, opts: RenderOptions) -> String {
    let mut w = Writer {
        out: String::new(),
        opts,
        text_only: 0,
    };
    w.nodes(nodes, Raw::No);
    w.out
}

/// How text inside the current element is written.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Raw {
    No,
    Script,
    Style,
}

struct Writer {
    out: String,
    opts: RenderOptions,
    /// Inside an element whose content is text only, where comments would
    /// become text.
    text_only: u32,
}

impl Writer {
    fn open(&mut self, slot: SlotId) {
        if self.opts.markers && self.text_only == 0 {
            self.out.push_str(&format!("<!--k:{slot}-->"));
        }
    }

    fn close(&mut self, slot: SlotId) {
        if self.opts.markers && self.text_only == 0 {
            self.out.push_str(&format!("<!--/k:{slot}-->"));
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
                self.open(d.region.slot);
                if let Initial::Known(t) = d.initial {
                    self.text(t, raw);
                }
                self.close(d.region.slot);
            }
            Node::DynChild(d) => {
                self.open(d.region.slot);
                if let Initial::Known(c) = d.initial {
                    self.nodes(c, raw);
                }
                self.close(d.region.slot);
            }
            Node::Cond(c) => {
                self.open(c.region.slot);
                self.nodes(c.initial, raw);
                self.close(c.region.slot);
            }
            Node::List(l) => {
                self.open(l.region.slot);
                if let Initial::Known(items) = l.items {
                    for it in items {
                        self.nodes(it.nodes, raw);
                    }
                }
                self.close(l.region.slot);
            }
            Node::Component(i) => match i.boundary {
                Some(b) => {
                    self.open(b.slot);
                    self.nodes(i.body, raw);
                    self.close(b.slot);
                }
                None => self.nodes(i.body, raw),
            },
            Node::Slot(s) => match s.region {
                Some(r) => {
                    self.open(r.slot);
                    self.nodes(s.nodes, raw);
                    self.close(r.slot);
                }
                None => self.nodes(s.nodes, raw),
            },
            Node::Builtin(b) => self.nodes(b.render, raw),
            Node::External(x) => {
                self.open(x.slot);
                self.close(x.slot);
            }
            Node::Portal(p) => {
                self.out.push_str(&portal_open(p));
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
        if self.opts.markers
            && let Some(s) = e.slot
        {
            self.out.push_str(&format!(" data-k=\"{s}\""));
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

/// Whether content is one text whose first character is a newline (React
/// only adds the extra newline for a single string child).
fn starts_with_newline(children: Nodes<'_>) -> bool {
    match children {
        [Node::Text(t)] => t.starts_with('\n'),
        [Node::DynText(d)] => matches!(d.initial, Initial::Known(t) if t.starts_with('\n')),
        _ => false,
    }
}

/// The opening tag of a portal's anchor (Go irtree/portal.go buildPortal).
pub fn portal_open(p: &Portal<'_>) -> String {
    let mut s = format!("<template data-krate-portal=\"{}\"", p.slot);
    if let Some(t) = p.target.filter(|t| *t != "body") {
        s.push_str(" data-krate-portal-target=\"");
        s.push_str(&escape(t));
        s.push('"');
    }
    s.push('>');
    s
}
