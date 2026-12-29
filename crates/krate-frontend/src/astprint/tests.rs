use super::*;
use crate::astdoc::encode_program;
use oxc_allocator::Allocator;
use oxc_parser::Parser;
use oxc_span::SourceType;

fn parse_doc(src: &str) -> Result<Value, String> {
    let alloc = Allocator::default();
    let ret = Parser::new(&alloc, src, SourceType::tsx()).parse();
    if let Some(e) = ret.diagnostics.first() {
        return Err(format!("{e}"));
    }
    Ok(encode_program(&ret.program, src))
}

/// The document without positions, which printing cannot keep. A JSX
/// text child the printer wrote as a string container is folded back, and
/// type assertions (erased by printing) are unwrapped.
fn shape(v: &Value) -> Value {
    match v {
        Value::Object(m) if m.get("kind").and_then(Value::as_str) == Some("TypeAssertion") => {
            m.get("expr").map_or(Value::Null, shape)
        }
        Value::Object(m) => {
            if m.get("kind").and_then(Value::as_str) == Some("JSXExprContainer")
                && let Some(e) = m.get("expression")
                && e.get("kind").and_then(Value::as_str) == Some("Literal")
                && e.get("literalKind").and_then(Value::as_u64) == Some(STRING_LIT)
            {
                return serde_json::json!({"kind": "JSXText", "value": e["value"]});
            }
            Value::Object(
                m.iter()
                    .filter(|(k, _)| {
                        !matches!(
                            k.as_str(),
                            "position" | "start" | "end" | "nameEnd" | "offset" | "src"
                        )
                    })
                    // The pattern text follows the source's quoting; the
                    // target carries the pattern.
                    .filter(|(k, _)| {
                        k.as_str() != "pattern" || m.get("target").is_none_or(Value::is_null)
                    })
                    .map(|(k, v)| (k.clone(), shape(v)))
                    .collect(),
            )
        }
        Value::Array(a) => Value::Array(a.iter().map(shape).collect()),
        other => other.clone(),
    }
}

/// Prints `src`'s document, reparses the output and checks that it
/// describes the same program.
fn round_trip(src: &str) -> String {
    let doc = parse_doc(src).unwrap();
    let out = print_program(&doc).unwrap();
    let again = parse_doc(&out).unwrap_or_else(|e| panic!("reparse failed: {e}\n{out}"));
    if let Some(d) = first_diff(&shape(&doc), &shape(&again), String::new()) {
        panic!("{d}\nprinted:\n{out}");
    }
    out
}

#[test]
fn prints_jsx_and_expressions() {
    let out = round_trip(
        "export default function App() {\n  return <div class=\"card\"><h1>Hello</h1>{count() > 0 ? 'yes' : 'no'}</div>;\n}\n",
    );
    assert!(out.contains("<div class=\"card\">"), "{out}");
    assert!(out.contains("{count() > 0 ? "), "{out}");
}

