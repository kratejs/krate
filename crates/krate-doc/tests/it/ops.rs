//! The operations a host applies to a loaded page, by marker.

use krate_doc::{ClassMode, Doc, MarkerKind, Options, RangeMode};

// The shape of examples/native-tasks as the compiler emits it.
const PAGE: &str = r#"<!doctype html><html><head><style>
body { margin: 0; font: 16px/20px sans-serif }
li { height: 20px }
.done { height: 10px }
</style></head><body><div id=root><main><h1>Native Tasks</h1>
<p id=open>Open tasks: <!--k:6--><!--/k:6--></p>
<p id=seen>Seen: <!--k:a-->0<!--/k:a--></p>
<ul id=list><!--k:c--><!--/k:c--></ul>
<input data-k=k:d id=title data-kattr-value=k:d /><button data-k=k:e id=add>Add</button>
<input type=checkbox data-k=k:f id=check>
<template data-kc=s><li>row</li></template>
</main></div></body></html>"#;

fn doc() -> Doc {
    let mut opts = Options::new("/nonexistent", "index.html");
    opts.viewport = (800, 600);
    opts.fonts.system = true;
    Doc::load(PAGE, &opts)
}

#[test]
fn marker_index() {
    let d = doc();
    let kinds: Vec<(MarkerKind, &str)> = d
        .markers()
        .list()
        .iter()
        .map(|m| (m.kind, m.id.as_str()))
        .collect();
    assert_eq!(
        kinds,
        [
            (MarkerKind::Range, "6"),
            (MarkerKind::Range, "a"),
            (MarkerKind::Range, "c"),
            (MarkerKind::Element, "d"),
            (MarkerKind::Element, "e"),
            (MarkerKind::Element, "f"),
            (MarkerKind::Template, "s"),
        ]
    );
    assert_eq!(d.find_marker(MarkerKind::Element, "k:e"), d.select("#add"));
    assert_eq!(d.find_marker(MarkerKind::Element, "e"), d.select("#add"));
    assert!(d.find_marker(MarkerKind::Range, "zz").is_none());
    assert_eq!(
        d.find_marker(MarkerKind::Template, "s"),
        d.select("template")
    );
}

#[test]
fn text_and_ranges() {
    let mut d = doc();
    let open = d.find_marker(MarkerKind::Range, "6").unwrap();
    let seen = d.find_marker(MarkerKind::Range, "a").unwrap();
    assert_eq!(d.text_content(seen), "0");
    d.set_text_content(open, "3");
    d.set_text_content(seen, "12");
    assert_eq!(d.text_content(open), "3");
    assert_eq!(d.text_content(d.select("#open").unwrap()), "Open tasks: 3");
    assert_eq!(d.text_content(d.select("#seen").unwrap()), "Seen: 12");
    d.set_text_content(open, "");
    assert_eq!(d.text_content(d.select("#open").unwrap()), "Open tasks: ");

    let h1 = d.select("h1").unwrap();
    d.set_text_content(h1, "Renamed");
    assert_eq!(d.text_content(h1), "Renamed");
}

#[test]
fn rows_in_a_range() {
    let mut d = doc();
    let list = d.find_marker(MarkerKind::Range, "c").unwrap();
    let ul = d.select("#list").unwrap();
    let height = |d: &mut Doc| {
        d.resolve();
        d.rect(ul).unwrap()[3]
    };
    assert_eq!(height(&mut d), 0.0);
    let rows = d.range_html(
        list,
        "<li data-k=k:r1>one</li><li>two</li>",
        RangeMode::Replace,
    );
    assert_eq!(rows.len(), 2);
    assert_eq!(height(&mut d), 40.0);
    assert_eq!(d.find_marker(MarkerKind::Element, "r1"), Some(rows[0]));

    d.range_html(list, "<li>three</li>", RangeMode::Append);
    d.range_html(list, "<li>zero</li>", RangeMode::Prepend);
    assert_eq!(d.text_content(list), "zeroonetwothree");
    assert_eq!(height(&mut d), 80.0);

    let before = d.insert_html_before(rows[1], "<li class=done>half</li>");
    assert_eq!(before.len(), 1);
    assert_eq!(d.text_content(list), "zeroonehalftwothree");
    assert_eq!(height(&mut d), 90.0);

    d.remove(rows[0]);
    assert_eq!(d.text_content(list), "zerohalftwothree");
    assert!(d.find_marker(MarkerKind::Element, "r1").is_none());
    assert_eq!(height(&mut d), 70.0);

    // Removing the range empties it and keeps it usable.
    d.remove(list);
    assert_eq!(height(&mut d), 0.0);
    d.range_html(list, "<li>again</li>", RangeMode::Replace);
    assert_eq!(height(&mut d), 20.0);
}

#[test]
fn attributes_classes_styles_and_state() {
    let mut d = doc();
    let add = d.find_marker(MarkerKind::Element, "e").unwrap();
    d.set_attribute(add, "disabled", "");
    assert_eq!(d.attribute(add, "disabled").as_deref(), Some(""));
    d.remove_attribute(add, "disabled");
    assert_eq!(d.attribute(add, "disabled"), None);

    assert!(d.toggle_class(add, "busy", ClassMode::Toggle));
    assert!(d.toggle_class(add, "primary", ClassMode::Add));
    assert_eq!(d.attribute(add, "class").as_deref(), Some("busy primary"));
    assert!(!d.toggle_class(add, "busy", ClassMode::Toggle));
    assert!(!d.toggle_class(add, "busy", ClassMode::Remove));
    assert_eq!(d.attribute(add, "class").as_deref(), Some("primary"));

    d.set_style_property(add, "width", "321px");
    d.resolve();
    assert_eq!(d.rect(add).unwrap()[2], 321.0);
    d.set_style_property(add, "width", "");
    d.resolve();
    assert_ne!(d.rect(add).unwrap()[2], 321.0);

    let title = d.find_marker(MarkerKind::Element, "d").unwrap();
    d.set_value(title, "Buy milk");
    assert_eq!(d.value(title).as_deref(), Some("Buy milk"));

    let check = d.find_marker(MarkerKind::Element, "f").unwrap();
    assert_eq!(d.checked(check), Some(false));
    d.set_checked(check, true);
    assert_eq!(d.checked(check), Some(true));

    assert!(d.focus(title));
    assert_eq!(d.focused(), Some(title));
    d.blur();
    assert_eq!(d.focused(), None);
}
