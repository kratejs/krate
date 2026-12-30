//! Text-only edits applied in open tabs without a reload (Go's
//! `devLabelPatch`). Two builds of a page that differ only in the text of
//! leaf elements under `#root` give the edits the dev client's
//! `patchLabels` applies; any other difference gives none, and the tab
//! reloads.
//!
//! Both documents come from the same renderer, so a small tokenizer is
//! enough: anything it does not understand (a stray end tag, an unknown
//! entity) means no patch. The client checks every edit against the DOM
//! (tag, key, current text) and reloads when one does not fit.

use serde::Serialize;

/// One text edit, in the dev client's wire form.
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TextPatch {
    /// Child indices from `#root`.
    pub path: Vec<usize>,
    pub tag: String,
    /// The element's `data-k`.
    pub key: String,
    pub before: String,
    pub after: String,
    pub old_wrap: String,
    pub new_wrap: String,
}

const VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track",
    "wbr",
];
const RAW: &[&str] = &["script", "style"];
const RCDATA: &[&str] = &["textarea", "title"];
const WRAPS: &[&str] = &["strong", "em", "b", "i", "small", "mark"];
const LABELS: &[&str] = &[
    "button",
    "p",
    "span",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "label",
    "strong",
    "em",
    "b",
    "i",
    "small",
    "mark",
    "a",
    "li",
    "summary",
    "figcaption",
    "div",
];
const BLOCKING: &[&str] = &[
    "template", "noscript", "script", "style", "textarea", "select", "iframe", "svg", "math",
];
const MAX_EDITS: usize = 32;
const MAX_TEXT: usize = 1024;

#[derive(Debug, PartialEq)]
enum Node {
    Element {
        name: String,
        attrs: Vec<(String, String)>,
        children: Vec<Node>,
    },
    Text(String),
    /// Comments, doctypes, processing instructions: compared as written.
    Other(String),
}

/// The edits that turn `before` into `after`, or `None` when they differ
/// in anything but leaf text under `#root` (or are equal).
pub fn label_patch(before: &str, after: &str) -> Option<Vec<TextPatch>> {
    if before.is_empty() || after.is_empty() || before == after {
        return None;
    }
    let a = parse(before)?;
    let b = parse(after)?;
    let mut walk = Walk::default();
    if !walk.children(&a, &b, None, false) || walk.roots != 1 || walk.edits.is_empty() {
        return None;
    }
    Some(walk.edits)
}

#[derive(Default)]
struct Walk {
    roots: usize,
    edits: Vec<TextPatch>,
}

impl Walk {
    fn children(&mut self, a: &[Node], b: &[Node], path: Option<&[usize]>, blocked: bool) -> bool {
        if a.len() != b.len() {
            return false;
        }
        for (i, (x, y)) in a.iter().zip(b).enumerate() {
            let sub = path.map(|p| {
                let mut v = p.to_vec();
                v.push(i);
                v
            });
            if !self.node(x, y, sub, blocked) {
                return false;
            }
        }
        true
    }

    fn node(&mut self, a: &Node, b: &Node, mut path: Option<Vec<usize>>, blocked: bool) -> bool {
        if path.as_ref().is_some_and(|p| p.len() > 64) {
            return false;
        }
        let (
            Node::Element {
                name,
                attrs,
                children,
            },
            Node::Element {
                name: name2,
                attrs: attrs2,
                children: children2,
            },
        ) = (a, b)
        else {
            return a == b;
        };
        if name != name2 || attrs != attrs2 {
            return false;
        }
        let mut blocked = blocked;
        let mut key = "";
        for (k, v) in attrs {
            match k.as_str() {
                "id" if v == "root" && name == "div" => {
                    self.roots += 1;
                    path = Some(Vec::new());
                }
                "data-k" => key = v,
                "contenteditable" => blocked = true,
                _ => {}
            }
        }
        blocked = blocked || BLOCKING.contains(&name.as_str()) || name.contains('-');
        if let Some(p) = &path
            && !blocked
            && LABELS.contains(&name.as_str())
            && let (Some((x, u)), Some((y, v))) = (leaf(children), leaf(children2))
            && (x != y || u != v)
        {
            if self.edits.len() >= MAX_EDITS || key.len() > 128 {
                return false;
            }
            self.edits.push(TextPatch {
                path: p.clone(),
                tag: name.clone(),
                key: key.to_owned(),
                before: x.to_owned(),
                after: y.to_owned(),
                old_wrap: u.to_owned(),
                new_wrap: v.to_owned(),
            });
            return true;
        }
        self.children(children, children2, path.as_deref(), blocked)
    }
}

