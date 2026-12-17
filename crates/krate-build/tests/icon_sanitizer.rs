//! Icon markup is untrusted (Iconify responses, shared caches): whatever
//! it holds, the inlined `<svg>` parsed by a spec-compliant HTML5 parser
//! (html5ever) has no script-capable element or attribute and loads
//! nothing.

use krate_build::icons::parse_svg;
use scraper::{Html, Node};

/// Bypasses found in review, then a mutation-XSS corpus.
const CORPUS: &[&str] = &[
    r#"<p><style><g title="</style><img src=x onerror=alert(1)>">"#,
    r#"</ /x="><img src=y onerror=alert(2)>">"#,
    r#"<!x="><img src=z onerror=alert(3)>">"#,
    r#"<p><button formaction="javascript:alert(4)">x</button></p>"#,
    r#"<use href="https://evil.example/x.svg#a"/>"#,
    r#"<use xmlns:xlink="http://www.w3.org/1999/xlink" xlink:href="https://evil.example/x.svg#a"/>"#,
    r#"<feImage href="https://evil.example/x.png"/>"#,
    r#"<filter id="f"><feImage href="data:image/svg+xml,&lt;svg onload=alert(5)&gt;"/></filter>"#,
    r#"<path fill="url(https://evil.example/x)" d="M0 0"/>"#,
    r#"<path fill="url( 'https://evil.example/x' )" d="M0 0"/>"#,
    r#"<style>@\69mport url(https://evil.example/x.css)</style>"#,
    r#"<g style="fill:u\72l(https://evil.example/x)"/>"#,
    r#"<g style="background-image:url(https://evil.example/x)"/>"#,
    r#"<g clip-path="url(&quot;https://evil.example/x&quot;)"/>"#,
    r#"<script>alert(6)</script>"#,
    r#"<script href="data:,alert(7)"/>"#,
    r#"<g onload="alert(8)"/>"#,
    r#"<svg onload="alert(9)"/>"#,
    r#"<a href="javascript:alert(10)"><path d="M0 0"/></a>"#,
    r#"<a xmlns:xlink="http://www.w3.org/1999/xlink" xlink:href="javascript:alert(11)"><path d="M0 0"/></a>"#,
    r#"<set attributeName="href" to="javascript:alert(12)"/>"#,
    r#"<animate attributeName="onbegin" values="alert(13)"/>"#,
    r#"<animate attributeName="href" values="javascript:alert(14)"/>"#,
    r#"<foreignObject><iframe srcdoc="&lt;script&gt;alert(15)&lt;/script&gt;"/></foreignObject>"#,
    r#"<foreignObject><body xmlns="http://www.w3.org/1999/xhtml"><img src="x" onerror="alert(16)"/></body></foreignObject>"#,
    r#"<image href="https://evil.example/x.png"/>"#,
    r#"<title><![CDATA[</title><img src=x onerror=alert(17)>]]></title>"#,
    r#"<desc><![CDATA[</desc><script>alert(18)</script>]]></desc>"#,
    r#"<text>&lt;/text&gt;&lt;img src=x onerror=alert(19)&gt;</text>"#,
    r#"<g><![CDATA[<img src=x onerror=alert(20)>]]></g>"#,
    r#"<title>&lt;/title&gt;&lt;style&gt;&lt;/style&gt;&lt;img src=x onerror=alert(21)&gt;</title>"#,
    r#"<g id="a&quot; onload=&quot;alert(22)"/>"#,
    r#"<g class="x&quot;&gt;&lt;img src=x onerror=alert(23)&gt;"/>"#,
    r#"<path d="M0 0&quot;/&gt;&lt;img src=x onerror=alert(24)&gt;"/>"#,
    r#"<!--><img src=x onerror=alert(25)>-->"#,
    r#"<?xml-stylesheet href="https://evil.example/x.css"?><g/>"#,
    r#"<!DOCTYPE svg [<!ENTITY x "&lt;img src=x onerror=alert(26)&gt;">]><g>&x;</g>"#,
    r#"<math><mtext><table><mglyph><style><img src=x onerror=alert(27)>"#,
    r#"<svg></p><style><a id="</style><img src=1 onerror=alert(28)>">"#,
    r#"<noscript><p title="</noscript><img src=x onerror=alert(29)>">"#,
    r#"<svg><svg onload="alert(30)"/></svg>"#,
    r#"<g xmlns:h="http://www.w3.org/1999/xhtml"><h:img src="x" onerror="alert(31)"/></g>"#,
    r#"<pattern id="p" href="https://evil.example/p.svg#p"/>"#,
    r#"<linearGradient id="l" xmlns:xlink="http://www.w3.org/1999/xlink" xlink:href="https://evil.example/l.svg#l"/>"#,
    r#"<path d="M0 0" filter="url(#f) url(https://evil.example/f)"/>"#,
    r#"<path d="M0 0" style="fill:red;;behavior:url(x.htc)"/>"#,
    r#"<path d="M0 0" style="fill:expression(alert(32))"/>"#,
    r#"<text x="0">&#x3c;script&#x3e;alert(33)&#x3c;/script&#x3e;</text>"#,
    "<path d=\"M0 0\" fill=\"red\u{0}\" onload\u{0}=\"alert(34)\"/>",
];

