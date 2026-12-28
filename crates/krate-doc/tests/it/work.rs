//! A change costs what it changes and not the size of the document, by the
//! engine's own counts of the boxes it looks at.

use krate_doc::{Doc, NodeId, Options};

const ROWS: usize = 6000;

pub(crate) fn load(html: &str) -> Doc {
    let mut opts = Options::new("/nonexistent", "index.html");
    opts.viewport = (700, 500);
    Doc::load(html, &opts)
}

/// A long list with a row that is lit under the pointer.
fn list(head: &str) -> Doc {
    let rows: String = (0..ROWS)
        .map(|i| format!("<div class=row id=r{i}><b>{i}</b> <i>row</i></div>"))
        .collect();
    load(&format!(
        "<!doctype html><style>body {{ margin: 0 }}
         .row {{ height: 20.3px; border-bottom: 1px solid #ccc }}
         .row:hover {{ background: #fe8 }}
         .bar {{ position: sticky; top: 0; height: 30px; background: #246 }}</style>
         {head}<main>{rows}</main>"
    ))
}

#[derive(Debug)]
struct Counts {
    rounded: u64,
    hit_tested: u64,
    painted: u64,
    indexed: u64,
    sticky: u64,
}

fn counts(doc: &Doc) -> Counts {
    let work = &doc.inner().tree().work;
    Counts {
        rounded: work.rounded.get(),
        hit_tested: work.hit_tested.get(),
        painted: work.painted.get(),
        indexed: work.indexed.get(),
        sticky: work.sticky.get(),
    }
}

fn hovered_row(doc: &Doc) -> NodeId {
    doc.select(".row:hover").expect("a row under the pointer")
}

/// Scripts read the layout again and again, mostly with no change in between.
#[test]
fn a_layout_read_without_a_change_lays_out_nothing() {
    // Which lays out all the same, to compare.
    if krate_doc::verifying() {
        return;
    }
    let mut doc = load("<p id=p>text</p>");
    let resolved = |doc: &Doc| doc.inner().tree().work.resolved.get();
    let before = resolved(&doc);
    for _ in 0..100 {
        doc.resolve_for_script();
    }
    assert_eq!(resolved(&doc), before);
    let p = doc.select("#p").unwrap();
    doc.set_attribute(p, "style", "height: 77px");
    doc.resolve_for_script();
    assert_eq!(resolved(&doc), before + 1);
    assert_eq!(doc.rect(p).unwrap()[3], 77.0);
}

fn scroll_and_draw(doc: &mut Doc, y: f64) {
    doc.scroll_viewport_to(0.0, y);
    doc.resolve();
    // What the hover restyled.
    doc.resolve();
    doc.record();
}

#[test]
fn a_scroll_step_looks_at_what_is_near() {
    if krate_doc::verifying() {
        // It does the whole work each time.
        return;
    }
    for head in ["", "<div class=bar>Bar</div>"] {
        let mut doc = list(head);
        doc.pointer_move(100.0, 300.0, 0);
        scroll_and_draw(&mut doc, 40.0);
        for step in 2..12 {
            let y = f64::from(step) * 40.0;
            let before = counts(&doc);
            scroll_and_draw(&mut doc, y);
            let after = counts(&doc);
            // The row under the pointer follows the scroll.
            let [_, top, _, height] = doc.rect(hovered_row(&doc)).unwrap();
            let at = y + 300.0;
            assert!(top - 1.0 <= at && at <= top + height + 1.0, "{top} at {y}");
            assert!(after.rounded - before.rounded < 20, "{before:?} {after:?}");
            assert!(after.hit_tested - before.hit_tested < 400, "{before:?} {after:?}");
            assert!(after.painted - before.painted < 600, "{before:?} {after:?}");
            assert_eq!(after.indexed, before.indexed);
            assert!(after.sticky - before.sticky < 10, "{before:?} {after:?}");
        }
    }
}

/// Every box after each change, and in a document made of what it left.
pub(crate) fn same_as_afresh(html: &str, changes: &[&dyn Fn(&mut Doc)]) {
    let boxes = |doc: &Doc| -> Vec<String> {
        let all = krate_doc::dom::all_elements(doc.inner()).into_iter();
        // What is not displayed keeps the boxes it had.
        let hidden = |id: NodeId| {
            let parent = |id: &NodeId| krate_doc::dom::parent(doc.inner(), *id);
            std::iter::successors(Some(id), parent).any(|id| doc.style(id, "display") == "none")
        };
        // Nor has what gives its place to its contents a box.
        let shown = all.filter(|id| !hidden(*id) && doc.style(*id, "display") != "contents");
        shown
            .map(|id| {
                let node = doc.inner().get_node(id).unwrap();
                format!("{} {:?}", node.node_debug_str(), node.final_layout())
            })
            .collect()
    };
    let mut doc = load(html);
    for (n, change) in changes.iter().enumerate() {
        change(&mut doc);
        doc.resolve();
        let fresh = load(&krate_doc::dom::snapshot_html(doc.inner()));
        let (now, want) = (boxes(&doc), boxes(&fresh));
        assert_eq!(now.len(), want.len());
        for (a, b) in now.iter().zip(&want) {
            assert_eq!(a, b, "after change {n}");
        }
    }
}

#[test]
fn boxes_are_rounded_where_they_are_now() {
    let cells: String = (0..40)
        .map(|i| format!("<tr id=t{i}><td>{i}.<td><p style='margin:.4px'>x</p></tr>"))
        .collect();
    let html = format!(
        "<!doctype html><style>div, td, p {{ padding: .7px; border: .6px solid }}
         #abs {{ position: absolute; right: 3.3px; top: 10.45px }}
         #rel {{ position: relative }}</style>
         <div id=top style='height:10.2px'>a</div>
         <div id=rel><div><div id=abs><div>abs <button>b</button></div></div></div></div>
         <div style='display:flex'><div id=grow>g</div><div><span><button>in</button></span></div></div>
         <table>{cells}</table><div id=last>last<div>inner</div></div>"
    );
    let set = |sel: &'static str, style: &'static str| {
        move |doc: &mut Doc| {
            let id = doc.select(sel).unwrap();
            doc.set_attribute(id, "style", style);
        }
    };
    same_as_afresh(
        &html,
        &[
            &set("#top", "height: 10.6px"),
            &set("#t3", "display: none"),
            &set("#grow", "width: 33.3px"),
            &set("#rel", "margin-top: 5.55px"),
            &set("#t3", "display: table-row"),
            &set("#abs", "right: 9.9px"),
            &set("#rel", "position: static"),
            &set("#last", "display: none"),
            &set("#last", "margin-left: .5px"),
        ],
    );
}

#[test]
fn a_sticky_box_is_rounded_where_it_sticks() {
    let html = format!(
        "<!doctype html><style>body {{ margin: 0 }} #s {{ position: sticky; top: 4.3px; height: 20.4px;
         padding-top: .3px }} #in {{ height: 5.3px }}</style>
         <p style='height:50.7px;margin:0'></p><div id=s><div id=in></div></div>{}",
        "<p style='height:300px'></p>".repeat(9)
    );
    let mut doc = load(&html);
    for y in [30.0, 51.0, 200.0, 201.0, 7.0] {
        doc.scroll_viewport_to(0.0, y);
        doc.resolve();
        let place = |doc: &Doc, sel: &str| {
            let node = doc.inner().get_node(doc.select(sel).unwrap()).unwrap();
            f64::from(node.final_layout().location.y)
        };
        let (outer, inner) = (place(&doc, "#s"), place(&doc, "#in"));
        let top = 50.7f64.max(y + 4.3);
        assert_eq!(outer, top.round(), "scrolled to {y}");
        assert_eq!(outer + inner, (top + 0.3).round(), "scrolled to {y}");
        // Nothing is left for a second pass.
        doc.resolve();
        assert_eq!((outer, inner), (place(&doc, "#s"), place(&doc, "#in")));
    }
}

/// Where the viewport scrolls by parts of a CSS pixel, what is in a box that
/// sticks to it stays where it is as well.
#[test]
fn what_is_in_a_stuck_box_does_not_shake() {
    let html = format!(
        "<!doctype html><style>body {{ margin: 0 }}
         header {{ position: sticky; top: 0; height: 56.4px; display: flex; align-items: center;
         gap: 8px; background: #fff; border-bottom: 1px solid #ccc }}
         header > * {{ width: 60px; background: #135; color: #fff; font: 14.4px/1.45 sans-serif }}
         #b {{ height: 21.7px }} #c {{ height: 32px }} #c i {{ display: block; height: 7.3px;
         margin-top: 3.4px; background: #fa0 }} #n {{ position: sticky; top: 9.3px }}</style>
         <p style='margin:0;height:20.6px'></p><header><a id=a>Docs</a><a id=b>Blog</a>
         <a id=c><i id=i></i></a><a id=n>Nest</a></header>{}",
        "<p style='height:300px'></p>".repeat(30)
    );
    for scale in [1.0f32, 1.25, 1.5, 1.75] {
        let mut opts = Options::new("/nonexistent", "index.html");
        opts.viewport = (700, 500);
        opts.scale = scale;
        let mut doc = Doc::load(&html, &opts);
        let mut first = None;
        for step in 0..60 {
            // Whole pixels of the device, near the top and far down.
            let device = 200 + step * 7 + if step % 2 == 0 { 0 } else { 9000 };
            doc.scroll_viewport_to(0.0, f64::from(device) / f64::from(scale));
            doc.resolve();
            let frame = doc.render_viewport();
            let row = frame.width as usize * 4;
            let header = frame.rgba[..row * (50.0 * scale) as usize].to_vec();
            let first = first.get_or_insert_with(|| header.clone());
            let off = first.iter().zip(&header).filter(|(a, b)| a.abs_diff(**b) > 8).count();
            assert_eq!(off, 0, "scale {scale}, scrolled to {device} of the device");
        }
    }
}

#[test]
fn a_walk_over_siblings_searches_once() {
    let doc = list("");
    let before = doc.inner().tree().work.siblings.get();
    assert!(doc.select("nothing[here]").is_none());
    let looked = doc.inner().tree().work.siblings.get() - before;
    assert!(looked < 5 * ROWS as u64, "{looked}");
}

#[test]
fn the_base_url_is_that_of_the_first_base_with_one() {
    let mut doc = load("<base target=_top><base id=a href=/a/><p><base id=b href=/b/>");
    assert_eq!(doc.inner().base_href(), Some("/a/"));
    let id = doc.select("#a").unwrap();
    doc.remove_attribute(id, "href");
    assert_eq!(doc.inner().base_href(), Some("/b/"));
    let id = doc.select("#b").unwrap();
    doc.inner_mut().mutate().remove_and_drop_node(id);
    assert_eq!(doc.inner().base_href(), None);
}

/// Where the children of a long list are is noted anew for the list that changed,
/// and hit tests and pictures follow.
#[test]
fn a_change_in_a_long_list_moves_what_is_hit() {
    if krate_doc::verifying() {
        // It does the whole work each time.
        return;
    }
    let mut doc = list("<p id=text>text</p>");
    doc.pointer_move(100.0, 300.0, 0);
    scroll_and_draw(&mut doc, 0.0);
    let before = counts(&doc);
    let text = doc.select("#text").unwrap();
    doc.set_attribute(text, "style", "color: red");
    scroll_and_draw(&mut doc, 10.0);
    assert_eq!(counts(&doc).indexed, before.indexed);

    let row = |doc: &Doc| doc.rect(hovered_row(doc)).unwrap();
    let was = hovered_row(&doc);
    let first = doc.select("#r0").unwrap();
    for style in [
        "height: 95px",
        "margin-top: 60px",
        "transform: translateY(280px); position: relative; background: blue",
        "display: none",
    ] {
        doc.set_attribute(first, "style", style);
        scroll_and_draw(&mut doc, 10.0);
        let [_, top, _, height] = row(&doc);
        assert!(top - 1.0 <= 310.0 && 310.0 <= top + height + 1.0, "{style}: {top}");
        let picture = doc.render_viewport();
        let whole = doc.render_viewport_whole();
        let off = picture.rgba.iter().zip(&whole.rgba);
        assert!(off.filter(|(a, b)| a.abs_diff(**b) > 8).count() < 200, "{style}");
    }
    assert_ne!(hovered_row(&doc), was);
}
