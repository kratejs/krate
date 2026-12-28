//! A readable dump of a page's reactive structure, for snapshot tests and
//! debugging.
//!
//! One line per node, indented by depth. Dynamic regions show their slot,
//! their dependencies and their initial value; components show their tier
//! and boundary; static text is quoted.

use std::fmt::Write as _;

use crate::ir::*;

/// Dumps a page. `source` is the module's text, used to show the
/// expression of each region (pass None for multi-module pages).
pub fn snapshot(page: &PageIr<'_>, source: Option<&str>) -> String {
    let mut s = Snapshot {
        out: String::new(),
        source,
    };
    if !page.cells.is_empty() {
        s.out.push_str("cells:\n");
        for c in page.cells {
            let owner = c.instance.map_or("module".to_string(), |i| i.to_string());
            let _ = writeln!(
                s.out,
                "  {} {} {} {} = {}",
                c.id,
                c.kind.as_str(),
                if c.name.is_empty() { "_" } else { c.name },
                owner,
                c.initial.unwrap_or("?")
            );
        }
    }
    s.out.push_str("tree:\n");
    s.nodes(page.root, 1);
    if !page.unsupported.is_empty() {
        s.out.push_str("unsupported:\n");
        for u in &page.unsupported {
            let _ = writeln!(s.out, "  {}", u.reason);
        }
    }
    s.out
}

struct Snapshot<'s> {
    out: String,
    source: Option<&'s str>,
}

fn deps(d: Deps<'_>) -> String {
    let parts: Vec<String> = d.iter().map(ToString::to_string).collect();
    format!("[{}]", parts.join(" "))
}

