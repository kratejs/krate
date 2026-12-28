//! The accessibility tree: what it says of a page, that it keeps up with changes by
//! looking at little, and that what it is asked goes through the page.

use krate_doc::ax::{Action, Changes, Extent, Id, Node, Role, Tree, Tristate};
use krate_doc::{Doc, Options};
use std::cell::RefCell;
use std::rc::Rc;

fn page(body: &str) -> Doc {
    let mut options = Options::new("/nonexistent", "index.html");
    options.viewport = (800, 600);
    options.fonts.system = true;
    let html = format!("<!doctype html><html lang=en><title>A page</title><body>{body}");
    Doc::load(&html, &options)
}

fn id(doc: &Doc, selector: &str) -> Id {
    Id::of(doc.select(selector).expect(selector))
}

fn node<'a>(doc: &Doc, tree: &'a Tree, selector: &str) -> &'a Node {
    tree.get(id(doc, selector)).expect(selector)
}

fn update(doc: &mut Doc, tree: &mut Tree) -> Changes {
    doc.resolve();
    let changes = tree.update(doc, None, Extent::Places);
    // One that was made now says the same.
    let fresh = Tree::new(doc);
    let (kept, new) = (tree.json(), fresh.json());
    assert_eq!(kept, new, "the tree fell behind the document");
    changes
}

/// Role and name of everything that is told, with its depth.
fn told(tree: &Tree) -> Vec<String> {
    let mut out = Vec::new();
    for id in tree.all() {
        let node = tree.get(id).expect("a node");
        if !node.ignored() && node.role != Role::StaticText {
            out.push(format!("{} {:?}", node.role.name(), node.name));
        }
    }
    out
}

#[test]
fn names_come_from_where_the_standard_says() {
    let mut doc = page(
        r##"
        <button id=content>Save <b>all</b><span aria-hidden=true>!</span></button>
        <button id=label aria-label="Close it" title=x>X</button>
        <span id=a hidden>Hidden <i>words</i></span><span id=b>Shown</span>
        <button id=by aria-labelledby="a b" aria-label=no>X</button>
        <button id=self aria-label=Delete aria-labelledby="self b">X</button>
        <label for=field>Your <em>name</em></label><input id=field placeholder=hint title=tip>
        <label>Around <input id=around value=typed> it</label>
        <input id=hint placeholder=Search>
        <input id=submit type=submit><input id=go type=submit value=Go>
        <img id=pic alt="A cat"><img id=deco alt="">
        <fieldset id=set><legend>Address</legend><input></fieldset>
        <table id=table><caption>Prices</caption><tr><td>1</table>
        <a id=link href=/x><img alt="Home page"></a>
        <h2 id=head>One<br>two</h2>
        <button id=blocks><div>One</div><div>Two</div></button>
        <label>Flash <select id=sel><option>1<option selected>2</select> times</label>
        <label for=times>Volume <input type=range value=30 id=r></label><input id=times type=checkbox>
        <div id=plain aria-label="On a div">x</div>
        <style>#gen::before{content:"Gen "}</style><button id=gen>erated</button>
        <svg id=svg role=img width=9 height=9><title>A chart</title></svg>
        "##,
    );
    let tree = Tree::new(&mut doc);
    for (selector, want) in [
        ("#content", "Save all"),
        ("#label", "Close it"),
        ("#by", "Hidden words Shown"),
        ("#self", "Delete Shown"),
        ("#field", "Your name"),
        ("#hint", "Search"),
        ("#submit", "Submit"),
        ("#go", "Go"),
        ("#pic", "A cat"),
        ("#set", "Address"),
        ("#table", "Prices"),
        ("#link", "Home page"),
        ("#head", "One two"),
        ("#blocks", "One Two"),
        ("#times", "Volume 30"),
        ("#gen", "Gen erated"),
        ("#svg", "A chart"),
        ("html", "A page"),
    ] {
        assert_eq!(node(&doc, &tree, selector).name, want, "{selector}");
    }
    assert_eq!(node(&doc, &tree, "#field").description, "tip");
    assert_eq!(node(&doc, &tree, "#label").description, "x");
    assert!(node(&doc, &tree, "#deco").ignored());
}

