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

/// What a run of changes makes its classes and contents from.
struct Kit {
    classes: &'static [&'static str],
    html: &'static [&'static str],
    /// Steps beyond the ten that every run has.
    more: usize,
}

const FIRST: Kit = Kit {
    classes: &CLASSES,
    html: &HTML,
    more: 0,
};

const WIDER_CSS: &str = ".tg{display:table-row-group}.th{display:table-header-group}\
.tc{display:table-caption}.it{display:inline-table}.fr{display:flow-root}.s{position:sticky;top:0}\
.if{display:inline-flex}.fr2{float:right;width:30px}.col{display:table-column}\
.m::marker{content:'*'}.tf{display:table-footer-group}.h{visibility:hidden}.w{width:50px}\
.pf::before{content:'f';float:left}.pa::after{content:'p';position:absolute}\
.pc::before{content:'t';display:table-cell}.pn::before{content:counter(k);counter-increment:k}";
const WIDER_CLASSES: [&str; 36] = [
    "", "c", "n", "b", "f", "g", "i", "ib", "t", "tr", "td", "li", "a", "x", "fl", "ov", "p", "q",
    "r", "c p q", "tg", "th", "tc", "it", "fr", "s", "if", "fr2", "col", "m li", "tf", "w", "pf",
    "pa", "pc", "pn li",
];
const WIDER_HTML: [&str; 22] = [
    "<div>block <span>in</span></div>",
    "text <b>bold</b> and <div>block</div> tail",
    "<span class=c><em>e</em> <div>d</div></span>",
    "<ul><li class=p>x<li>y</ul>",
    "<table><tr><td>1<td>2</table>",
    " ",
    "<div class='c q'><div class=a>abs</div>t</div>",
    "<details open><summary>s</summary>body</details>",
    "<dialog><div>in dialog <span>s</span></div></dialog>",
    "plain words",
    "<span>in <span>in <i>side</i></span></span>",
    "<table><caption>cap</caption><colgroup><col><col></colgroup><thead><tr><th>h</thead>\
     <tbody><tr><td rowspan=2>a<td>b<tr><td colspan=2>c</tbody><tfoot><tr><td>f</table>",
    "<ol start=3><li>one<li><div>two</div><li class=c><li>in</li></ol>",
    "<div class=t><div>loose</div><div class=td>cell</div> text </div>",
    "<div class=fl>float</div>after",
    "<div class=f> a <span>b</span><div class=c> d <p>e</p></div></div>",
    "<div class=r><div class=x>fix</div><div class=s>stick</div></div>",
    "<button>b <div>in</div></button><input value=v><select><option>o<option>p</select>",
    "<div class=td>orphan cell</div><div class=tr><div class=td>in row</div></div>",
    "<div class=c></div><span></span><!--note-->",
    "<p class='p q'>para<br>broken</p>",
    "<svg width=20 height=20><rect width=10 height=10></rect></svg><img width=5 height=5>",
];

const WIDER: Kit = Kit {
    classes: &WIDER_CLASSES,
    html: &WIDER_HTML,
    more: 3,
};

/// The numbers of the steps a shrinking run leaves out.
fn left_out() -> Vec<usize> {
    let steps = std::env::var("KRATE_BOX_SKIP").unwrap_or_default();
    steps.split(',').filter_map(|step| step.parse().ok()).collect()
}

