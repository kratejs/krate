//! Fonts of documents that share those of the system.

use krate_doc::{Doc, Options, Source, ORIGIN};
use std::sync::Arc;

struct Site;

impl Source for Site {
    fn read(&self, url: &str) -> Option<Vec<u8>> {
        (url.strip_prefix(ORIGIN) == Some("/own.otf")).then(|| blitz_dom::BULLET_FONT.to_vec())
    }
}

fn width(style: &str) -> f64 {
    let mut options = Options::new("", "index.html");
    options.source = Some(Arc::new(Site));
    let html = format!(
        "<style>{style} b {{ font: 100px Own, monospace; white-space: pre }}</style><b>\u{2022}\u{2022}\u{2022}\u{2022}</b>"
    );
    let doc = Doc::load(&html, &options);
    let b = doc.select("b").expect("an element");
    doc.inner()
        .get_client_bounding_rect(b)
        .expect("a box")
        .width
}

#[test]
fn a_font_of_a_page_stays_in_its_document() {
    krate_doc::prepare();
    let before = width("");
    let own = width("@font-face { font-family: Own; src: url(/own.otf) }");
    assert_ne!(own, before);
    assert_eq!(width(""), before);
}
