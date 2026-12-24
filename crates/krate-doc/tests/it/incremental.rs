//! A change comes to the same boxes as a document that is made with it, and does
//! no work for what it does not concern.

use crate::work::{load, same_as_afresh};
use krate_doc::{Doc, NodeId};

fn work(doc: &Doc, name: &str) -> u64 {
    let all = doc.inner().tree().work.all();
    all.iter().find(|(n, _)| *n == name).expect("a count").1
}

/// What `name` counts while `change` is applied and resolved.
fn costs(doc: &mut Doc, name: &str, change: impl FnOnce(&mut Doc)) -> u64 {
    let before = work(doc, name);
    change(doc);
    doc.resolve();
    work(doc, name) - before
}

fn at(doc: &Doc, selector: &str) -> NodeId {
    doc.select(selector)
        .unwrap_or_else(|| panic!("no {selector}"))
}

/// Numbers that look random and are the same in every run.
struct Numbers(u64);

impl Numbers {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) as usize % n
    }
}

#[test]
fn colours_change_without_layout() {
    if krate_doc::verifying() {
        return;
    }
    let cells = "<tr><td>a</td><td>b <b>c</b></td></tr>".repeat(40);
    let mut doc = load(&format!(
        "<!doctype html><style>
         :root {{ --line: #ccc; --text: #111; --back: #fff }}
         .dark {{ --line: #333; --text: #eee; --back: #000 }}
         body {{ color: var(--text); background: var(--back) }}
         td {{ border: 1px solid var(--line) }} table {{ border-collapse: collapse }}
         p {{ border-bottom: 2px solid var(--line); box-shadow: 0 1px 3px var(--line); padding: 3px }}
         li {{ text-decoration: underline var(--line); outline: 1px solid var(--line) }}</style>
         <table>{cells}</table><p id=p>text</p><ul><li>one<li>two</ul>"
    ));
    let root = doc.select("html").unwrap();
    for count in ["laid_out", "shaped"] {
        doc.set_attribute(root, "class", "");
        doc.resolve();
        let work = costs(&mut doc, count, |doc| {
            doc.set_attribute(root, "class", "dark")
        });
        assert_eq!(work, 0, "{count}");
        assert_eq!(
            doc.style(at(&doc, "#p"), "border-bottom-color"),
            "rgb(51, 51, 51)"
        );
        assert_eq!(doc.style(at(&doc, "b"), "color"), "rgb(238, 238, 238)");
    }
    // The width of the same border is another thing.
    let p = at(&doc, "#p");
    let work = costs(&mut doc, "laid_out", |doc| {
        doc.set_attribute(p, "style", "border-bottom-width: 9px");
    });
    assert!(work > 0);
}

#[test]
fn a_width_breaks_lines_and_shapes_no_text() {
    if krate_doc::verifying() {
        return;
    }
    let text = "Words that fill a line or two of it. ".repeat(4);
    let mut doc = load(&format!("<!doctype html><p>{text}</p><p id=p>{text}</p>"));
    let p = at(&doc, "#p");
    let high = |doc: &Doc| doc.rect(p).unwrap()[3];
    let before = high(&doc);
    let work = costs(&mut doc, "shaped", |doc| {
        doc.set_attribute(p, "style", "width: 200px")
    });
    assert_eq!(work, 0);
    assert!(high(&doc) > before);
    let work = costs(&mut doc, "shaped", |doc| doc.set_viewport(300, 500));
    assert_eq!(work, 0);
    let work = costs(&mut doc, "shaped", |doc| {
        doc.set_attribute(p, "style", "font-size: 30px")
    });
    assert_eq!(work, 1);
}

/// More elements than one thread takes on: all of them get the new value.
#[test]
fn a_large_change_reaches_every_element() {
    let items: String = (0..3000)
        .map(|i| format!("<div class=i{}><span>{i}</span></div>", i % 7))
        .collect();
    let mut doc = load(&format!(
        "<!doctype html><style>:root {{ --c: rgb(1, 2, 3) }} .on {{ --c: rgb(4, 5, 6) }}
         span {{ color: var(--c) }} .i3:nth-child(2n) span {{ font-weight: 700 }}</style><main>{items}</main>"
    ));
    let root = doc.select("html").unwrap();
    for (class, color) in [
        ("on", "rgb(4, 5, 6)"),
        ("", "rgb(1, 2, 3)"),
        ("on", "rgb(4, 5, 6)"),
    ] {
        doc.set_attribute(root, "class", class);
        doc.resolve();
        for id in doc.inner().query_selector_all("span").unwrap() {
            assert_eq!(doc.style(id, "color"), color);
        }
    }
    let bold = doc
        .inner()
        .query_selector_all(".i3:nth-child(2n) span")
        .unwrap();
    assert!(bold.len() > 100);
    assert!(bold.iter().all(|id| doc.style(*id, "font-weight") == "700"));
}

#[test]
fn an_animation_starts_again_after_display_none() {
    let mut doc = load(
        "<!doctype html><style>@keyframes grow { from { width: 10px } to { width: 110px } }
         .a { width: 10px; animation: grow 1s linear forwards } .off { display: none }
         </style><div id=outer><div id=inner class=a></div></div><div id=own class=a></div>",
    );
    let (outer, inner, own) = (at(&doc, "#outer"), at(&doc, "#inner"), at(&doc, "#own"));
    let mut show = |time: f64, class: Option<&str>| {
        doc.set_time(time);
        if let Some(class) = class {
            doc.set_attribute(outer, "class", class);
            doc.set_attribute(own, "class", if class.is_empty() { "a" } else { "a off" });
        }
        doc.resolve();
        doc.resolve();
        [doc.style(inner, "width"), doc.style(own, "width")].join(" ")
    };
    show(0.0, None);
    assert_eq!(show(0.5, None), "60px 60px");
    show(0.75, Some("off"));
    assert_eq!(show(5.0, Some("")), "10px 10px");
    assert_eq!(show(5.25, None), "35px 35px");
    // Also one that had ended.
    assert_eq!(show(7.0, None), "110px 110px");
    show(7.5, Some("off"));
    assert_eq!(show(8.0, Some("")), "10px 10px");
}

#[test]
fn a_finished_animation_fills_after_a_restyle() {
    let mut doc = load(
        "<!doctype html><style>@keyframes grow { to { width: 110px } }
         #a { width: 10px; animation: grow 1s linear forwards } #a.red { color: red }
         </style><div id=a></div>",
    );
    let a = at(&doc, "#a");
    for time in [0.0, 2.0] {
        doc.set_time(time);
        doc.resolve();
        doc.resolve();
    }
    assert!(!doc.animating());
    doc.set_attribute(a, "class", "red");
    doc.resolve();
    assert_eq!(doc.style(a, "width"), "110px");
}

#[test]
fn a_transition_goes_on_without_new_ones() {
    let mut doc = load(
        "<!doctype html><style>#a { color: rgb(0, 0, 0); transition: color 1s linear; width: 10px }
         #a.on { color: rgb(200, 100, 0) } #a::before { content: 'x'; color: inherit }
         @keyframes grow { to { width: 110px } } #b { width: 10px; animation: grow 1s linear }
         </style><div id=a><i>text</i></div><div id=b></div>",
    );
    let (a, b) = (at(&doc, "#a"), at(&doc, "#b"));
    let i = at(&doc, "i");
    doc.set_time(0.25);
    doc.resolve();
    assert_eq!(doc.style(b, "width"), "35px");
    doc.set_attribute(a, "class", "on");
    doc.resolve();
    for (time, color, width) in [
        (0.5, "rgb(50, 25, 0)", "60px"),
        (0.75, "rgb(100, 50, 0)", "85px"),
        (1.0, "rgb(150, 75, 0)", "10px"),
        (1.25, "rgb(200, 100, 0)", "10px"),
        (3.0, "rgb(200, 100, 0)", "10px"),
    ] {
        doc.set_time(time);
        doc.resolve();
        doc.resolve();
        assert_eq!(doc.style(a, "color"), color, "at {time}");
        assert_eq!(doc.style(i, "color"), color, "at {time}");
        assert_eq!(doc.style(b, "width"), width, "at {time}");
    }
    assert!(!doc.animating());
    // What changes while it runs changes from where it is.
    doc.set_attribute(a, "class", "");
    doc.resolve();
    doc.set_time(3.5);
    doc.resolve();
    doc.set_attribute(a, "style", "color: rgb(100, 250, 0)");
    doc.resolve();
    doc.set_time(4.0);
    doc.resolve();
    assert_eq!(doc.style(a, "color"), "rgb(100, 150, 0)");
}

const ROWS: usize = 400;

type Change = Box<dyn Fn(&mut Doc)>;

fn rows(range: std::ops::Range<usize>) -> String {
    range
        .map(|i| format!("<div class=row id=r{i}><b>{i}</b> <i>row</i></div>"))
        .collect()
}

fn list(css: &str) -> String {
    format!(
        "<!doctype html><style>body {{ margin: 0 }} .row {{ line-height: 20px }} {css}</style>
         <h1>Head</h1><main id=list>{}</main><footer id=foot>foot</footer>",
        rows(0..ROWS)
    )
}

#[test]
fn an_item_of_a_list_costs_an_item() {
    if krate_doc::verifying() {
        return;
    }
    let items: String = (0..ROWS)
        .map(|i| format!("<li id=i{i}>item</li>"))
        .collect();
    let mut doc = load(&format!("<!doctype html><ul>{items}</ul>"));
    let before = at(&doc, "#i200");
    let work = costs(&mut doc, "laid_out", |doc| {
        drop(doc.insert_html_before(before, "<li>new"))
    });
    assert!(work < 15, "{work}");
}

#[test]
fn a_row_costs_a_row() {
    if krate_doc::verifying() {
        return;
    }
    let mut doc = load(&list(".row { margin: 4px 0; border-bottom: 1px solid }"));
    let list = at(&doc, "#list");
    let row = |n: usize| format!("<div class=row id=new{n}><b>new</b></div>");
    for (n, before) in ["#r200", "#r3", "#r399", "#r0"].into_iter().enumerate() {
        let before = at(&doc, before);
        let work = costs(&mut doc, "laid_out", |doc| {
            doc.insert_html_before(before, &row(n));
        });
        assert!(work < 25, "{work} before {n}");
    }
    for count in ["laid_out", "rounded", "styled", "siblings"] {
        let work = costs(&mut doc, count, |doc| {
            doc.append_html(list, &row(9));
        });
        assert!(work < 40, "{count}: {work} at the end");
        let last = at(&doc, "#new9");
        doc.remove(last);
        doc.resolve();
    }
    let taken = at(&doc, "#r100");
    let work = costs(&mut doc, "laid_out", |doc| doc.remove(taken));
    assert!(work < 15, "{work}");
    let text = at(&doc, "#r250 b");
    let work = costs(&mut doc, "laid_out", |doc| {
        doc.set_text_content(text, "other")
    });
    assert!(work < 15, "{work}");
    let work = costs(&mut doc, "shaped", |doc| {
        doc.set_text_content(text, "another")
    });
    assert_eq!(work, 1);
}

#[test]
fn whoever_watches_hears_of_changes_in_a_list() {
    let mut doc = load(&list(".lit { color: red } .far { margin: 9px }"));
    let (rows, row, text) = (at(&doc, "#list"), at(&doc, "#r200"), at(&doc, "#r300 b"));
    doc.inner_mut().watch_changes(true);
    let heard = |doc: &mut Doc, change: &dyn Fn(&mut Doc)| {
        change(doc);
        doc.resolve();
        doc.inner_mut().take_changes()
    };
    let new = heard(&mut doc, &|doc| {
        doc.insert_html_before(row, "<div class=row>new</div>");
    });
    assert!(new.contains(&rows));
    let gone = heard(&mut doc, &|doc| doc.remove(row));
    assert!(gone.contains(&rows));
    let other = heard(&mut doc, &|doc| doc.set_text_content(text, "other"));
    assert!(other.contains(&text));
    let styled = heard(&mut doc, &|doc| {
        doc.set_attribute(rows, "class", "lit");
    });
    // The colour is inherited by the row that was not touched itself.
    assert!(styled.contains(&at(&doc, "#r100")));
    let more = heard(&mut doc, &|doc| doc.set_attribute(rows, "class", "lit far"));
    assert!(more.contains(&rows) && more.len() < 20, "{}", more.len());
}

/// Every kind of change in a long list, in an order that looks random.
#[test]
fn lists_are_as_if_made_with_their_changes() {
    let styles = [
        "",
        ".row { margin: 7px 3px 5px } .big { margin: 30px 0 -4px }",
        "#list { padding: 3px; border: 2px solid } .row { margin-bottom: -2px } .big { margin: 12px }",
        "#list { display: flow-root; height: 500px; overflow: auto } .big { float: left }",
        "#list { max-width: 300px } .row { width: 50% } .big { width: 400px; position: relative; top: 5px }",
        "main { display: flex; flex-direction: column; gap: 2px } .big { order: -1 }",
        ".row { font-size: 13.3px; line-height: 1.37 } .big { position: absolute; right: 0 }",
        ".row:nth-child(3n) { padding: 1.5px } .big { display: inline-block }",
        ".row { position: relative; margin: 3px } .big { position: relative; top: 6px }",
        ".row { display: list-item; margin: 1px 0 0 30px } .big { display: block }",
    ];
    for (n, css) in styles.iter().enumerate() {
        let css = format!(
            "{css} .big {{ min-height: 41px }} .off {{ display: none }} .void {{ line-height: 0 }}"
        );
        let mut numbers = Numbers(n as u64 + 1);
        let mut changes: Vec<Change> = Vec::new();
        for change in 0..14 {
            let (kind, a, b) = (numbers.below(8), numbers.below(ROWS), numbers.below(ROWS));
            changes.push(Box::new(move |doc: &mut Doc| {
                let list = at(doc, "#list");
                let rows = krate_doc::dom::children(doc.inner(), list);
                let (a, b) = (rows[a % rows.len()], rows[b % rows.len()]);
                match kind {
                    0 => drop(
                        doc.insert_html_before(a, &format!("<div class=row>new {change}</div>")),
                    ),
                    1 => doc.remove(a),
                    2 => doc.set_attribute(a, "class", "row big"),
                    3 => doc.set_attribute(a, "class", "row off"),
                    4 => {
                        doc.set_attribute(a, "class", "row big");
                        doc.set_attribute(b, "class", "row off");
                        doc.remove(rows[5]);
                    }
                    5 if a != b => doc.inner_mut().mutate().insert_nodes_before(a, &[b]),
                    6 => drop(doc.insert_html_before(a, "some text <b>and</b> more")),
                    7 => doc.set_attribute(a, "style", "padding: 5.5px 0 0 9px"),
                    _ => drop(
                        doc.append_html(list, "<div class='row void'></div><div class=row>z</div>"),
                    ),
                }
            }));
        }
        let changes: Vec<&dyn Fn(&mut Doc)> = changes.iter().map(|change| &**change).collect();
        same_as_afresh(&list(&css), &changes);
    }
}

#[test]
fn what_a_box_contains_stays_its_own_affair() {
    let html = "<!doctype html><style>section { display: flow-root } td { padding: 3px }
         .c { display: contents } .n { display: none } .b { display: block } .f { display: flex }
         .t { display: table-cell }</style>
         <section><div><div>one <span id=s>two</span> <em id=em></em></div></div></section>
         <table><tr id=tr><td><ul id=ul><li>x</ul><td id=td>y</table>
         <div id=c class=c><div id=cp>in contents</div></div>
         <select id=select><option id=o>short</select> <button id=button>go</button>
         <ol id=ol><li id=li>first<li>second</ol><div id=last>last</div>";
    let html_of = |selector: &'static str, html: &'static str| {
        move |doc: &mut Doc| {
            let id = at(doc, selector);
            for child in krate_doc::dom::children(doc.inner(), id) {
                doc.remove(child);
            }
            doc.append_html(id, html);
        }
    };
    let class = |selector: &'static str, class: &'static str| {
        move |doc: &mut Doc| {
            let id = at(doc, selector);
            doc.set_attribute(id, "class", class);
        }
    };
    same_as_afresh(
        html,
        &[
            &html_of("#s", "<div>a block in a line</div>"),
            &html_of("#em", "<b>text</b> where there was none"),
            &html_of("#td", "a cell that has become a good deal wider"),
            &html_of("#ul", "<li>x<li><p>y</p><p>z</p>"),
            &html_of("#cp", ""),
            &html_of("#c", "text in contents <p>and a block</p>"),
            &html_of("#o", "a label that is long"),
            &html_of("#button", "<div>go</div> on"),
            &class("#s", "b"),
            &class("#s", "n"),
            &class("#s", "c"),
            &class("#td", "n"),
            &class("#last", "t"),
            &class("#c", "f"),
            &class("#li", "f"),
            &html_of("#li", ""),
            &html_of("#last", "<table><tr><td>1<td>2</table>"),
        ],
    );
}

#[test]
fn markers_follow_their_items() {
    let mut doc = load(
        "<!doctype html><style>.a { list-style-type: lower-alpha } .big { font-size: 30px }
         .in { list-style-position: inside }</style><ol id=ol><li>1<li id=b>2<li id=c>3<li>4</ol>",
    );
    let markers = |doc: &Doc| -> Vec<String> {
        let items = doc.inner().query_selector_all("li").unwrap();
        let node = |id: &NodeId| doc.inner().get_node(*id).unwrap();
        let of = |id: &NodeId| {
            let item = node(id).element_data().unwrap().list_item_data.as_deref();
            item.map_or("none".into(), |item| match &item.position {
                blitz_dom::node::ListItemLayoutPosition::Inside => format!("{:?} in", item.marker),
                blitz_dom::node::ListItemLayoutPosition::Outside(text) => {
                    format!("{:?} {}", item.marker, text.height())
                }
            })
        };
        items.iter().map(of).collect()
    };
    let afresh = |doc: &Doc| markers(&load(&krate_doc::dom::snapshot_html(doc.inner())));
    let first = markers(&doc);
    assert!(
        first[0].contains("1. ") && first[3].contains("4. "),
        "{first:?}"
    );
    let changes: [(&str, &str); 6] = [
        ("#ol", "a"),
        ("#b", "big"),
        ("#c", "in"),
        ("#c", ""),
        ("#ol", "big"),
        ("#ol", ""),
    ];
    for (selector, class) in changes {
        let id = at(&doc, selector);
        doc.set_attribute(id, "class", class);
        doc.resolve();
        assert_eq!(markers(&doc), afresh(&doc), "{selector} {class}");
    }
    let b = at(&doc, "#b");
    doc.insert_html_before(b, "<li>new");
    doc.resolve();
    assert_eq!(markers(&doc), afresh(&doc));
    doc.remove(b);
    doc.resolve();
    assert_eq!(markers(&doc), afresh(&doc));
}

#[test]
fn appended_children_know_their_place() {
    let mut doc = load("<!doctype html><style>p + p { color: red } p:last-child { color: blue }</style><main id=m>");
    let main = at(&doc, "#m");
    let work = costs(&mut doc, "siblings", |doc| {
        for _ in 0..500 {
            doc.append_html(main, "<p>x");
        }
    });
    assert!(work < 2000, "{work}");
    let all = doc.inner().query_selector_all("p").unwrap();
    assert_eq!(doc.style(all[499], "color"), "rgb(0, 0, 255)");
    assert_eq!(doc.style(all[498], "color"), "rgb(255, 0, 0)");
    let work = costs(&mut doc, "siblings", |doc| {
        for id in all[1..].iter().rev() {
            doc.remove(*id);
        }
    });
    assert!(work < 2000, "{work}");
    assert_eq!(doc.style(all[0], "color"), "rgb(0, 0, 255)");
    assert_eq!(krate_doc::dom::children(doc.inner(), main), [all[0]]);
}

/// Each removal moves all that follow, and used to look at them again.
#[test]
fn removed_children_know_their_place() {
    let items: String = (0..1000).map(|i| format!("<p id=p{i}>x")).collect();
    let mut doc = load(&format!("<!doctype html><main id=m>{items}</main>"));
    let main = at(&doc, "#m");
    let all = krate_doc::dom::children(doc.inner(), main);
    // Every other one, from the front.
    let work = costs(&mut doc, "siblings", |doc| {
        for id in all.iter().step_by(2) {
            doc.remove(*id);
        }
    });
    assert!(work < 20_000, "{work}");
    let left: Vec<_> = all.iter().skip(1).step_by(2).copied().collect();
    assert_eq!(krate_doc::dom::children(doc.inner(), main), left);
    // All that are left, from the front.
    let work = costs(&mut doc, "siblings", |doc| {
        for id in &left {
            doc.remove(*id);
        }
    });
    assert!(work < 20_000, "{work}");
    assert!(krate_doc::dom::children(doc.inner(), main).is_empty());
}

/// A click leaves a place for the caret, and a page keeps its selection while other
/// parts of it change. Neither makes a change cost the text of the page.
#[test]
fn a_change_after_a_click_reads_no_other_text() {
    let rows = "<p>one <b>two</b> three</p>".repeat(1500);
    let mut doc = load(&format!(
        "<!doctype html><style>body {{ margin: 0; font: 16px/20px sans-serif }}</style>
         <h1 id=t>0</h1><h2 id=h>Some <i>words</i> to select</h2>{rows}"
    ));
    let [x, y, _, height] = doc.rect(at(&doc, "#h")).unwrap();
    let (x, y) = (x as f32, (y + height / 2.0) as f32);
    let title = at(&doc, "#t");
    let text = doc.inner().get_node(title).unwrap().children[0];
    doc.click_at(x + 20.0, y);
    doc.resolve();
    let mut n = 0;
    let mut change = |doc: &mut Doc| {
        n += 1;
        doc.set_text(text, &n.to_string());
    };
    if !krate_doc::verifying() {
        assert_eq!(costs(&mut doc, "read", &mut change), 0, "a click");
    }
    // From the start of the heading over two of its words.
    doc.pointer_down(x + 1.0, y, krate_doc::Button::Main, 0);
    doc.pointer_move(x + 120.0, y, 0);
    doc.pointer_up(x + 120.0, y, krate_doc::Button::Main, 0);
    doc.resolve();
    let read = costs(&mut doc, "read", &mut change);
    let painted = |doc: &Doc| {
        let living = doc.inner().living().expect("a selection");
        living.painted.clone().expect("it is painted").ranges
    };
    let ranges = painted(&doc);
    assert!(!ranges.is_empty());
    if !krate_doc::verifying() {
        assert!((1..20).contains(&read), "{read} nodes read for a selection");
    }
    // As a page that is laid out after it was made.
    change(&mut doc);
    doc.restyle_all();
    doc.resolve();
    assert_eq!(painted(&doc), ranges);
}

#[test]
fn a_change_beside_floats_costs_what_it_changes() {
    // Which lays out everything.
    if krate_doc::verifying() {
        return;
    }
    let paragraphs: String = (0..100)
        .map(|i| format!("<div><p id=p{i}>paragraph {i} with <b>some</b> words in it</p></div>"))
        .collect();
    let cards: String = (0..30)
        .map(|i| format!("<div style='float:left;width:90px'>card {i}</div>"))
        .collect();
    for (body, target) in [
        // Below the float, beside it, beside a tall one, and after a row of them.
        (format!("<div style='float:right;width:80px;height:60px'></div>{paragraphs}"), "#p60"),
        (format!("<div style='float:right;width:80px;height:60px'></div>{paragraphs}"), "#p0"),
        (format!("<div style='float:right;width:80px;height:9000px'></div>{paragraphs}"), "#p60"),
        (format!("{cards}<div style='clear:both'></div>{paragraphs}"), "#p60"),
    ] {
        let mut doc = load(&format!("<main>{body}</main>"));
        let id = at(&doc, target);
        let cost = costs(&mut doc, "laid_out", |doc| doc.set_text_content(id, "other words"));
        assert!(cost < 20, "{cost} runs for {target}");
    }
}