/// Boxes of every kind added, moved, removed and restyled. A debug build
/// reads every list in reach after each resolve.
fn change_at_random(seed: u64, kit: &Kit) {
    let mut n = Numbers(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let more = if kit.more > 0 { WIDER_CSS } else { "" };
    let mut doc = load(&format!(
        "<!doctype html><style>{CSS}{more}</style><body><div id=root>\
         <div>a <span>b</span> <div>c</div></div><section>d</section></div>"
    ));
    let root = at(&doc, "#root");
    let skipped = left_out();
    let trace = std::env::var_os("KRATE_BOX_TRACE").is_some();
    for step in 0..40 {
        let all = elements(&doc, root);
        let a = all[n.below(all.len())];
        let b = all[n.below(all.len())];
        let op = n.below(10 + kit.more);
        let skip = skipped.contains(&step);
        if trace && !skip {
            let name = |id| {
                let class = dom::attribute(doc.inner(), id, "class").unwrap_or_default();
                format!("{}.{class}#{}", dom::tag(doc.inner(), id), id.as_u64() as u32)
            };
            eprintln!("step {step}: op {op} a {} b {}", name(a), name(b));
        }
        // What a step draws is drawn also if it is left out.
        match op {
            0 | 1 => {
                let class = kit.classes[n.below(kit.classes.len())];
                if trace && !skip {
                    eprintln!("  class {class:?}");
                }
                if !skip {
                    doc.set_attribute(a, "class", class);
                }
            }
            2 if a != root && !skip => doc.remove(a),
            3 => {
                let html = kit.html[n.below(kit.html.len())];
                if trace && !skip {
                    eprintln!("  append {html:?}");
                }
                if !skip {
                    doc.append_html(a, html);
                }
            }
            4 if a != root && !inside(&doc, b, a) && !skip => {
                doc.inner_mut().mutate().append_children(b, &[a])
            }
            5 if a != root && b != root && !inside(&doc, b, a) && a != b && !skip => {
                doc.inner_mut().mutate().insert_nodes_before(b, &[a])
            }
            6 => {
                let text = ["", " ", "new text", "two\nlines"][n.below(4)];
                if trace && !skip {
                    eprintln!("  text {text:?}");
                }
                if !skip {
                    doc.set_text_content(a, text);
                }
            }
            // Every arm keeps to the numbers it took when it found a bug.
            7 => {
                let on = !toplayer::is_modal(doc.inner(), a);
                if !skip && dom::tag(doc.inner(), a).eq_ignore_ascii_case("dialog") {
                    if on {
                        doc.set_attribute(a, "open", "");
                    }
                    toplayer::set_modal(doc.inner_mut(), a, on);
                }
            }
            8 => {
                let html = kit.html[n.below(kit.html.len())];
                if trace && !skip {
                    eprintln!("  before {html:?}");
                }
                if !skip {
                    doc.insert_html_before(if a == root { b } else { a }, html);
                }
            }
            // A text node of its own, among whatever is there.
            10 => {
                let children = dom::children(doc.inner(), a);
                let text = ["", " ", "words that are long enough to wrap in a box"][n.below(3)];
                if !children.is_empty() {
                    let child = children[n.below(children.len())];
                    if !skip && !dom::is_element(doc.inner(), child) {
                        doc.set_text(child, text);
                    }
                }
            }
            11 => {
                let (name, value) = [
                    ("colspan", "2"),
                    ("rowspan", "2"),
                    ("open", ""),
                    ("style", "display:inline"),
                    ("style", "display:block;float:left"),
                    ("style", "position:absolute"),
                    ("style", "display:contents"),
                    ("style", ""),
                    ("start", "7"),
                    ("type", "checkbox"),
                ][n.below(10)];
                if trace && !skip {
                    eprintln!("  attribute {name}={value:?}");
                }
                if !skip {
                    doc.set_attribute(a, name, value);
                }
            }
            12 => {
                let name = ["open", "style", "class", "colspan"][n.below(4)];
                if !skip {
                    doc.remove_attribute(a, name);
                }
            }
            _ => {
                let children = dom::children(doc.inner(), a);
                if !children.is_empty() {
                    let child = children[n.below(children.len())];
                    if !skip {
                        doc.remove(child);
                    }
                }
            }
        }
        if n.below(3) != 0 {
            if trace {
                let mut html = String::new();
                dom::outer_html(doc.inner(), root, &mut html);
                eprintln!("step {step}: resolve");
                eprintln!("  html {html}");
            }
            doc.resolve();
        }
    }
    if trace {
        let mut html = String::new();
        dom::outer_html(doc.inner(), root, &mut html);
        eprintln!("  html {html}");
    }
    doc.resolve();
    assert_eq!(doc.inner().mended_layout_lists(), 0, "seed {seed}");
}

/// The seeds `KRATE_BOX_SEEDS=from..to` asks for, or those given.
fn seeds(or: std::ops::Range<u64>) -> std::ops::Range<u64> {
    let asked = std::env::var("KRATE_BOX_SEEDS").ok();
    let asked = asked.as_deref().and_then(|asked| asked.split_once(".."));
    let asked = asked.and_then(|(from, to)| Some(from.parse().ok()?..to.parse().ok()?));
    asked.unwrap_or(or)
}

fn run(kit: &Kit, seeds: std::ops::Range<u64>) {
    let mut failed = Vec::new();
    for seed in seeds {
        let run = std::panic::catch_unwind(|| change_at_random(seed, kit));
        if run.is_err() {
            failed.push(seed);
            if failed.len() == 8 {
                break;
            }
        }
    }
    assert!(failed.is_empty(), "seeds {failed:?}");
}

/// With `KRATE_DOC_VERIFY_RESOLVE` every change is compared with a whole build.
#[test]
fn lists_of_boxes_name_only_nodes_there_are() {
    run(&FIRST, seeds(1..800));
}

#[test]
fn boxes_of_every_kind_follow_every_change() {
    run(&WIDER, seeds(1..300));
}

/// A few seeds of both with every change compared with a whole build. The mode
/// is read once from the environment, so they run in a process of their own.
#[test]
fn a_few_runs_come_to_what_a_whole_build_does() {
    if krate_doc::verifying() {
        return;
    }
    for (test, seeds) in [
        ("lists_of_boxes_name_only_nodes_there_are", "1..60"),
        ("boxes_of_every_kind_follow_every_change", "1..40"),
        // A select that becomes a table row, and a `br` a script filled.
        ("boxes_of_every_kind_follow_every_change", "1079..1080"),
        ("boxes_of_every_kind_follow_every_change", "3272..3273"),
    ] {
        let run = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &format!("box_lists::{test}")])
            .env("KRATE_DOC_VERIFY_RESOLVE", "1")
            .env("KRATE_BOX_SEEDS", seeds)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&run.stdout);
        assert!(run.status.success() && said.contains("1 passed"), "{said}");
    }
}

#[test]
fn columns_have_boxes_and_contents_keeps_the_scroll_position() {
    let mut doc = load(
        "<!doctype html><style>body{margin:8px}table{border-spacing:2px}td{padding:0;width:30px;height:20px}\
         #s{height:40px;overflow:auto}#s div{height:200px}</style><body><table><colgroup id=g>\
         <col id=a style=width:80px><col id=b span=2></colgroup><tr><td>1<td>2<td>3</tr><tr><td>4<td>5<td>6</tr></table>\
         <div id=s><div></div></div>",
    );
    for (selector, expected) in [("#g", [10, 10, 144, 42]), ("#a", [10, 10, 80, 42]), ("#b", [92, 10, 62, 42])] {
        let rect = doc.rect(at(&doc, selector)).expect("a box").map(|v| v.round() as i32);
        assert_eq!(rect, expected, "{selector}");
    }
    let scroller = at(&doc, "#s");
    doc.inner_mut().scroll_node_by(scroller, 0.0, -50.0);
    for display in ["display:contents", ""] {
        doc.set_attribute(scroller, "style", display);
        doc.resolve();
    }
    assert_eq!(doc.inner().get_node(scroller).unwrap().scroll_offset().y, 50.0);
}
