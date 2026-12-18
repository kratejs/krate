//! Go's jsxedit tests (internal/jsxedit/jsxedit_test.go) with its fixtures
//! and golden files.

use super::*;

fn testdata(name: &str) -> String {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/jsxedit")
        .join(name);
    let src = std::fs::read_to_string(p).unwrap().replace("\r\n", "\n");
    if name.starts_with("crlf") {
        src.replace('\n', "\r\n")
    } else {
        src
    }
}

fn loc_of(src: &str, needle: &str) -> (usize, usize) {
    let i = src.find(needle).unwrap_or_else(|| panic!("no {needle:?}"));
    let f = File::parse("x.tsx", src).unwrap();
    let p = f.point(i);
    (p.line, p.col)
}

#[test]
fn inspect_card() {
    let src = testdata("card.tsx");
    let f = File::parse("src/components/Card.tsx", &src).unwrap();
    let (line, col) = loc_of(&src, "<article");
    let inn = inspect(&f, line, col).unwrap();
    assert!(
        inn.tag == "article" && inn.intrinsic && !inn.self_closing && !inn.in_map && !inn.in_cond
    );
    assert_eq!(inn.attributes.len(), 2);
    assert_eq!(inn.attributes[0].kind, "string");
    assert_eq!(inn.attributes[0].value, "card shadow");
    assert_eq!(inn.attributes[1].kind, "expression");
    assert_eq!(inn.attributes[1].expression, "tone");
    let ci = inn.class_name.as_ref().unwrap();
    assert!(ci.editable);
    assert_eq!(ci.tokens, ["card", "shadow"]);
    let kinds: Vec<String> = inn
        .children
        .iter()
        .map(|c| format!("{}:{}", c.kind, c.tag))
        .collect();
    assert_eq!(
        kinds.join(" "),
        "element:h2 element:img element:p element:ul element:Badge element:footer"
    );
    let c = inn.component.as_ref().unwrap();
    assert!(c.name == "Card" && c.exported && !c.default);
    assert_eq!(inn.imports.len(), 1);
    assert_eq!(inn.imports[0].from, "../components/Badge");
    assert_eq!(inn.imports[0].names[0].name, "Badge");
    let got = &src[inn.range.start.offset..inn.range.end.offset];
    assert!(got.starts_with("<article") && got.ends_with("</article>"));
    assert_eq!((inn.range.end.line, inn.range.end.col), (line + 17, 15));

    let (line, col) = loc_of(&src, "<h2");
    let h2 = inspect(&f, line, col).unwrap();
    assert_eq!(h2.children.len(), 1);
    assert_eq!(h2.children[0].text, "Hello & welcome");
    assert_eq!(
        &src[h2.children[0].range.start.offset..h2.children[0].range.end.offset],
        "Hello &amp; welcome"
    );
    assert!(h2.movable);
    assert_eq!(h2.parent.as_ref().unwrap().tag, "article");
    assert_eq!(h2.siblings.len(), 5);

    let (line, col) = loc_of(&src, "<li");
    let li = inspect(&f, line, col).unwrap();
    assert!(li.in_map && !li.movable);
    assert_eq!(li.dyn_, ["map"]);

    let (line, col) = loc_of(&src, "<footer");
    let ft = inspect(&f, line, col).unwrap();
    let st = ft.style.as_ref().unwrap();
    assert!(st.editable && st.entries.len() == 2);
    assert_eq!(st.entries[0].name, "color");
    assert_eq!(st.entries[0].value, "red");
    assert_eq!(st.entries[1].expression, "4");

    let (line, col) = loc_of(&src, "<span");
    let sp = inspect(&f, line, col).unwrap();
    let ci = sp.class_name.as_ref().unwrap();
    assert!(ci.kind == "template" && !ci.editable);
    assert_eq!(ci.tokens, ["x", "y"]);
    let err = inspect(&f, line, col + 1).unwrap_err();
    assert!(err.contains("<span> at"), "{err}");
}

struct Case {
    name: &'static str,
    file: &'static str,
    at: &'static str,
    ops: &'static str,
    target: &'static str,
    err: &'static str,
}

const fn case(name: &'static str, file: &'static str, at: &'static str, ops: &'static str) -> Case {
    Case {
        name,
        file,
        at,
        ops,
        target: "",
        err: "",
    }
}