#[test]
fn roles_states_and_counts() {
    let mut doc = page(
        r##"
        <header id=top>t</header><article><header id=inner>i</header></article>
        <ul id=list><li id=one>1<li id=two>2</ul>
        <ul role=none><li id=gone>x</ul>
        <h3 id=h3>x</h3><div role=heading id=h>x</div>
        <input type=checkbox id=on checked><input type=checkbox id=off disabled>
        <div role=checkbox aria-checked=mixed id=mixed tabindex=0>m</div>
        <button aria-pressed=true aria-expanded=false aria-haspopup=menu id=b>b</button>
        <details id=d><summary id=s>More</summary>text</details>
        <input required aria-invalid=true readonly id=f>
        <input type=range min=0 max=10 value=4 id=range>
        <input type=RaNgE min=0 max=10 value=4 id=mixedrange>
        <progress value=.5 id=prog></progress>
        <select id=sel><option id=o1>a<option id=o2 selected>b</select>
        <table id=t><thead><tr><th id=c1>A<th>B<tbody><tr><th id=r1 rowspan=2>x<td>1<tr><td id=cell>2</table>
        <div role=alert id=alert>Now</div>
        <a id=here href="#" aria-current=page>here</a>
        <div aria-hidden=true><button id=hidden>x</button></div>
        <div inert><button id=inert>x</button></div>
        <div style="visibility:hidden"><button id=unseen>x</button></div>
        <section id=nameless>x</section><section aria-label=Named id=named>x</section>
        <fieldset disabled><legend><input id=saved></legend><input id=lost></fieldset>
        "##,
    );
    let tree = Tree::new(&mut doc);
    let role = |s: &str| node(&doc, &tree, s).role;
    let state = |s: &str| &node(&doc, &tree, s).state;
    assert_eq!(role("#top"), Role::Banner);
    assert_eq!(role("#inner"), Role::SectionHeader);
    assert_eq!(role("#list"), Role::List);
    assert_eq!(
        (state("#two").position, state("#two").set_size),
        (Some(2), Some(2))
    );
    assert_eq!(role("#gone"), Role::None);
    assert_eq!((state("#h3").level, state("#h").level), (Some(3), Some(2)));
    assert_eq!(state("#on").checked, Some(Tristate::True));
    assert_eq!(
        (state("#off").checked, state("#off").disabled),
        (Some(Tristate::False), true)
    );
    assert_eq!(state("#mixed").checked, Some(Tristate::Mixed));
    assert_eq!(
        (state("#b").pressed, state("#b").expanded),
        (Some(Tristate::True), Some(false))
    );
    assert_eq!(
        (role("#s"), state("#s").expanded),
        (Role::Disclosure, Some(false))
    );
    let field = state("#f");
    assert!(field.required && field.read_only && field.invalid.is_some());
    let range = state("#range").range.expect("a range");
    assert_eq!(role("#mixedrange"), Role::Slider);
    assert_eq!(state("#mixedrange").range, Some(range));
    assert_eq!(
        (range.now, range.min, range.max),
        (Some(4.0), Some(0.0), Some(10.0))
    );
    assert_eq!(state("#prog").range.and_then(|r| r.now), Some(0.5));
    assert_eq!(state("#sel").value.as_deref(), Some("b"));
    assert_eq!(
        (state("#o1").selected, state("#o2").selected),
        (Some(false), Some(true))
    );
    assert_eq!(
        (role("#c1"), role("#r1")),
        (Role::ColumnHeader, Role::RowHeader)
    );
    assert_eq!(
        (state("#cell").row, state("#cell").column),
        (Some(3), Some(2))
    );
    assert_eq!((state("#t").rows, state("#t").columns), (Some(3), Some(2)));
    assert!(state("#alert").live.is_some() && state("#alert").atomic);
    assert!(state("#here").current.is_some());
    for gone in ["#hidden", "#inert"] {
        assert!(tree.get(id(&doc, gone)).is_none(), "{gone}");
    }
    assert!(node(&doc, &tree, "#unseen").ignored());
    assert_eq!(
        (role("#nameless"), role("#named")),
        (Role::Generic, Role::Region)
    );
    assert!(state("#lost").disabled && !state("#saved").disabled);
    assert!(!state("#lost").focusable);
    assert_eq!(node(&doc, &tree, "#o2").name, "b");
}

