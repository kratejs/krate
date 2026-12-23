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
