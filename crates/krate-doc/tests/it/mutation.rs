//! The native app drives the document through mutations, not HTML: every
//! kind of change it needs must restyle and relayout what it touches.

use krate_doc::{Doc, Options};

const PAGE: &str = r#"<!doctype html><html><head><style>
body { margin: 0; font: 16px/20px sans-serif }
.box { width: 100px; height: 10px }
.box.wide { width: 300px }
.box[data-state="open"] { height: 40px }
#hover:hover { width: 200px }
#field:focus { width: 250px }
.panel { display: none; height: 30px }
.tabs:has(#t2:checked) .panel { display: block }
.tabs:has(#t2:checked) { --active: 1; width: 500px }
@media (max-width: 600px) { .box { width: 50px } }
#list div { height: 12px }
</style></head><body>
<div id="a" class="box"></div>
<div id="hover" class="box"></div>
<input id="field">
<p id="text">short</p>
<div id="list"><div>one</div></div>
<div class="tabs" id="tabs"><input type="radio" name="t" id="t1" checked><input type="radio" name="t" id="t2">
<div class="panel" id="panel">panel</div></div>
<div id="after" class="box"></div>
</body></html>"#;

fn doc() -> Doc {
    let mut opts = Options::new("/nonexistent", "index.html");
    opts.viewport = (800, 600);
    opts.fonts.system = true;
    Doc::load(PAGE, &opts)
}

fn rect(doc: &Doc, sel: &str) -> [f64; 4] {
    doc.rect(doc.select(sel).unwrap()).unwrap()
}

#[test]
fn class_and_attribute() {
    let mut d = doc();
    let a = d.select("#a").unwrap();
    assert_eq!(rect(&d, "#a")[2..], [100.0, 10.0]);
    let below = rect(&d, "#hover")[1];

    d.set_attribute(a, "class", "box wide");
    d.resolve();
    assert_eq!(rect(&d, "#a")[2], 300.0);

    d.set_attribute(a, "data-state", "open");
    d.resolve();
    assert_eq!(rect(&d, "#a")[3], 40.0);
    assert_eq!(
        rect(&d, "#hover")[1],
        below + 30.0,
        "following content moves"
    );

    d.remove_attribute(a, "data-state");
    d.resolve();
    assert_eq!(rect(&d, "#a")[3], 10.0);
    assert_eq!(rect(&d, "#hover")[1], below);
}

#[test]
fn text_change_relayouts() {
    let mut d = doc();
    let p = d.select("#text").unwrap();
    let text_node = d.inner().get_node(p).unwrap().children[0];
    let before = rect(&d, "#text")[3];
    let long = "word ".repeat(400);
    d.set_text(text_node, &long);
    d.resolve();
    let after = rect(&d, "#text")[3];
    assert!(
        after > before * 3.0,
        "wrapped text is taller: {before} then {after}"
    );
}

#[test]
fn insert_and_remove_subtree() {
    let mut d = doc();
    let list = d.select("#list").unwrap();
    assert_eq!(rect(&d, "#list")[3], 12.0);
    let after_y = rect(&d, "#after")[1];

    let added = d.append_html(list, "<div>two</div><div id=three><span>three</span></div>");
    d.resolve();
    assert_eq!(added.len(), 2);
    assert_eq!(rect(&d, "#list")[3], 36.0);
    assert_eq!(rect(&d, "#three")[3], 12.0, "inserted nodes are styled");
    assert_eq!(rect(&d, "#after")[1], after_y + 24.0);

    d.remove(added[1]);
    d.resolve();
    assert_eq!(rect(&d, "#list")[3], 24.0);
    assert!(d.select("#three").is_none());
}

#[test]
fn hover_and_focus() {
    let mut d = doc();
    let r = rect(&d, "#hover");
    d.hover((r[0] + 5.0) as f32, (r[1] + 5.0) as f32);
    d.resolve();
    assert_eq!(rect(&d, "#hover")[2], 200.0);
    d.hover(700.0, 500.0);
    d.resolve();
    assert_eq!(rect(&d, "#hover")[2], 100.0);

    let field = d.select("#field").unwrap();
    assert!(d.focus(field));
    d.resolve();
    assert_eq!(d.style(field, "width"), "250px");
}

#[test]
fn has_checked_follows_the_checkbox() {
    let mut d = doc();
    let t1 = d.select("#t1").unwrap();
    let t2 = d.select("#t2").unwrap();
    let panel = d.select("#panel").unwrap();
    let tabs = d.select("#tabs").unwrap();
    assert_eq!(d.style(panel, "display"), "none");
    let after_y = rect(&d, "#after")[1];

    d.set_checked(t1, false);
    d.set_checked(t2, true);
    d.resolve();
    assert_eq!(d.style(panel, "display"), "block");
    assert_eq!(d.style(tabs, "--active").trim(), "1");
    assert_eq!(rect(&d, "#tabs")[2], 500.0);
    assert_eq!(rect(&d, "#after")[1], after_y + 30.0);

    d.set_checked(t2, false);
    d.set_checked(t1, true);
    d.resolve();
    assert_eq!(d.style(panel, "display"), "none");
    assert_eq!(rect(&d, "#after")[1], after_y);
}

#[test]
fn viewport_change_applies_media_queries() {
    let mut d = doc();
    assert_eq!(rect(&d, "#a")[2], 100.0);
    d.set_viewport(500, 600);
    d.resolve();
    assert_eq!(rect(&d, "#a")[2], 50.0);
    d.set_viewport(800, 600);
    d.resolve();
    assert_eq!(rect(&d, "#a")[2], 100.0);
}

#[test]
fn template_contents_are_inert() {
    let opts = Options::new("/nonexistent", "index.html");
    let mut d = Doc::load(
        "<!doctype html><body><template><div id=in class=x>t</div></template><div id=out>o</div><script>document.body.innerHTML=''</script></body>",
        &opts,
    );
    let boxes = d.boxes();
    assert!(boxes.iter().any(|b| b.id == "out"));
    assert!(!boxes.iter().any(|b| b.id == "in"));
    assert!(d.select("#in").is_none());
}

/// `:has()` invalidation through Stylo's relative selector invalidator, for
/// every way a change can be made.
mod has {
    use krate_doc::{Doc, Options};
    use std::path::PathBuf;

    fn doc() -> Doc {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tools/boxdiff/repro");
        let mut opts = Options::new(root, "has-invalidation.html");
        opts.viewport = (800, 600);
        opts.fonts.system = true;
        Doc::open(&opts).expect("repro page")
    }

    fn rect(doc: &Doc, sel: &str) -> [f64; 4] {
        doc.rect(doc.select(sel).unwrap()).unwrap()
    }

    #[test]
    fn checked_inside_has() {
        let mut d = doc();
        let (t1, t2) = (d.select("#t1").unwrap(), d.select("#t2").unwrap());
        let panel = d.select("#panel").unwrap();
        assert_eq!(d.style(panel, "display"), "none");
        let after = rect(&d, "#after")[1];
        d.set_checked(t1, false);
        d.set_checked(t2, true);
        d.resolve();
        assert_eq!(d.style(panel, "display"), "block");
        assert_eq!(rect(&d, "#tabs")[2], 500.0);
        assert_eq!(rect(&d, "#after")[1], after + 30.0);
        d.set_checked(t2, false);
        d.resolve();
        assert_eq!(d.style(panel, "display"), "none");
        assert_eq!(rect(&d, "#after")[1], after);
    }

    #[test]
    fn sibling_combinators_inside_has() {
        let mut d = doc();
        let (r2, r3) = (d.select("#r2").unwrap(), d.select("#r3").unwrap());
        assert_eq!(rect(&d, "#r1")[2..], [100.0, 10.0]);
        // `.row:has(+ .row.on)`: the previous sibling follows.
        d.set_attribute(r2, "class", "row on");
        d.resolve();
        assert_eq!(rect(&d, "#r1")[2], 200.0);
        assert_eq!(rect(&d, "#r2")[2], 100.0);
        // `.row:has(~ .row.last.on)`: every earlier sibling follows.
        d.set_attribute(r3, "class", "row last on");
        d.resolve();
        assert_eq!(rect(&d, "#r1")[3], 14.0);
        assert_eq!(rect(&d, "#r2")[3], 14.0);
        assert_eq!(rect(&d, "#r2")[2], 200.0);
        d.set_attribute(r3, "class", "row last");
        d.set_attribute(r2, "class", "row");
        d.resolve();
        assert_eq!(rect(&d, "#r1")[2..], [100.0, 10.0]);
        assert_eq!(rect(&d, "#r2")[2..], [100.0, 10.0]);
    }

    #[test]
    fn hover_and_focus_inside_has() {
        let mut d = doc();
        assert_eq!(rect(&d, "#card")[2..], [100.0, 20.0]);
        let hit = rect(&d, "#hit");
        d.hover((hit[0] + 2.0) as f32, (hit[1] + 2.0) as f32);
        d.resolve();
        assert_eq!(rect(&d, "#card")[2], 300.0);
        d.hover(790.0, 590.0);
        d.resolve();
        assert_eq!(rect(&d, "#card")[2], 100.0);

        let field = d.select("#field").unwrap();
        assert!(d.focus(field));
        d.resolve();
        assert_eq!(rect(&d, "#card")[3], 40.0);
    }

    #[test]
    fn has_outside_the_subject() {
        let mut d = doc();
        let flag = d.select("#flag").unwrap();
        assert_eq!(rect(&d, "#follow")[2], 100.0);
        assert_eq!(rect(&d, "#deep")[3], 4.0);
        d.set_attribute(flag, "class", "flag on");
        d.resolve();
        // A later sibling of the anchor, and a descendant of that sibling.
        assert_eq!(rect(&d, "#follow")[2], 240.0);
        assert_eq!(rect(&d, "#deep")[3], 9.0);
        d.set_attribute(flag, "class", "flag");
        d.resolve();
        assert_eq!(rect(&d, "#follow")[2], 100.0);
        assert_eq!(rect(&d, "#deep")[3], 4.0);
    }

    #[test]
    fn attributes_and_ids_inside_has() {
        let mut d = doc();
        let state = d.select("#state").unwrap();
        let unnamed = d.select("#unnamed").unwrap();
        assert_eq!(rect(&d, "#attr")[2..], [100.0, 11.0]);
        d.set_attribute(state, "data-state", "open");
        d.set_attribute(unnamed, "id", "named");
        d.resolve();
        assert_eq!(rect(&d, "#attr")[2..], [260.0, 22.0]);
        d.remove_attribute(state, "data-state");
        d.resolve();
        assert_eq!(rect(&d, "#attr")[2], 100.0);
    }

    #[test]
    fn inserted_and_removed_elements() {
        let mut d = doc();
        let main = d.select("#main").unwrap();
        let lead = d.select("#lead").unwrap();
        assert_eq!(rect(&d, "#main")[2], 400.0);
        let added = d.append_html(main, "<p class=wide>w</p>");
        let flags = d.append_html(lead, "<span class='flag on'>y</span>");
        d.resolve();
        assert_eq!(rect(&d, "#main")[2], 800.0);
        assert_eq!(rect(&d, "#follow")[2], 240.0);
        for node in added.into_iter().chain(flags) {
            d.remove(node);
        }
        d.resolve();
        assert_eq!(rect(&d, "#main")[2], 400.0);
        assert_eq!(rect(&d, "#follow")[2], 100.0);
    }

    #[test]
    fn changes_through_the_raw_mutator() {
        use krate_doc::{local_name, ns, QualName};

        let mut d = doc();
        let flag = d.select("#flag").unwrap();
        let maybe = d.select("#maybe").unwrap();
        let class = QualName::new(None, ns!(), local_name!("class"));
        assert_eq!(rect(&d, "#main")[2], 400.0);
        {
            let mut mutator = d.inner_mut().mutate();
            mutator.set_attribute(flag, class.clone(), "flag on");
            mutator.set_attribute(maybe, class.clone(), "wide");
        }
        d.resolve();
        assert_eq!(rect(&d, "#follow")[2], 240.0);
        // `main:not(:has(.wide))` no longer matches.
        assert_eq!(rect(&d, "#main")[2], 800.0);
        d.inner_mut().mutate().clear_attribute(maybe, class);
        d.resolve();
        assert_eq!(rect(&d, "#main")[2], 400.0);
    }
}
