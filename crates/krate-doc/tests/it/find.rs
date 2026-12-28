//! Find in page.

use krate_doc::{Doc, FindOptions, Found, Options};

fn doc() -> Doc {
    let mut body = String::from(
        "<h1>Finding</h1><p id=a>foo bar <b>Foo</b> baz foo</p>\
         <p style=\"display:none\">foo hidden</p><p style=\"visibility:hidden\">foo unseen</p>\
         <input value=\"foo in a field\">",
    );
    for i in 0..60 {
        body.push_str(&format!("<p>filler {i}</p>"));
    }
    body.push_str("<p id=last>the last foo</p>");
    let html = format!(
        "<!doctype html><html><head><style>body {{ margin: 0; font: 16px/20px sans-serif }}\
         p {{ margin: 0 }}</style></head><body>{body}</body></html>"
    );
    let mut opts = Options::new("/nonexistent", "index.html");
    opts.viewport = (600, 400);
    opts.fonts.system = true;
    let mut doc = Doc::load(&html, &opts);
    doc.settle();
    doc
}

fn found(matches: u32, active: u32) -> Found {
    Found { matches, active }
}

#[test]
fn counts_what_the_page_shows() {
    let mut d = doc();
    // Three in the first paragraph (one of them across an inline element's
    // edge is still one word of the paragraph's text) and one at the end;
    // not the text that is not rendered, not visible, or in a field.
    assert_eq!(d.find("foo", FindOptions::default()), found(4, 1));
    let case = FindOptions {
        match_case: true,
        ..FindOptions::default()
    };
    assert_eq!(d.find("foo", case), found(3, 1));
    assert_eq!(
        d.find("nothing like it", FindOptions::default()),
        found(0, 0)
    );
    assert_eq!(d.find("", FindOptions::default()), found(0, 0));
}

#[test]
fn steps_through_the_matches_and_scrolls_to_them() {
    let mut d = doc();
    let next = FindOptions {
        continue_search: true,
        ..FindOptions::default()
    };
    let back = FindOptions {
        backward: true,
        ..next
    };
    assert_eq!(d.find("foo", next), found(4, 1));
    assert!(d.inner().has_text_selection(), "the match is highlighted");
    assert_eq!(d.viewport_scroll().1, 0.0);
    assert_eq!(d.find("foo", next), found(4, 2));
    assert_eq!(d.find("foo", next), found(4, 3));
    // The last one is far down the page: it is scrolled into view.
    assert_eq!(d.find("foo", next), found(4, 4));
    let last = d.select("#last").unwrap();
    let scroll = d.viewport_scroll().1;
    let y = d.rect(last).unwrap()[1] - scroll;
    assert!(
        scroll > 0.0 && (0.0..=380.0).contains(&y),
        "scroll {scroll}, y {y}"
    );
    // Around the end and back again.
    assert_eq!(d.find("foo", next), found(4, 1));
    assert_eq!(d.find("foo", back), found(4, 4));
    assert_eq!(d.find("foo", back), found(4, 3));
    // Without wrapping the search stops at the ends.
    let stay = FindOptions {
        no_wrap: true,
        ..next
    };
    assert_eq!(d.find("foo", stay), found(4, 4));
    assert_eq!(d.find("foo", stay), found(4, 4));
    // Another text starts over; searching backward starts at the end.
    assert_eq!(d.find("filler", next), found(60, 1));
    assert_eq!(
        d.find(
            "foo",
            FindOptions {
                backward: true,
                ..FindOptions::default()
            }
        ),
        found(4, 4)
    );
    d.stop_find();
    assert!(!d.inner().has_text_selection());
}