/// The text of an element holding one text node, perhaps inside one
/// attribute-free inline wrapper (`<strong>`, `<em>`, ...).
fn leaf(children: &[Node]) -> Option<(&str, &str)> {
    let [only] = children else { return None };
    let (node, wrap) = match only {
        Node::Element {
            name,
            attrs,
            children,
        } => {
            if !attrs.is_empty() || !WRAPS.contains(&name.as_str()) {
                return None;
            }
            let [inner] = children.as_slice() else {
                return None;
            };
            (inner, name.as_str())
        }
        n => (n, ""),
    };
    match node {
        Node::Text(t) if t.len() <= MAX_TEXT => Some((t, wrap)),
        _ => None,
    }
}

/// The document's nodes, or `None` for markup the tokenizer does not
/// follow.
fn parse(html: &str) -> Option<Vec<Node>> {
    struct Open {
        name: String,
        attrs: Vec<(String, String)>,
        children: Vec<Node>,
    }
    let mut stack = vec![Open {
        name: String::new(),
        attrs: Vec::new(),
        children: Vec::new(),
    }];
    let mut i = 0;
    let bytes = html.as_bytes();
    while i < html.len() {
        let rest = &html[i..];
        if bytes[i] == b'<' {
            if let Some(body) = rest.strip_prefix("<!--") {
                let end = body.find("-->")? + 4 + 3;
                stack
                    .last_mut()?
                    .children
                    .push(Node::Other(rest[..end].to_owned()));
                i += end;
                continue;
            }
            if rest.starts_with("<!") || rest.starts_with("<?") {
                let end = rest.find('>')? + 1;
                stack
                    .last_mut()?
                    .children
                    .push(Node::Other(rest[..end].to_owned()));
                i += end;
                continue;
            }
            if let Some(body) = rest.strip_prefix("</") {
                let end = body.find('>')?;
                let name = body[..end].trim().to_ascii_lowercase();
                if stack.len() < 2 || stack.last()?.name != name {
                    return None;
                }
                let open = stack.pop()?;
                stack.last_mut()?.children.push(Node::Element {
                    name: open.name,
                    attrs: open.attrs,
                    children: open.children,
                });
                i += 2 + end + 1;
                continue;
            }
            if rest.as_bytes().get(1).is_some_and(u8::is_ascii_alphabetic) {
                let (name, attrs, self_closing, len) = start_tag(rest)?;
                i += len;
                if RAW.contains(&name.as_str()) || RCDATA.contains(&name.as_str()) {
                    let close = format!("</{name}");
                    let end = html[i..].to_ascii_lowercase().find(&close)?;
                    let raw = &html[i..i + end];
                    let text = if RAW.contains(&name.as_str()) {
                        raw.to_owned()
                    } else {
                        decode(raw)?
                    };
                    let children = if text.is_empty() {
                        Vec::new()
                    } else {
                        vec![Node::Text(text)]
                    };
                    stack.push(Open {
                        name,
                        attrs,
                        children,
                    });
                    i += end;
                    continue;
                }
                if self_closing || VOID.contains(&name.as_str()) {
                    stack.last_mut()?.children.push(Node::Element {
                        name,
                        attrs,
                        children: Vec::new(),
                    });
                } else {
                    stack.push(Open {
                        name,
                        attrs,
                        children: Vec::new(),
                    });
                }
                continue;
            }
        }
        // Text up to the next tag ('<' that is not a tag stays text).
        // Skip a literal opening angle bracket without splitting a Unicode scalar.
        let skip = usize::from(rest.starts_with('<'));
        let end = rest[skip..].find('<').map_or(rest.len(), |e| e + skip);
        let text = decode(&rest[..end])?;
        let parent = &mut stack.last_mut()?.children;
        if let Some(Node::Text(t)) = parent.last_mut() {
            t.push_str(&text);
        } else {
            parent.push(Node::Text(text));
        }
        i += end;
    }
    if stack.len() != 1 {
        return None;
    }
    Some(stack.pop()?.children)
}

/// A start tag at the head of `s`: name, attributes, `/>`, length.
/// A start tag: name, attributes, `/>`, length.
type StartTag = (String, Vec<(String, String)>, bool, usize);