#[test]
fn text_is_read_by_line_word_and_character() {
    let mut doc = page(
        r#"<p id=p style="width:120px;font:16px/20px monospace">Hello wide   world <b>of</b> words</p>
        <input id=i value="some text"><textarea id=a>one
two</textarea><input id=w type=password value=abc>"#,
    );
    let tree = Tree::new(&mut doc);
    let p = node(&doc, &tree, "#p");
    let first = tree.get(p.children[0]).expect("the text");
    let text = first.text.as_ref().expect("its lines");
    assert_eq!(first.name, "Hello wide world ");
    assert_eq!(text.text, "Hello wide world ");
    assert_eq!(text.runs.len(), 2, "{text:?}");
    let run = &text.runs[0];
    assert_eq!(&text.text[run.range.clone()], "Hello wide ");
    assert_eq!(run.chars.len(), 11);
    assert_eq!(run.words, [0, 6]);
    assert!(run.places[1] > 5.0 && run.places[2] > run.places[1]);
    assert_eq!(text.runs[1].y - run.y, 20.0);
    let field = node(&doc, &tree, "#i").text.as_ref().expect("text");
    assert_eq!((&*field.text, field.runs.len()), ("some text", 1));
    let area = node(&doc, &tree, "#a").text.as_ref().expect("text");
    assert_eq!((&*area.text, area.runs.len()), ("one\ntwo", 2));
    let secret = node(&doc, &tree, "#w");
    assert_eq!(
        secret.text.as_ref().expect("text").text,
        "\u{2022}".repeat(3)
    );
    assert!(!tree.json().contains("abc"));
}

#[test]
fn nothing_is_written_down_while_nobody_listens() {
    let mut doc = page("<p id=p>x</p>");
    let p = doc.select("#p").expect("p");
    doc.set_attribute(p, "aria-label", "y");
    doc.resolve();
    assert!(doc.inner_mut().take_changes().is_empty());
    let tree = Tree::new(&mut doc);
    doc.set_attribute(p, "aria-label", "z");
    assert!(!doc.inner_mut().take_changes().is_empty());
    tree.end(&mut doc);
    doc.set_attribute(p, "aria-label", "y");
    assert!(doc.inner_mut().take_changes().is_empty());
}

#[test]
fn a_change_costs_what_it_changed() {
    let rows: String = (0..2000)
        .map(|i| format!("<li id=r{i}><a href=/{i}>Row {i}</a>"))
        .collect();
    let mut doc = page(&format!(
        "<p id=count>0</p><button id=b>b</button><ul id=l>{rows}</ul>"
    ));
    let mut tree = Tree::new(&mut doc);
    assert!(tree.len() > 6000);
    let b = doc.select("#b").expect("b");
    doc.set_attribute(b, "aria-expanded", "true");
    let changes = update(&mut doc, &mut tree);
    assert_eq!(changes.nodes, [Id::of(b)]);
    assert!(changes.looked < 20, "{} nodes", changes.looked);
    let count = doc.select("#count").expect("count");
    let text = doc.inner().get_node(count).expect("count").children[0];
    doc.set_text(text, "1");
    let changes = update(&mut doc, &mut tree);
    assert!(changes.looked < 20, "{} nodes", changes.looked);
    assert!(changes.nodes.len() < 5, "{:?}", changes.nodes);
    let row = doc.select("#r7 a").expect("a row");
    let text = doc.inner().get_node(row).expect("row").children[0];
    doc.set_text(text, "Seven");
    let changes = update(&mut doc, &mut tree);
    assert_eq!(node(&doc, &tree, "#r7 a").name, "Seven");
    // The list counts its rows, but does not look into them.
    assert!(changes.looked < 20, "{} nodes", changes.looked);
    // Nothing at all.
    assert!(update(&mut doc, &mut tree).is_empty());
    // Scrolling changes one place.
    doc.scroll_viewport_to(0.0, 500.0);
    let changes = update(&mut doc, &mut tree);
    assert_eq!(changes.nodes, [tree.root()]);
}

type Step = Box<dyn Fn(&mut Doc)>;