#[test]
fn edits_match_go_goldens() {
    let mut cases = vec![
        case(
            "set-attr-self-closing",
            "card.tsx",
            "<img",
            r#"[{"op":"setAttr","name":"alt","value":{"string":"A \"cat\""}}]"#,
        ),
        case(
            "set-attr-replace-expression",
            "card.tsx",
            "<article",
            r#"[{"op":"setAttr","name":"data-tone","value":{"expression":"tone ?? \"info\""}}]"#,
        ),
        case(
            "set-attr-multiline",
            "card.tsx",
            "<p",
            r#"[{"op":"setAttr","name":"role","value":{"string":"note"}},{"op":"removeAttr","name":"id"}]"#,
        ),
        case(
            "set-class",
            "card.tsx",
            "<article",
            r#"[{"op":"setClass","add":["p-4","card"],"remove":["shadow"]}]"#,
        ),
        case(
            "set-class-new",
            "card.tsx",
            "<h2",
            r#"[{"op":"removeAttr","name":"class"},{"op":"setClass","add":["big"]}]"#,
        ),
        case(
            "set-style-merge",
            "card.tsx",
            "<footer",
            r#"[{"op":"setStyle","set":{"color":"blue","paddingTop":"8px"}}]"#,
        ),
        case(
            "set-style-remove",
            "card.tsx",
            "<footer",
            r#"[{"op":"setStyle","remove":["color"],"set":{"--gap":"2px"}}]"#,
        ),
        case(
            "set-style-create",
            "card.tsx",
            "<h2",
            r##"[{"op":"setStyle","set":{"fontSize":"20px","color":"#333"}}]"##,
        ),
        case(
            "set-text-entities",
            "card.tsx",
            "<h2",
            r#"[{"op":"setText","index":0,"text":"Tom & Jerry <3 {x}"}]"#,
        ),
        case(
            "set-text-multiline",
            "card.tsx",
            "<p",
            r#"[{"op":"setText","index":0,"text":"Other text"}]"#,
        ),
        Case {
            target: "<ul",
            ..case(
                "move-after",
                "card.tsx",
                "<h2",
                r#"[{"op":"move","after":@}]"#,
            )
        },
        Case {
            target: "<img",
            ..case(
                "move-before",
                "card.tsx",
                "<footer",
                r#"[{"op":"move","before":@}]"#,
            )
        },
        case(
            "remove-keeps-comment",
            "card.tsx",
            "<h2",
            r#"[{"op":"remove"}]"#,
        ),
        case(
            "insert-last-child-imports",
            "card.tsx",
            "<footer",
            r#"[{"op":"insert","position":"lastChild","jsx":"<Badge label=\"b\" />\n<Chip />","imports":[{"from":"../components/Badge","names":["Badge","BadgeGroup"]},{"from":"../components/Chip","names":["Chip"]}]}]"#,
        ),
        case(
            "insert-first-child-self-closing",
            "card.tsx",
            "<Badge",
            r#"[{"op":"insert","position":"firstChild","jsx":"<span>x</span>"}]"#,
        ),
        case(
            "insert-block-self-closing",
            "nested.tsx",
            "<Card.Footer",
            r#"[{"op":"insert","position":"lastChild","jsx":"<div>\n  <b>x</b>\n</div>"}]"#,
        ),
        case(
            "nested-components",
            "nested.tsx",
            "<Card.Body",
            r#"[{"op":"setAttr","name":"padded","value":{"expression":"true"}},{"op":"insert","position":"firstChild","jsx":"<Card.Title>T</Card.Title>"}]"#,
        ),
        Case {
            target: "<Card.Body",
            ..case(
                "nested-move-generic",
                "nested.tsx",
                "<Card.Footer",
                r#"[{"op":"move","before":@}]"#,
            )
        },
        case(
            "insert-before",
            "card.tsx",
            "<ul",
            r#"[{"op":"insert","position":"before","jsx":"<hr />","imports":[{"from":"react","default":"React"}]}]"#,
        ),
        case(
            "crlf",
            "crlf.tsx",
            "<p",
            r#"[{"op":"setText","index":0,"text":"Hello"},{"op":"setStyle","set":{"margin":"0"}},{"op":"setAttr","name":"id","value":{"string":"x"}}]"#,
        ),
        Case {
            target: "<p",
            ..case(
                "crlf-move",
                "crlf.tsx",
                "<hr",
                r#"[{"op":"move","before":@}]"#,
            )
        },
        case(
            "extract",
            "extract.tsx",
            "<section",
            r#"[{"op":"extractComponent","name":"Hero","path":"src/components/Hero.tsx"}]"#,
        ),
    ];
    let errs = [
        (
            "err-class-template",
            "card.tsx",
            "<span",
            r#"[{"op":"setClass","add":["z"]}]"#,
            "",
            "template literal",
        ),
        (
            "err-style-expression",
            "crlf.tsx",
            "<hr",
            r#"[{"op":"setAttr","name":"style","value":{"expression":"s"}},{"op":"setStyle","set":{"color":"red"}}]"#,
            "",
            "not an object literal",
        ),
        (
            "err-text-not-text",
            "card.tsx",
            "<article",
            r#"[{"op":"setText","index":0,"text":"x"}]"#,
            "",
            "not text",
        ),
        (
            "err-move-map",
            "card.tsx",
            "<li",
            r#"[{"op":"move","after":@}]"#,
            "<ul",
            ".map callback",
        ),
        (
            "err-move-parent",
            "card.tsx",
            "<span",
            r#"[{"op":"move","after":@}]"#,
            "<h2",
            "same parent",
        ),
        (
            "err-remove-root",
            "card.tsx",
            "<article",
            r#"[{"op":"remove"}]"#,
            "",
            "not a child",
        ),
        (
            "err-extract-local",
            "extract.tsx",
            "<aside",
            r#"[{"op":"extractComponent","name":"Side","path":"src/components/Side.tsx"}]"#,
            "",
            "uses n",
        ),
        (
            "err-bad-expression",
            "card.tsx",
            "<img",
            r#"[{"op":"setAttr","name":"alt","value":{"expression":"a +"}}]"#,
            "",
            "not a valid expression",
        ),
        (
            "err-atomic",
            "card.tsx",
            "<img",
            r#"[{"op":"setAttr","name":"alt","value":{"string":"a"}},{"op":"setText","index":3,"text":"x"}]"#,
            "",
            "ops[1]",
        ),
        (
            "err-void-children",
            "card.tsx",
            "<img",
            r#"[{"op":"insert","position":"firstChild","jsx":"<b />"}]"#,
            "",
            "void element",
        ),
        (
            "err-style-kebab",
            "card.tsx",
            "<img",
            r#"[{"op":"setStyle","set":{"font-size":"1px"}}]"#,
            "",
            "camelCase",
        ),
    ];
    for (name, file, at, ops, target, err) in errs {
        cases.push(Case {
            name,
            file,
            at,
            ops,
            target,
            err,
        });
    }
    let mut failures = Vec::new();
    for c in &cases {
        let src = testdata(c.file);
        let (line, col) = loc_of(&src, c.at);
        let mut ops = c.ops.to_owned();
        if !c.target.is_empty() {
            let (tl, tc) = loc_of(&src, c.target);
            ops = ops.replacen('@', &format!(r#"{{"line":{tl},"col":{tc}}}"#), 1);
        }
        let raw: serde_json::Value = serde_json::from_str(&ops).unwrap();
        let list = decode_ops(&raw).unwrap();
        let rel = format!("src/pages/{}", c.file);
        let res = edit(&rel, &src, line, col, &list, Env::default());
        if !c.err.is_empty() {
            match res {
                Err(e) if e.contains(c.err) => {}
                other => failures.push(format!(
                    "{}: want error {:?}, got {:?}",
                    c.name,
                    c.err,
                    other.map(|r| r.files)
                )),
            }
            continue;
        }
        let res = match res {
            Ok(r) => r,
            Err(e) => {
                failures.push(format!("{}: {e}", c.name));
                continue;
            }
        };
        let mut out = String::new();
        for p in &res.order {
            if res.order.len() > 1 {
                out.push_str(&format!("==> {p}\n"));
            }
            out.push_str(&res.files[p]);
        }
        if c.file.starts_with("crlf") {
            if out.matches('\n').count() != out.matches("\r\n").count() {
                failures.push(format!("{}: LF line ends in a CRLF file", c.name));
            }
            out = out.replace("\r\n", "\n");
        }
        let want = testdata(&format!("golden/{}.tsx", c.name)).replace("\r\n", "\n");
        if out != want {
            failures.push(format!("{}:\n--- got\n{out}\n--- want\n{want}", c.name));
        }
        if res.loc.is_none() && !c.ops.contains("remove\"}") {
            failures.push(format!("{}: no location after the edit", c.name));
        }
    }
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures.join("\n\n")
    );
}