#[test]
fn keeps_precedence_and_ambiguous_starts() {
    round_trip(
        r#"
const a = (b + c) * d, e = -(-f), g = (h ?? i) || j, k = (-l) ** 2;
const m = (1).toString(), n = new (foo())(), o = (function () {})();
({ p } = q);
for (const r in (s in t ? u : v)) {}
for (let w = ("x" in y); w; w--) {}
label: for (;;) { break label; }
const z = async (aa, ...bb) => ({ cc: aa, [bb]: 1, "d-d": 2, 3: 4 });
const ee = f?.g?.[h]?.(i), jj = `a${b}c${`d${e}`}`, kk = tag`x${1}y`;
class L extends M { static #n = 1; get o() { return this.#n; } set o(v) {} static { init(); } async *gen() { yield* other; } constructor(x = 1, { y, ...z } = {}, [w, , v] = []) { super(x); } }
export { a as default, e as "str name" };
export * as ns from "./mod";
export * from "./all";
import def, * as star from "pkg";
import { x as y, "q-r" as qr } from "pkg2" with { type: "json" };
try { risky(); } catch ({ message }) { log(message); } finally { done(); }
switch (key) { case 1: one(); break; default: other(); }
do { tick(); } while (!stop);
if (a) { b(); } else if (c) { d(); } else { e(); }
const re = /ab+c/gi, big = 10n, s2 = "quote\"d\nline\u2028";
async function af() { for await (const x of src) { await x; } }
"#,
    );
}

#[test]
fn prints_jsx_text_attributes_and_fragments() {
    let out = round_trip(
        r#"
export function P({ items }) {
  return (
    <>
      <Comp.Sub flag data-x='say "hi"' title="a &amp; b" render={<i />} {...rest} />
      <p>
        Text with   gaps &lt; and {"{braces}"}
      </p>
      {items.map((it) => <li key={it.id}>{it.name}</li>)}
    </>
  );
}
"#,
    );
    assert!(out.contains("<Comp.Sub flag"), "{out}");
}

#[test]
fn edited_documents_print_the_edit() {
    let mut doc = parse_doc("export default function P() { return <h1>Old</h1>; }").unwrap();
    let h1 = &mut doc["body"][0]["declaration"]["body"][0]["value"];
    h1["children"][0]["value"] = Value::String("New".into());
    let out = print_program(&doc).unwrap();
    assert!(out.contains("<h1>New</h1>"), "{out}");
}

#[test]
fn rejects_unknown_kinds_and_non_programs() {
    assert!(print_program(&serde_json::json!({"kind": "Identifier"})).is_err());
    let doc = serde_json::json!({"kind": "Program", "body": [{"kind": "Nope"}]});
    assert_eq!(
        print_program(&doc).unwrap_err(),
        "unknown node kind \"Nope\""
    );
}

/// Every page and component source in the repository prints to a program
/// with the same document.
#[test]
fn round_trips_repository_sources() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    for dir in [
        "examples/src",
        "packages/components/src",
        "packages/primitives/src",
    ] {
        collect(&root.join(dir), &mut files);
    }
    let mut checked = 0;
    for f in files {
        let src = std::fs::read_to_string(&f).unwrap();
        let Ok(doc) = parse_doc(&src) else { continue };
        let out = print_program(&doc).unwrap_or_else(|e| panic!("{}: {e}", f.display()));
        let again = parse_doc(&out)
            .unwrap_or_else(|e| panic!("{}: reparse failed: {e}\n{out}", f.display()));
        if let Some(d) = first_diff(&shape(&doc), &shape(&again), String::new()) {
            panic!("{}: {d}\n{out}", f.display());
        }
        checked += 1;
    }
    assert!(checked > 50, "only {checked} files checked");
}

fn collect(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            collect(&p, out);
        } else if matches!(
            p.extension().and_then(|e| e.to_str()),
            Some("tsx" | "ts" | "jsx" | "js")
        ) {
            out.push(p);
        }
    }
}

/// The first place two documents differ, as a path and both values.
fn first_diff(a: &Value, b: &Value, path: String) -> Option<String> {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            for (k, v) in x {
                let w = y.get(k).unwrap_or(&Value::Null);
                if let Some(d) = first_diff(v, w, format!("{path}.{k}")) {
                    return Some(d);
                }
            }
            y.keys()
                .find(|k| !x.contains_key(*k))
                .map(|k| format!("{path}.{k}: only in the reparse"))
        }
        (Value::Array(x), Value::Array(y)) if x.len() == y.len() => x
            .iter()
            .zip(y)
            .enumerate()
            .find_map(|(i, (v, w))| first_diff(v, w, format!("{path}[{i}]"))),
        _ if a == b => None,
        _ => {
            let cut = |v: &Value| v.to_string().chars().take(300).collect::<String>();
            Some(format!("{path}: {} != {}", cut(a), cut(b)))
        }
    }
}
