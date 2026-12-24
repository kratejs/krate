//! Style sheets as files have them.

use krate_doc::{Doc, Options, Source, ORIGIN};
use std::sync::Arc;

struct Sheet(Vec<u8>);

impl Source for Sheet {
    fn read(&self, url: &str) -> Option<Vec<u8>> {
        (url.strip_prefix(ORIGIN) == Some("/a.css")).then(|| self.0.clone())
    }
}

#[test]
fn style_sheets_in_other_encodings() {
    let css = "/* \u{20ac} */ .\u{e9} { width: 77px }";
    let units: Vec<u16> = std::iter::once(0xfeff).chain(css.encode_utf16()).collect();
    let little = units.iter().flat_map(|u| u.to_le_bytes()).collect();
    let big = units.iter().flat_map(|u| u.to_be_bytes()).collect();
    for bytes in [
        css.as_bytes().to_vec(),
        format!("\u{feff}{css}").into_bytes(),
        little,
        big,
        b"/* \x80 */ .\xe9 { width: 77px }".to_vec(),
    ] {
        let mut options = Options::new("", "index.html");
        options.source = Some(Arc::new(Sheet(bytes.clone())));
        let html = "<link rel=stylesheet href=/a.css><div class='\u{e9}'>x</div>";
        let doc = Doc::load(html, &options);
        let div = doc.select("div").expect("an element");
        let rect = doc.inner().get_client_bounding_rect(div).expect("a box");
        assert_eq!(rect.width, 77.0, "{bytes:?}");
    }
}

/// The queries for what the user chose in the system. Only this test changes the
/// setting, which is the process's.
#[test]
fn media_queries_follow_the_preferences_of_the_user() {
    let html = "<style>div{width:10px;height:10px}\
@media (prefers-reduced-motion: no-preference){#a{width:20px}}\
@media (prefers-reduced-motion: reduce){#a{width:30px}}\
@media (prefers-contrast: more){#b{width:40px}}</style><div id=a></div><div id=b></div>";
    let mut doc = krate_doc::Doc::load(html, &krate_doc::Options::new("", "index.html"));
    let widths = |doc: &mut krate_doc::Doc| {
        doc.resolve();
        ["#a", "#b"].map(|s| {
            let node = doc.select(s).expect(s);
            doc.rect(node).expect(s)[2]
        })
    };
    assert_eq!(widths(&mut doc), [20.0, 10.0]);
    assert!(krate_doc::set_preferences(true, true));
    doc.refresh_media();
    assert_eq!(widths(&mut doc), [30.0, 40.0]);
    assert!(krate_doc::set_preferences(false, false));
    assert!(!krate_doc::set_preferences(false, false));
    doc.refresh_media();
    assert_eq!(widths(&mut doc), [20.0, 10.0]);
}

#[test]
fn removing_a_cloned_style_element_leaves_the_sheet_of_its_original() {
    let html = "<div id=a><style>#x{width:33px}</style></div><div id=x></div>";
    let mut doc = Doc::load(html, &Options::new("", "index.html"));
    let width = |doc: &mut Doc| {
        doc.resolve();
        let x = doc.select("#x").expect("the box");
        doc.rect(x).expect("a box")[2]
    };
    assert_eq!(width(&mut doc), 33.0);
    let holder = doc.select("#a").expect("the holder");
    let style = doc.select("#a style").expect("the style");
    let clone = doc.inner_mut().mutate().deep_clone_node(holder);
    let copy = doc.inner().get_node(clone).expect("the clone").children[0];
    doc.inner_mut().mutate().remove_node(copy);
    assert_eq!(width(&mut doc), 33.0);
    doc.inner_mut().mutate().remove_node(style);
    assert_ne!(width(&mut doc), 33.0);
}

#[test]
fn a_style_property_set_again_keeps_its_place() {
    let html = "<div style='color: red; width: 1px'>x</div>";
    let mut doc = Doc::load(html, &Options::new("", "index.html"));
    let div = doc.select("div").expect("an element");
    for (name, value) in [("color", "blue"), ("height", "2px")] {
        krate_doc::dom::set_style(doc.inner_mut(), div, name, value);
    }
    let style = doc.attribute(div, "style");
    assert_eq!(style.as_deref(), Some("color: blue; width: 1px; height: 2px;"));
}
