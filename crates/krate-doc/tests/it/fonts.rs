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

/// A context keeps what its lists of families came to, until it gets another font.
#[test]
fn a_font_that_comes_later_is_used() {
    use parley::fontique::{Blob, Collection, CollectionOptions, FontInfoOverride, SourceCache};
    let mut fonts = parley::FontContext {
        collection: Collection::new(CollectionOptions {
            shared: false,
            system_fonts: false,
        })
        .into(),
        source_cache: SourceCache::default(),
    };
    let mut texts = parley::LayoutContext::<[u8; 4]>::new();
    let mut width = |fonts: &mut parley::FontContext| {
        let mut builder = texts.ranged_builder(fonts, "\u{2022}\u{2022}", 1., false);
        let list = parley::FontFamily::Source("Nowhere, Own".into());
        builder.push_default(parley::StyleProperty::FontFamily(list));
        let mut text = builder.build("\u{2022}\u{2022}");
        text.break_all_lines(None);
        text.width()
    };
    assert_eq!((width(&mut fonts), width(&mut fonts)), (0., 0.));
    let own = FontInfoOverride {
        family_name: Some("Own"),
        ..Default::default()
    };
    let bytes = Blob::new(Arc::new(blitz_dom::BULLET_FONT) as _);
    fonts.collection.register_fonts(bytes, Some(own));
    let own = width(&mut fonts);
    assert!(own > 0.);
    assert_eq!(width(&mut fonts), own);
}
