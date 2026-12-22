//! Pages that take more memory than they need. The pictures are the cases of
//! `lean_test.go`; Go has no tests for the rest.

use std::io::Cursor;

use krate_config::native::NativeConfig;
use krate_diag::Diagnostic;
use krate_native::lean;
use krate_native::placement::analyze;

use crate::common::{Files, files, places};

fn png(width: u32, height: u32) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    let picture = image::RgbaImage::new(width, height);
    picture
        .write_to(&mut out, image::ImageFormat::Png)
        .expect("a picture");
    out.into_inner()
}

fn warnings(f: &Files) -> Vec<Diagnostic> {
    let project = f.project();
    let all = lean::check(&project, &analyze(&project));
    assert!(all.iter().all(Diagnostic::is_warning), "{all:#?}");
    all
}

fn native(f: Files, change: impl FnOnce(&mut NativeConfig)) -> Files {
    f.with(|c| change(c.native.get_or_insert_default()))
}

#[test]
fn pictures_larger_than_they_are_shown() {
    let f = files(&[
        (
            "src/pages/a.tsx",
            r#"export default () => <img src="/photo.png" width="120" height="80" />"#,
        ),
        (
            "src/pages/b.tsx",
            "export default () => <img src=\"/icon.png\" width={48} height={48} />",
        ),
        (
            "src/pages/c.tsx",
            "export default () => <img src=\"/exact.png\" style={{ width: 200 }} />",
        ),
        (
            "src/pages/d.tsx",
            r#"export default () => <img src="/photo.png" />"#,
        ),
        (
            "src/pages/e.tsx",
            "export default () => <img src=\"https://example.com/x.png\" width={10} />",
        ),
        (
            "src/pages/f.tsx",
            "import hero from \"../hero.png\"; export default () => <img src={hero} width={100} />",
        ),
    ]);
    f.write("public/photo.png", png(1200, 800));
    f.write("public/icon.png", png(96, 96));
    f.write("public/exact.png", png(400, 400));
    f.write("src/hero.png", png(1200, 800));
    let found = warnings(&f);
    assert_eq!(
        places(&found),
        ["KR7270 src/pages/a.tsx:1", "KR7270 src/pages/f.tsx:1"]
    );
    assert!(
        found[0]
            .message
            .starts_with("public/photo.png is 1200x800 px but is shown at 120x80;"),
        "{}",
        found[0].message
    );
    assert!(
        found[1]
            .message
            .starts_with("src/hero.png is 1200x800 px but is shown at 100xauto;")
    );
    // Twice the size is fine unless the app says otherwise.
    let f = native(f, |n| n.lean.image_ratio = 1.0);
    assert!(places(&warnings(&f)).contains(&"KR7270 src/pages/c.tsx:1".to_owned()));
}

#[test]
fn stylesheets() {
    let f = files(&[(
        "src/app.css",
        "/* a { will-change: transform }\n*/\n@import url(\"https://fonts.googleapis.com/css2?family=X;y\");\n@font-face { font-family: \"Inter\"; src: url(inter.woff2) }\n@font-face { font-family: \"Lucide\"; src: url(l.woff2) }\n.a { backdrop-filter: blur(4px); -webkit-backdrop-filter: blur(4px) }\n.b { filter: blur(1rem) }\n@keyframes k { from { filter: blur(2px) } to { filter: none } }\ndiv, .c { box-shadow: 0 0 30px 12px rgba(0, 0, 0, .5) }\n.d { box-shadow: 0 0 90px #000 }\np { box-shadow: 0 1px 2px rgb(100 100 100) }\n* { will-change: transform }\n.e { background: url(\"data:image/svg+xml;utf8,<svg style='a:b;'>\"); will-change: opacity }\n",
    )]);
    assert_eq!(
        places(&warnings(&f)),
        [
            "KR7272 src/app.css:3",
            "KR7272 src/app.css:4",
            "KR7273 src/app.css:6",
            "KR7273 src/app.css:7",
            "KR7273 src/app.css:8",
            "KR7273 src/app.css:9",
            "KR7273 src/app.css:12",
        ]
    );
    let f = native(f, |n| n.lean.ignore = vec![" kr7273 ".into()]);
    assert_eq!(places(&warnings(&f)).len(), 2);
}

#[test]
fn styles_of_components() {
    let f = files(&[
        (
            "src/a.tsx",
            "import '@fontsource/inter';\nexport const A = () => <>\n<b className=\"hover:backdrop-blur-md p-1\"/>\n<b className=\"backdrop-blur-none\"/>\n<b class={`x blur-xl`}/>\n<b style={{ backdropFilter: 'blur(2px)' }}/>\n<b style={{ filter: 'blur(20px)' }}/>\n<b style={{ filter: 'blur(2px)' }}/>\n</>;\n",
        ),
        (
            "src/b.tsx",
            "import '@fontsource/inter';\nexport const b = 1;\n",
        ),
    ]);
    assert_eq!(
        places(&warnings(&f)),
        [
            "KR7272 src/a.tsx:1",
            "KR7273 src/a.tsx:3",
            "KR7273 src/a.tsx:5",
            "KR7273 src/a.tsx:6",
            "KR7273 src/a.tsx:7",
        ]
    );
    let line = "<b style={{ willChange: 'transform' }}/>\n";
    for (count, told) in [(4, 0), (5, 1)] {
        let text = format!("export const A = () => <>\n{}</>;\n", line.repeat(count));
        let found = warnings(&files(&[("src/a.tsx", &text)]));
        assert_eq!(found.len(), told, "{found:#?}");
        assert!(
            found
                .iter()
                .all(|w| w.line == 2 && w.message.contains("in 5 places"))
        );
    }
}

#[test]
fn long_lists_and_data() {
    let list = |before: &str, list: &str| {
        let text = format!(
            "import {{ all }} from './db.host';\nimport {{ ui }} from './ui';\n{before}\nexport const L = () => <ul>{{{list}.map((x) => <li>{{x}}</li>)}}</ul>;\n"
        );
        let f = files(&[
            ("src/l.tsx", &*text),
            ("src/db.host.ts", "export const all = async () => [];\n"),
            ("src/ui.ts", "export const ui = () => [];\n"),
        ]);
        places(&warnings(&f)).len()
    };
    let hundred = "const rows = Array.from({ length: 101 });";
    for (before, of, told) in [
        (hundred, "rows", 1),
        (hundred, "rows.filter(Boolean).toSorted()", 1),
        (hundred, "rows.slice(0, 20)", 0),
        ("const rows = new Array(100).fill(0);", "rows", 0),
        ("const rows = await all();", "rows", 1),
        ("const r = await all(); const rows = r.items;", "rows", 1),
        ("const rows = ui();", "rows", 0),
        (
            "import V from 'react-window'; const rows = await all();",
            "rows",
            0,
        ),
    ] {
        assert_eq!(list(before, of), told, "{before} {of}");
    }
    let data = |n: usize| {
        format!(
            "export const p = 'data:image/png;base64,{}';\n",
            "A".repeat(n)
        )
    };
    let f = files(&[("src/a.ts", &*data(30_000)), ("src/b.ts", &*data(20_000))]);
    let found = warnings(&f);
    assert_eq!(places(&found), ["KR7271 src/a.ts:1"]);
    assert!(
        found[0].message.contains("about 22 KiB"),
        "{}",
        found[0].message
    );
}
