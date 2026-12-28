//! A line's baseline is a CSS position, even on a high-density screen.

use krate_doc::{Doc, Options};

#[test]
fn text_baselines_do_not_move_with_display_density() {
    let root =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/base-docs-theme/src");
    let mut opts = Options::new(root, "index.html");
    opts.viewport = (180, 160);
    let mut positions = Vec::new();
    for scale in [1, 2] {
        opts.scale = scale as f32;
        let mut doc = Doc::load(
            "<!doctype html><style>\
             @font-face{font-family:Inter;src:url(/fonts/inter.woff2);font-weight:100 900}\
             body{margin:0;font:350 13px/64px Inter}\
             i{display:inline-block;width:3px;height:1px;background:black}</style>\
             <div>probe<i id=fixed></i></div>\
             <div style='line-height:normal'>probe<i id=normal></i></div>\
             <div style='font-size:21px'>probe<i id=large></i></div>",
            &opts,
        );
        doc.settle();
        assert!(doc.net_log().missing.is_empty());
        let tops =
            ["#fixed", "#normal", "#large"].map(|id| doc.rect(doc.select(id).unwrap()).unwrap()[1]);
        positions.push(tops);
        let image = doc.render_viewport();
        assert_eq!((image.width, image.height), (180 * scale, 160 * scale));
    }
    assert_eq!(positions[0], positions[1]);
}