impl Snapshot<'_> {
    fn line(&mut self, depth: usize, text: &str) {
        for _ in 0..depth {
            self.out.push_str("  ");
        }
        self.out.push_str(text);
        self.out.push('\n');
    }

    fn region(&self, r: &Region<'_>) -> String {
        let mut s = format!("{} {}", r.slot, deps(r.deps));
        if let Some(src) = self.source
            && r.expr.is_some()
            && let Some(text) = src.get(r.span.start as usize..r.span.end as usize)
        {
            let one_line: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
            let short: String = one_line.chars().take(60).collect();
            let _ = write!(s, " {{{short}}}");
        }
        s
    }

    fn nodes(&mut self, nodes: Nodes<'_>, depth: usize) {
        for n in nodes {
            self.node(n, depth);
        }
    }

    fn node(&mut self, n: &Node<'_>, depth: usize) {
        match n {
            Node::Element(e) => {
                let mut s = format!("<{}", e.tag);
                if e.ns != Namespace::Html && matches!(e.tag, "svg" | "math") {
                    let _ = write!(s, " ns={:?}", e.ns);
                }
                if let Some(slot) = e.slot {
                    let _ = write!(s, " {slot}");
                }
                s.push('>');
                for a in e.attrs {
                    match a.value {
                        AttrValue::Static(v) => {
                            let _ = write!(s, " {}={:?}", a.name, v);
                        }
                        AttrValue::Dynamic(d) => {
                            let init = match d.initial {
                                Initial::Known(Some(v)) => format!("{v:?}"),
                                Initial::Known(None) => "absent".into(),
                                Initial::Unknown => "?".into(),
                            };
                            let _ = write!(
                                s,
                                " {}=dyn({} {:?} = {init})",
                                a.name,
                                self.region(&d.region),
                                d.rule
                            );
                        }
                    }
                }
                for sp in e.spreads {
                    let _ = write!(s, " ...spread({})", self.region(&sp.region));
                }
                for b in e.bindings {
                    match b.kind {
                        BindingKind::Event => {
                            let _ = write!(s, " on:{}", b.prop);
                        }
                        BindingKind::Ref => s.push_str(" ref"),
                    }
                }
                self.line(depth, &s);
                match e.content {
                    Content::Void => {}
                    Content::Children(c) => self.nodes(c, depth + 1),
                    Content::InnerHtml(InnerHtml::Static(h)) => {
                        self.line(depth + 1, &format!("inner-html {h:?}"));
                    }
                    Content::InnerHtml(InnerHtml::Dynamic { region, initial }) => {
                        let r = self.region(&region);
                        self.line(depth + 1, &format!("inner-html {r} = {initial:?}"));
                    }
                }
            }
            Node::Text(t) => self.line(depth, &format!("{t:?}")),
            Node::DynText(d) => {
                let init = match d.initial {
                    Initial::Known(t) => format!("{t:?}"),
                    Initial::Unknown => "?".into(),
                };
                let r = self.region(&d.region);
                self.line(depth, &format!("text {r} = {init}"));
            }
            Node::DynChild(d) => {
                let r = self.region(&d.region);
                match d.initial {
                    Initial::Known(c) => {
                        self.line(depth, &format!("child {r}"));
                        self.nodes(c, depth + 1);
                    }
                    Initial::Unknown => self.line(depth, &format!("child {r} = ?")),
                }
            }
            Node::Cond(c) => {
                let taken = match c.taken {
                    Initial::Known(b) => b.to_string(),
                    Initial::Unknown => "?".into(),
                };
                let r = self.region(&c.region);
                self.line(
                    depth,
                    &format!("cond {} {r} taken={taken}", c.kind.as_str()),
                );
                self.nodes(c.initial, depth + 1);
            }
            Node::List(l) => {
                let r = self.region(&l.region);
                let kind = match l.kind {
                    ListKind::Map => "map",
                    ListKind::For => "For",
                };
                let keyed = if l.keyed { " keyed" } else { "" };
                match l.items {
                    Initial::Known(items) => {
                        self.line(
                            depth,
                            &format!("list {kind} {r}{keyed} items={}", items.len()),
                        );
                        for it in items {
                            self.line(depth + 1, &format!("item key={:?}", it.key));
                            self.nodes(it.nodes, depth + 2);
                        }
                    }
                    Initial::Unknown => self.line(depth, &format!("list {kind} {r} = ?")),
                }
            }
            Node::Component(i) => {
                let mut s = format!("<{}> {} tier={}", i.name, i.id, i.tier.as_str());
                if let Some(b) = i.boundary {
                    let kind = match b.kind {
                        BoundaryKind::Island => "island",
                        BoundaryKind::Runtime => "runtime",
                    };
                    let _ = write!(s, " {kind}={}", b.slot);
                    if let Some(p) = b.props_js {
                        let _ = write!(s, " props={p}");
                    }
                }
                if i.layout {
                    s.push_str(" layout");
                }
                if i.partial {
                    s.push_str(" partial");
                }
                self.line(depth, &s);
                for p in i.props {
                    let v = match p.value {
                        PropValue::Static(v) => v.to_string(),
                        PropValue::Function => "fn".into(),
                        PropValue::Jsx => "jsx".into(),
                        PropValue::Opaque => "?".into(),
                    };
                    let d = if p.deps.is_empty() {
                        String::new()
                    } else {
                        format!(" {}", deps(p.deps))
                    };
                    self.line(depth + 1, &format!("prop {}={v}{d}", p.name));
                }
                self.nodes(i.body, depth + 1);
            }
            Node::Slot(sl) => {
                let r = sl
                    .region
                    .map(|r| format!(" {}", self.region(&r)))
                    .unwrap_or_default();
                self.line(depth, &format!("slot {}{r}", sl.name));
                self.nodes(sl.nodes, depth + 1);
            }
            Node::Builtin(b) => {
                self.line(
                    depth,
                    &format!("builtin {} {} {:?}", b.kind.as_str(), b.slot, b.data),
                );
                match b.kind {
                    BuiltinKind::Head | BuiltinKind::Suspense => {
                        self.nodes(b.children, depth + 1);
                        if !b.fallback.is_empty() {
                            self.line(depth + 1, "fallback:");
                            self.nodes(b.fallback, depth + 2);
                        }
                    }
                    _ => self.nodes(b.render, depth + 1),
                }
            }
            Node::Portal(p) => {
                self.line(depth, &format!("portal {} target {:?}", p.slot, p.target));
                self.nodes(p.children, depth + 1);
            }
            Node::External(x) => {
                self.line(
                    depth,
                    &format!(
                        "external <{}> {} from {:?} ({})",
                        x.name, x.slot, x.source, x.imported
                    ),
                );
                self.nodes(x.children, depth + 1);
            }
        }
    }
}