#[test]
fn the_tree_keeps_up() {
    let mut doc = page(
        r##"<style>.off{display:none}.dim{visibility:hidden}</style>
        <label id=lab for=x>One</label><input id=x><input id=y>
        <button id=by aria-labelledby="n1 n2">x</button><span id=n1>First</span><span id=n2>Second</span>
        <div id=box><ul id=list><li id=a>a<li id=b>b</ul></div><div id=other></div>
        <select id=sel><option id=o1>1<option id=o2>2</select>
        <div id=own aria-owns=owned></div><p id=owned>owned</p>
        <dialog id=dia><p>In front</p><button id=in>ok</button></dialog>
        <details id=det><summary>s</summary><p id=more>more</p></details>
        <p id=para>Some <b id=bold>bold</b> text</p>"##,
    );
    let mut tree = Tree::new(&mut doc);
    let find = |doc: &Doc, s: &str| doc.select(s).expect("found");
    let (lab, x, y) = (find(&doc, "#lab"), find(&doc, "#x"), find(&doc, "#y"));
    let steps: Vec<Step> = vec![
        Box::new(move |d| d.set_text_content(lab, "Two")),
        Box::new(move |d| d.set_attribute(lab, "for", "y")),
        Box::new(|d| {
            let n = d.select("#n1").unwrap();
            d.set_text_content(n, "1st")
        }),
        Box::new(|d| {
            let n = d.select("#n2").unwrap();
            d.set_attribute(n, "class", "off")
        }),
        Box::new(|d| {
            let n = d.select("#n2").unwrap();
            d.set_attribute(n, "id", "n3")
        }),
        Box::new(|d| {
            let n = d.select("#a").unwrap();
            d.set_attribute(n, "class", "dim")
        }),
        Box::new(|d| {
            let (list, other) = (d.select("#list").unwrap(), d.select("#other").unwrap());
            d.inner_mut().mutate().append_children(other, &[list]);
        }),
        Box::new(|d| {
            let n = d.select("#b").unwrap();
            d.inner_mut().mutate().remove_and_drop_node(n);
        }),
        Box::new(|d| {
            let list = d.select("#list").unwrap();
            for i in 0..3 {
                let li = krate_doc::QualName::new(None, krate_doc::ns!(html), "li".into());
                let mut m = d.inner_mut().mutate();
                let item = m.create_element(li, vec![]);
                let text = m.create_text_node(&format!("new {i}"));
                m.append_children(item, &[text]);
                m.append_children(list, &[item]);
            }
        }),
        Box::new(|d| {
            let n = d.select("#sel").unwrap();
            d.select_choose(n, 1);
        }),
        Box::new(|d| {
            let n = d.select("#own").unwrap();
            d.remove_attribute(n, "aria-owns")
        }),
        Box::new(|d| {
            let n = d.select("#own").unwrap();
            d.set_attribute(n, "aria-owns", "para")
        }),
        Box::new(|d| {
            let n = d.select("#bold").unwrap();
            d.set_text_content(n, "much bolder than before")
        }),
        Box::new(|d| {
            let n = d.select("#det").unwrap();
            d.set_attribute(n, "open", "")
        }),
        Box::new(|d| {
            let n = d.select("#dia").unwrap();
            d.set_attribute(n, "open", "");
            krate_doc::toplayer::set_modal(d.inner_mut(), n, true);
        }),
        Box::new(|d| {
            let n = d.select("#dia").unwrap();
            krate_doc::toplayer::set_modal(d.inner_mut(), n, false);
            d.remove_attribute(n, "open");
        }),
        Box::new(move |d| {
            d.focus(x);
            d.insert_text("typed");
        }),
        Box::new(move |d| {
            d.focus(y);
            d.insert_text("more");
        }),
        Box::new(|d| d.set_viewport(300, 400)),
        Box::new(|d| {
            let n = d.select("#box").unwrap();
            d.set_attribute(n, "aria-hidden", "true")
        }),
        Box::new(|d| {
            let n = d.select("body").unwrap();
            d.set_attribute(n, "inert", "")
        }),
        Box::new(|d| {
            let n = d.select("body").unwrap();
            d.remove_attribute(n, "inert")
        }),
    ];
    for (i, step) in steps.iter().enumerate() {
        step(&mut doc);
        println!("step {i}");
        update(&mut doc, &mut tree);
    }
    assert_eq!(node(&doc, &tree, "#y").name, "Two");
    assert_eq!(node(&doc, &tree, "#x").name, "");
    assert_eq!(
        node(&doc, &tree, "#x").state.value.as_deref(),
        Some("typed")
    );
}

