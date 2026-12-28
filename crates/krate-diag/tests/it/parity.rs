//! Parity tests against fixtures generated from the Go implementation
//! (see scripts/regen.sh).

use krate_diag::{Diagnostic, escape, format_diagnostics, format_errors};
use serde_json::Value;
use std::error::Error;

fn fixture(name: &str) -> Value {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn b64(s: &str) -> Vec<u8> {
    let val = |c: u8| match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        b'+' => 62,
        b'/' => 63,
        _ => unreachable!(),
    };
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.bytes().take_while(|&c| c != b'=') {
        acc = (acc << 6) | u32::from(val(c));
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    out
}

/// Codes with the meaning they had and a longer explanation. KR8011 is also
/// reported for attributes, KR8358 no longer for en-US numbers, and KR7212 only
/// for Go host code, since nothing else of a native release is compiled. The other
/// ones were about what 0.7 does not have: Go components, native plugins, API
/// routes on scriptc, a shell compiled with the app.
const REWORDED: &[&str] = &[
    "KR7183", "KR7211", "KR7212", "KR7213", "KR7238", "KR7250", "KR7251", "KR7252", "KR7253",
    "KR7254", "KR7255", "KR7256", "KR7257", "KR8011", "KR8350", "KR8358",
];

#[test]
fn registry_matches_go() {
    let want = fixture("diag_registry.json");
    let want = want.as_array().unwrap();
    let got = krate_diag::codes();
    assert!(got.len() >= want.len());
    // A code keeps its meaning: those of the last Go release are here as
    // they were, whatever was added since.
    for w in want {
        let code = w["code"].as_str().unwrap();
        let g = krate_diag::lookup(code).unwrap_or_else(|| panic!("{code} is gone"));
        if REWORDED.contains(&code) {
            assert_eq!(g.title, w["title"].as_str().unwrap(), "{code}");
            continue;
        }
        assert_eq!(serde_json::to_value(g).unwrap(), *w, "{code}");
    }
    for g in got {
        assert_eq!(krate_diag::lookup(g.code), Some(g));
        assert!(
            !g.title.is_empty() && g.explanation.len() > 40,
            "{}",
            g.code
        );
    }
}

#[test]
fn diagnostics_match_go() {
    let cases = fixture("diag_format.json");
    let cases = cases.as_array().unwrap();
    assert!(cases.len() >= 12);
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let entries = case["entries"].as_array().cloned().unwrap_or_default();
        let mut diags = Vec::new();
        let mut owned: Vec<Box<dyn Error>> = Vec::new();
        let (mut jsons, mut errors, mut warnings) = (vec![], vec![], vec![]);
        for e in &entries {
            if let Some(d) = e.get("diag") {
                let d: Diagnostic = serde_json::from_value(d.clone()).unwrap();
                diags.push(d.clone());
                owned.push(Box::new(d.clone()));
                jsons.push(d.clone());
                errors.push(d.to_string());
                warnings.push(d.is_warning());
            } else {
                let msg = e["plain"].as_str().unwrap().to_string();
                owned.push(msg.clone().into());
                errors.push(msg);
            }
        }
        let refs: Vec<&(dyn Error + 'static)> = owned.iter().map(|b| &**b).collect();
        // Go printed 0:0 for a diagnostic without a position.
        let formatted = case["formatted"].as_str().unwrap();
        let formatted = &formatted.replace(":0:0: ", ": ").replace("0:0: ", "");
        assert_eq!(format_errors(&refs), *formatted, "{name} format_errors");
        if diags.len() == entries.len() {
            assert_eq!(
                format_diagnostics(&diags),
                *formatted,
                "{name} format_diagnostics"
            );
        }
        let want_errors: Vec<&str> = case["errors"]
            .as_array()
            .map_or(vec![], |a| a.iter().map(|v| v.as_str().unwrap()).collect());
        let want_errors: Vec<String> = want_errors
            .iter()
            .map(|e| e.replace(":0:0: ", ": ").replace("0:0: ", ""))
            .collect();
        assert_eq!(errors, want_errors, "{name} Error()");
        let want_json: Vec<&str> = case["json"]
            .as_array()
            .map_or(vec![], |a| a.iter().map(|v| v.as_str().unwrap()).collect());
        assert_eq!(jsons.len(), want_json.len());
        for (d, w) in jsons.iter().zip(&want_json) {
            let got = serde_json::to_string(d).unwrap();
            // Go escapes < > & U+2028 U+2029 in JSON; serde does not.
            let w = w
                .replace("\\u003c", "<")
                .replace("\\u003e", ">")
                .replace("\\u0026", "&")
                .replace("\\u2028", "\u{2028}")
                .replace("\\u2029", "\u{2029}");
            assert_eq!(got, w, "{name} json bytes");
        }
        let want_warn: Vec<bool> = case["warning"]
            .as_array()
            .map_or(vec![], |a| a.iter().map(|v| v.as_bool().unwrap()).collect());
        assert_eq!(warnings, want_warn, "{name} warning");
    }
}

#[test]
fn escape_matches_go() {
    let cases = fixture("escape_cases.json");
    let cases = cases.as_array().unwrap();
    assert!(cases.len() >= 60);
    let mut invalid = 0;
    for case in cases {
        let input = b64(case["input"].as_str().unwrap());
        let valid = case["valid_utf8"].as_bool().unwrap();
        let out = |name: &str| b64(case["outputs"][name].as_str().unwrap());
        let label = format!("{:?}", String::from_utf8_lossy(&input));
        // Decoders work on bytes and so cover invalid UTF-8 inputs too.
        assert_eq!(
            escape::unescape_js_string_bytes(&input),
            out("unescape_js_string"),
            "unescape {label}"
        );
        assert_eq!(
            escape::template_raw_bytes(&input),
            out("template_raw"),
            "template_raw {label}"
        );
        if !valid {
            invalid += 1;
            continue;
        }
        let s = std::str::from_utf8(&input).unwrap();
        let check =
            |name: &str, got: String| assert_eq!(got.as_bytes(), out(name), "{name} {label}");
        check("html", escape::html(s));
        check("html_attr", escape::html_attr(s));
        check("text", escape::text(s));
        check("comment", escape::comment(s));
        check("js_string", escape::js_string(s));
        check("js_string_dq", escape::js_string_dq(s));
        // The str forms are lossy where the Go output is not valid UTF-8.
        let lossy = |name: &str| String::from_utf8_lossy(&out(name)).into_owned();
        assert_eq!(
            escape::unescape_js_string(s),
            lossy("unescape_js_string"),
            "{label}"
        );
        assert_eq!(escape::template_raw(s), lossy("template_raw"), "{label}");
    }
    assert!(invalid >= 3);
}

#[test]
fn docs_page_is_up_to_date() {
    let path = format!(
        "{}/../../packages/web/src/content/docs/reference/diagnostics.md",
        env!("CARGO_MANIFEST_DIR")
    );
    let got = std::fs::read_to_string(&path).unwrap();
    let want = krate_diag::docs::render_diagnostics_doc(krate_diag::codes());
    if std::env::var_os("KRATE_UPDATE_DOCS").is_some() {
        std::fs::write(&path, &want).unwrap();
        return;
    }
    // Every link an error prints has its heading; the docs site makes a
    // heading's anchor of its lower-case text.
    for c in krate_diag::codes() {
        let url = krate_diag::report::docs_url(c.code).unwrap();
        let (page, anchor) = url.split_once('#').unwrap();
        assert!(page.ends_with("/docs/reference/diagnostics/"), "{url}");
        let heading = format!("### {}\n", anchor.to_ascii_uppercase());
        assert_eq!(want.matches(&heading).count(), 1, "{url}");
    }
    assert!(got == want, "{path} differs from the registry rendering");
}
