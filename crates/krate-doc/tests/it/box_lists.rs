//! No list of boxes may name a node that has left the document's memory.

use krate_doc::{dom, toplayer, Doc, Options};

fn load(body: &str) -> Doc {
    let mut opts = Options::new("/nonexistent", "index.html");
    opts.viewport = (400, 300);
    Doc::load(body, &opts)
}

fn at(doc: &Doc, selector: &str) -> krate_doc::NodeId {
    doc.select(selector).unwrap()
}

/// A hidden table is not built again, and layout read the cells it had. In a
/// line of text nothing even drops its mark as a table.
#[test]
fn a_hidden_table_forgets_its_cells() {
    for body in [
        "<div style='position:absolute'><table id=t><tr><td id=c>x</table></div><p>after</p>",
        "<div style='position:absolute'><span><table id=t><tr><td id=c>x</table></span></div>",
        "<div style='display:inline'><table id=t><tr><td id=c>x</table> text</div>",
    ] {
        let mut doc = load(body);
        let (table, cell) = (at(&doc, "#t"), at(&doc, "#c"));
        doc.set_attribute(table, "style", "display:none");
        doc.resolve();
        doc.remove(cell);
        doc.resolve();
        doc.set_attribute(table, "style", "");
        doc.resolve();
        assert_eq!(doc.inner().mended_layout_lists(), 0, "{body}");
    }
}

/// Should a list name a removed node all the same, the box is built again and
/// the document goes on.
#[test]
fn a_stale_list_is_mended() {
    // This mode panics on the list, as it is there to.
    if krate_doc::verifying() {
        return;
    }
    let mut doc = load("<div id=a><div>one</div></div><div><p id=b>gone</p></div>");
    let (a, b) = (at(&doc, "#a"), at(&doc, "#b"));
    {
        let inner = doc.inner();
        let list = inner.get_node(a).unwrap();
        list.layout_children.borrow_mut().as_mut().unwrap().push(b);
        inner.get_node(b).unwrap().layout_parent.set(Some(a));
    }
    doc.remove(b);
    doc.resolve();
    doc.resolve();
    assert_eq!(doc.inner().mended_layout_lists(), 1);
    assert!(doc.rect(a).unwrap()[3] > 0.0);
}

/// Numbers that look random and are the same in every run.
struct Numbers(u64);

impl Numbers {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

const CSS: &str = ".c{display:contents}.n{display:none}.b{display:block}.f{display:flex}\
.g{display:grid}.i{display:inline}.ib{display:inline-block}.t{display:table}\
.tr{display:table-row}.td{display:table-cell}.li{display:list-item}.a{position:absolute}\
.x{position:fixed}.fl{float:left}.ov{overflow:auto;height:30px}.p::before{content:'b'}\
.q::after{content:'a';display:block}.r{position:relative}";
const CLASSES: [&str; 20] = [
    "", "c", "n", "b", "f", "g", "i", "ib", "t", "tr", "td", "li", "a", "x", "fl", "ov", "p", "q",
    "r", "c p q",
];
const HTML: [&str; 9] = [
    "<div>block <span>in</span></div>",
    "text <b>bold</b> and <div>block</div> tail",
    "<span class=c><em>e</em> <div>d</div></span>",
    "<ul><li class=p>x<li>y</ul>",
    "<table><tr><td>1<td>2</table>",
    " ",
    "<div class='c q'><div class=a>abs</div>t</div>",
    "<details open><summary>s</summary>body</details>",
    "<dialog><div>in dialog <span>s</span></div></dialog>",
];

fn elements(doc: &Doc, root: krate_doc::NodeId) -> Vec<krate_doc::NodeId> {
    let (mut all, mut stack) = (Vec::new(), vec![root]);
    while let Some(id) = stack.pop() {
        if dom::is_element(doc.inner(), id) {
            all.push(id);
            stack.extend(dom::children(doc.inner(), id));
        }
    }
    all
}

fn inside(doc: &Doc, mut node: krate_doc::NodeId, of: krate_doc::NodeId) -> bool {
    while node != of {
        let Some(parent) = dom::parent(doc.inner(), node) else {
            return false;
        };
        node = parent;
    }
    true
}

/// Boxes of every kind added, moved, removed and restyled. A debug build
/// reads every list in reach after each resolve.
fn change_at_random(seed: u64) {
    let mut n = Numbers(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut doc = load(&format!(
        "<!doctype html><style>{CSS}</style><body><div id=root>\
         <div>a <span>b</span> <div>c</div></div><section>d</section></div>"
    ));
    let root = at(&doc, "#root");
    for _ in 0..40 {
        let all = elements(&doc, root);
        let a = all[n.below(all.len())];
        let b = all[n.below(all.len())];
        match n.below(10) {
            0 | 1 => {
                let class = CLASSES[n.below(CLASSES.len())];
                doc.set_attribute(a, "class", class);
            }
            2 if a != root => doc.remove(a),
            3 => {
                doc.append_html(a, HTML[n.below(HTML.len())]);
            }
            4 if a != root && !inside(&doc, b, a) => {
                doc.inner_mut().mutate().append_children(b, &[a])
            }
            5 if a != root && b != root && !inside(&doc, b, a) && a != b => {
                doc.inner_mut().mutate().insert_nodes_before(b, &[a])
            }
            6 => {
                let text = ["", " ", "new text", "two\nlines"][n.below(4)];
                doc.set_text_content(a, text);
            }
            // Every arm keeps to the numbers it took when it found a bug.
            7 => {
                let on = !toplayer::is_modal(doc.inner(), a);
                if dom::tag(doc.inner(), a).eq_ignore_ascii_case("dialog") {
                    if on {
                        doc.set_attribute(a, "open", "");
                    }
                    toplayer::set_modal(doc.inner_mut(), a, on);
                }
            }
            8 => {
                let html = HTML[n.below(HTML.len())];
                doc.insert_html_before(if a == root { b } else { a }, html);
            }
            _ => {
                let children = dom::children(doc.inner(), a);
                if !children.is_empty() {
                    let child = children[n.below(children.len())];
                    doc.remove(child);
                }
            }
        }
        if n.below(3) != 0 {
            doc.resolve();
        }
    }
    doc.resolve();
    assert_eq!(doc.inner().mended_layout_lists(), 0, "seed {seed}");
}

#[test]
fn lists_of_boxes_name_only_nodes_there_are() {
    // Comparing with a whole layout finds more than stale lists here.
    if krate_doc::verifying() {
        return;
    }
    for seed in 1..800 {
        let run = std::panic::catch_unwind(|| change_at_random(seed));
        assert!(run.is_ok(), "seed {seed}");
    }
}