const SVG_ALLOWED: &[&str] = &[
    "svg",
    "g",
    "defs",
    "symbol",
    "path",
    "circle",
    "ellipse",
    "line",
    "polyline",
    "polygon",
    "rect",
    "lineargradient",
    "radialgradient",
    "stop",
    "pattern",
    "clippath",
    "mask",
    "marker",
    "use",
    "title",
    "desc",
    "text",
    "tspan",
    "filter",
    "feblend",
    "fecolormatrix",
    "fecomponenttransfer",
    "fecomposite",
    "fedropshadow",
    "feflood",
    "fefunca",
    "fefuncb",
    "fefuncg",
    "fefuncr",
    "fegaussianblur",
    "feimage",
    "femerge",
    "femergenode",
    "femorphology",
    "feoffset",
    "fetile",
];

/// The inlined `<svg>` as the build writes it.
fn inline(icon: &krate_build::icons::Icon) -> String {
    let mut out = String::from("<svg xmlns=\"http://www.w3.org/2000/svg\"");
    if !icon.view_box.is_empty() {
        out.push_str(&format!(
            " viewBox=\"{}\"",
            krate_diag::escape::html_attr(&icon.view_box)
        ));
    }
    for (k, v) in &icon.paint {
        out.push_str(&format!(" {k}=\"{}\"", krate_diag::escape::html_attr(v)));
    }
    out.push('>');
    out.push_str(&icon.inner);
    out.push_str("</svg>");
    out
}

fn assert_inert(input: &str, html: &str) {
    let doc = Html::parse_document(&format!(
        "<!DOCTYPE html><html><head></head><body><p>{html}</p></body></html>"
    ));
    for node in doc.tree.nodes() {
        let Node::Element(e) = node.value() else {
            continue;
        };
        let name = e.name().to_ascii_lowercase();
        let ns = &*e.name.ns;
        let html_ok = ns == "http://www.w3.org/1999/xhtml"
            && matches!(name.as_str(), "html" | "head" | "body" | "p");
        let svg_ok = ns == "http://www.w3.org/2000/svg" && SVG_ALLOWED.contains(&name.as_str());
        assert!(
            html_ok || svg_ok,
            "{input}\nproduced <{name}> ({ns}) in\n{html}"
        );
        for (k, v) in e.attrs() {
            let k = k.to_ascii_lowercase();
            let v = v.to_ascii_lowercase();
            assert!(!k.starts_with("on"), "{input}\nproduced {k}= in\n{html}");
            assert!(
                !matches!(
                    k.as_str(),
                    "src" | "srcdoc" | "action" | "formaction" | "xlink:href"
                ),
                "{input}\nproduced {k}= in\n{html}"
            );
            if k == "href" {
                assert!(v.starts_with('#'), "{input}\nproduced href={v} in\n{html}");
            }
            assert!(
                !v.contains("javascript:") && !v.contains("data:") && !v.contains('\\'),
                "{input}\nproduced {k}={v} in\n{html}"
            );
            for part in v.split("url(").skip(1) {
                let target = part.trim_start().trim_start_matches(['"', '\'']);
                assert!(
                    target.starts_with('#'),
                    "{input}\nproduced {k}={v} in\n{html}"
                );
            }
        }
    }
}

#[test]
fn hostile_icon_markup_is_inert_in_the_page() {
    let mut accepted = 0;
    for input in CORPUS {
        // As inner markup of a document, and bare (older caches).
        for data in [
            format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\">{input}</svg>"
            ),
            format!("<g>{input}</g>"),
            (*input).to_owned(),
        ] {
            // A document that is not well-formed is refused: nothing is
            // inlined and the build reports it.
            if let Ok(icon) = parse_svg(&data) {
                accepted += 1;
                assert_inert(input, &inline(&icon));
            }
        }
    }
    assert!(accepted > 40, "only {accepted} inputs were accepted");
}

#[test]
fn ordinary_icons_keep_their_drawing() {
    let icon = parse_svg(
        r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#fff"/><stop offset="1" stop-color="#000" stop-opacity=".5"/></linearGradient><clipPath id="c"><rect width="24" height="24" rx="4"/></clipPath></defs><g clip-path="url(#c)" fill="url(#g)"><path d="M3 9l9-7 9 7v11a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" fill-rule="evenodd"/><circle cx="12" cy="12" r="3" style="fill:currentColor;opacity:.4"/></g><use xlink:href="#c"/><title>Home &amp; garden</title></svg>"##,
    )
    .unwrap();
    assert_eq!(icon.view_box, "0 0 24 24");
    assert_eq!(
        icon.paint,
        vec![
            ("fill".to_owned(), "none".to_owned()),
            ("stroke".to_owned(), "currentColor".to_owned()),
            ("stroke-width".to_owned(), "2".to_owned())
        ]
    );
    assert_eq!(
        icon.inner,
        r##"<defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#fff" /><stop offset="1" stop-color="#000" stop-opacity=".5" /></linearGradient><clipPath id="c"><rect width="24" height="24" rx="4" /></clipPath></defs><g clip-path="url(#c)" fill="url(#g)"><path d="M3 9l9-7 9 7v11a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" fill-rule="evenodd" /><circle cx="12" cy="12" r="3" style="fill:currentColor;opacity:.4" /></g><use href="#c" /><title>Home &amp; garden</title>"##
    );
    assert_inert("ordinary", &inline(&icon));
}