/// Listens to events and writes them down.
fn listen(doc: &mut Doc, selector: &str, names: &[&'static str]) -> Rc<RefCell<Vec<String>>> {
    let heard: Rc<RefCell<Vec<String>>> = Rc::default();
    let node = doc.select(selector).expect(selector);
    for name in names {
        let heard = heard.clone();
        doc.add_listener(node, name, false, move |e, _| {
            heard.borrow_mut().push(e.name.to_owned())
        });
    }
    heard
}

#[test]
fn what_is_asked_for_goes_through_the_page() {
    let mut doc = page(
        r#"<button id=b>b</button><input type=checkbox id=c><input id=f value=old><input id=r type=range>
        <button id=dis disabled>x</button><details id=d><summary id=s>s</summary>x</details>
        <p id=p>Select this text</p><div style="height:3000px"></div><button id=far>far</button>"#,
    );
    let tree = Tree::new(&mut doc);
    let ask = |doc: &mut Doc, s: &str, action: Action| {
        let target = tree.target(id(doc, s)).expect(s);
        doc.act(&target, &action)
    };
    let heard = listen(&mut doc, "body", &["click", "input", "focusin", "change"]);
    assert!(ask(&mut doc, "#b", Action::Press));
    assert_eq!(heard.take(), ["click"]);
    assert!(!ask(&mut doc, "#dis", Action::Press));
    assert!(ask(&mut doc, "#c", Action::Press));
    assert_eq!(
        krate_doc::dom::checked(doc.inner(), id(&doc, "#c").node()),
        Some(true)
    );
    heard.take();
    assert!(ask(&mut doc, "#f", Action::SetValue("new".into())));
    let field = doc.select("#f").expect("f");
    assert_eq!(doc.value(field).as_deref(), Some("new"));
    assert_eq!(heard.take(), ["focusin", "input"]);
    let f = id(&doc, "#f");
    assert!(ask(
        &mut doc,
        "#f",
        Action::Select {
            from: (f, 0),
            to: (f, 2)
        }
    ));
    assert_eq!(doc.edit_state().selection, "ne");
    assert!(ask(&mut doc, "#r", Action::Increment));
    let slider = doc.select("#r").expect("r");
    assert_eq!(doc.value(slider).as_deref(), Some("51"));
    assert_eq!(doc.take_effects().select_changed, [slider]);
    assert!(ask(&mut doc, "#s", Action::Expand));
    assert!(
        !ask(&mut doc, "#s", Action::Collapse),
        "the tree does not know it is open yet"
    );
    let text = tree.get(id(&doc, "#p")).expect("p").children[0];
    let target = tree.target(text).expect("the text");
    assert!(doc.act(
        &target,
        &Action::Select {
            from: (text, 7),
            to: (text, 11)
        }
    ));
    assert_eq!(doc.inner().get_selected_text().as_deref(), Some("this"));
    assert!(ask(
        &mut doc,
        "#far",
        Action::ScrollIntoView(Default::default())
    ));
    assert!(doc.viewport_scroll().1 > 1000.0);
}

#[test]
fn a_dialog_hides_what_is_behind_it() {
    let mut doc =
        page("<h1>Behind</h1><dialog id=d open aria-label=Ask><button>Yes</button></dialog>");
    let d = doc.select("#d").expect("d");
    krate_doc::toplayer::set_modal(doc.inner_mut(), d, true);
    doc.resolve();
    let tree = Tree::new(&mut doc);
    assert_eq!(
        told(&tree),
        ["RootWebArea \"A page\"", "dialog \"Ask\"", "button \"Yes\""]
    );
}

#[test]
fn what_is_said_already_is_left_out() {
    let mut doc = page(
        "<label id=l><input type=checkbox id=c>Agree</label><label id=k>Name <input></label>\
         <p id=p><button>a</button> <button>b</button> <b>c</b> <i>d</i></p><pre id=e><b>1</b>\n<b>2</b></pre>",
    );
    let tree = Tree::new(&mut doc);
    let texts = |selector: &str| {
        let children = node(&doc, &tree, selector).children.iter();
        let texts = children
            .filter_map(|c| tree.get(*c))
            .filter(|n| n.role == Role::StaticText);
        texts.map(|n| n.name.clone()).collect::<Vec<_>>()
    };
    assert_eq!(node(&doc, &tree, "#c").name, "Agree");
    assert!(texts("#l").is_empty(), "the checkbox says it");
    assert_eq!(texts("#k"), ["Name "]);
    // Between words, and not beside a button.
    assert_eq!(texts("#p"), [" "]);
    assert_eq!(texts("#e"), ["\n"]);
}

#[test]
fn date_fields_tell_their_segments_in_the_language_of_the_system() {
    let mut doc = page("<input id=d type=date value=2026-03-07><input id=t type=datetime-local>");
    doc.inner_mut().set_locale("de_DE.UTF-8");
    doc.resolve();
    let mut tree = Tree::new(&mut doc);
    let all = told(&tree).join("\n");
    let parts = |from: &str| all.find(from).expect(from);
    assert!(parts("spinbutton \"Day\"") < parts("spinbutton \"Month\""), "{all}");
    assert!(all.contains("button \"Show date picker\""), "{all}");
    assert!(all.contains("spinbutton \"Minutes\"") && !all.contains("AM/PM"), "{all}");
    assert_eq!(node(&doc, &tree, "#d").state.value.as_deref(), Some("2026-03-07"));
    let field = doc.select("#d").expect("the field");
    doc.focus(field);
    update(&mut doc, &mut tree);
    let focused = tree.get(tree.focus()).expect("the segment");
    assert_eq!((focused.name.as_str(), focused.state.value.as_deref()), ("Day", Some("07")));
}