fn start_tag(s: &str) -> Option<StartTag> {
    let b = s.as_bytes();
    let mut i = 1;
    while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'>' && b[i] != b'/' {
        i += 1;
    }
    let name = s[1..i].to_ascii_lowercase();
    let mut attrs = Vec::new();
    loop {
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        match b.get(i)? {
            b'>' => return Some((name, attrs, false, i + 1)),
            b'/' if b.get(i + 1) == Some(&b'>') => return Some((name, attrs, true, i + 2)),
            b'/' => {
                i += 1;
                continue;
            }
            _ => {}
        }
        let start = i;
        while i < b.len() && !b[i].is_ascii_whitespace() && !matches!(b[i], b'=' | b'>' | b'/') {
            i += 1;
        }
        let key = s[start..i].to_ascii_lowercase();
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value = String::new();
        if b.get(i) == Some(&b'=') {
            i += 1;
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1;
            }
            let raw = match b.get(i)? {
                q @ (b'"' | b'\'') => {
                    let end = s[i + 1..].find(*q as char)? + i + 1;
                    let raw = &s[i + 1..end];
                    i = end + 1;
                    raw
                }
                _ => {
                    let start = i;
                    while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'>' {
                        i += 1;
                    }
                    &s[start..i]
                }
            };
            value = decode(raw)?;
        }
        attrs.push((key, value));
    }
}

/// Character references the renderer writes; `None` for any other named
/// one (the browser's text would not be known).
fn decode(s: &str) -> Option<String> {
    if !s.contains('&') {
        return Some(s.to_owned());
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let semi = rest[1..]
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '#')
            .map(|e| e + 1);
        let Some(semi) = semi.filter(|&e| rest.as_bytes()[e] == b';' && e > 1) else {
            // A bare '&' is text.
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let name = &rest[1..semi];
        let c = match name {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            "nbsp" => '\u{a0}',
            _ => {
                let n = name.strip_prefix('#')?;
                let code = match n.strip_prefix(['x', 'X']) {
                    Some(h) => u32::from_str_radix(h, 16).ok()?,
                    None => n.parse().ok()?,
                };
                char::from_u32(code)?
            }
        };
        out.push(c);
        rest = &rest[semi + 1..];
    }
    out.push_str(rest);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(body: &str) -> String {
        format!(
            "<!doctype html><html><head><title>t</title><script type=\"module\" src=\"/a.js\"></script></head><body><div id=\"root\">{body}</div></body></html>"
        )
    }

    #[test]
    fn live_edits_accept_leading_multibyte_text() {
        for label in ["“Draft”", "Édition", "海", "📝"] {
            let a = doc(&format!("<main><span>{label}</span><p>old</p></main>"));
            let b = a.replace(">old<", ">new<");
            let patches = label_patch(&a, &b).expect("valid UTF-8 text");
            assert_eq!(patches.len(), 1);
            assert_eq!(patches[0].after, "new");
        }
    }

    #[test]
    fn leaf_text_edits_become_patches() {
        let a = doc(
            "<main><h1>Hello &amp; welcome</h1><p data-k=\"3\"><strong>old</strong></p></main>",
        );
        let b = doc("<main><h1>Hi &lt;there&gt;</h1><p data-k=\"3\">new</p></main>");
        let p = label_patch(&a, &b).expect("patches");
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].path, vec![0, 0]);
        assert_eq!(p[0].tag, "h1");
        assert_eq!(p[0].before, "Hello & welcome");
        assert_eq!(p[0].after, "Hi <there>");
        assert_eq!(p[1].path, vec![0, 1]);
        assert_eq!(p[1].key, "3");
        assert_eq!(
            (p[1].old_wrap.as_str(), p[1].new_wrap.as_str()),
            ("strong", "")
        );
        let wire = serde_json::to_value(&p[1]).unwrap();
        assert_eq!(wire["oldWrap"], "strong");
        assert_eq!(wire["newWrap"], "");
    }

    #[test]
    fn other_differences_give_no_patch() {
        let a = doc("<main><h1>a</h1></main>");
        // Structure, attributes, head, text outside a leaf, blocked parents.
        for b in [
            doc("<main><h1>a</h1><p>x</p></main>"),
            doc("<main class=\"x\"><h1>a</h1></main>"),
            a.replace("/a.js", "/b.js"),
            doc("<main>b<h1>a</h1></main>"),
        ] {
            assert_eq!(label_patch(&a, &b), None, "{b}");
        }
        assert_eq!(label_patch(&a, &a), None);
        let t = doc("<template><p>a</p></template>");
        assert_eq!(label_patch(&t, &t.replace(">a<", ">b<")), None);
        let ce = doc("<x-card><p>a</p></x-card>");
        assert_eq!(label_patch(&ce, &ce.replace(">a<", ">b<")), None);
        // Outside #root nothing is patched.
        let outside = "<html><body><p>a</p><div id=\"root\"></div></body></html>";
        assert_eq!(label_patch(outside, &outside.replace(">a<", ">b<")), None);
        // An unknown entity: the browser's text is not known.
        assert_eq!(
            label_patch(&a, &doc("<main><h1>&hellip;</h1></main>")),
            None
        );
    }
}
