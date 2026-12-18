//! tsconfig.json for Krate JSX and route types (Go's tsconfig.go).

use krate_config::json::Json;

use super::gojson::{self, decode_any, marshal_indent_map, marshal_keeping_order, set, string};
use super::packagedeps::has_dependency;
use super::types::{FileKind, PlannedFile, Report};
use super::util::{file_exists, fp, join};

/// Generates or merges the TypeScript config Krate needs. Err carries a note
/// for a manual item (empty when nothing is needed).
pub(crate) fn tsconfig_plan(root: &str, rep: &Report) -> Result<PlannedFile, String> {
    let path = join(root, "tsconfig.json");
    if file_exists(&path) {
        let data = std::fs::read(&path).map_err(|e| e.to_string())?;
        let clean = strip_jsonc(&String::from_utf8_lossy(&data));
        let mut cfg = match krate_config::json::parse(clean.as_bytes()) {
            Ok(v) => v
                .go_any_roundtrip()
                .map_err(|e| format!("tsconfig.json could not be parsed: {e}"))?,
            Err(e) => return Err(format!("tsconfig.json could not be parsed: {e}")),
        };
        if !matches!(cfg, Json::Object(_)) {
            return Err("tsconfig.json could not be parsed: json: cannot unmarshal into Go value of type map[string]interface {}".into());
        }
        let mut opts = match cfg.get("compilerOptions") {
            Some(o @ Json::Object(_)) => o.clone(),
            _ => gojson::empty_object(),
        };
        set(&mut opts, "jsx", string("preserve"));
        set(&mut opts, "jsxImportSource", string("@krate/runtime"));
        set(&mut opts, "moduleResolution", string("bundler"));
        set(&mut opts, "allowArbitraryExtensions", Json::Bool(true));
        set(&mut opts, "resolveJsonModule", Json::Bool(true));
        if let Some(Json::Array(plugins)) = opts.get("plugins").cloned() {
            let kept: Vec<Json> = plugins
                .into_iter()
                .filter(|pl| {
                    !(matches!(pl, Json::Object(_))
                        && pl.get("name").and_then(|n| n.as_str()) == Some("next"))
                })
                .collect();
            if kept.is_empty() {
                gojson::remove(&mut opts, "plugins");
            } else {
                set(&mut opts, "plugins", Json::Array(kept));
            }
        }
        set(&mut cfg, "compilerOptions", opts);
        let includes = krate_includes(cfg.get("include"));
        set(&mut cfg, "include", Json::Array(includes));
        let out = marshal_keeping_order(clean.as_bytes(), &cfg);
        return Ok(
            PlannedFile::new(FileKind::Config, "tsconfig.json", "tsconfig.json").with_content(out),
        );
    }
    let has_ts = rep.files.iter().any(|f| {
        let ext = fp::ext(&f.source).to_ascii_lowercase();
        ext == ".ts" || ext == ".tsx"
    });
    if !has_ts {
        return Err(String::new());
    }
    let cfg = Json::Object(vec![
        (
            "compilerOptions".into(),
            Json::Object(vec![
                ("target".into(), string("ES2022")),
                ("module".into(), string("ESNext")),
                ("moduleResolution".into(), string("bundler")),
                ("jsx".into(), string("preserve")),
                ("jsxImportSource".into(), string("@krate/runtime")),
                ("allowArbitraryExtensions".into(), Json::Bool(true)),
                ("strict".into(), Json::Bool(true)),
                ("esModuleInterop".into(), Json::Bool(true)),
                ("skipLibCheck".into(), Json::Bool(true)),
                ("resolveJsonModule".into(), Json::Bool(true)),
                ("baseUrl".into(), string(".")),
                (
                    "paths".into(),
                    Json::Object(vec![("@/*".into(), Json::Array(vec![string("./src/*")]))]),
                ),
            ]),
        ),
        (
            "include".into(),
            Json::Array(vec![string("src"), string(".krate/types")]),
        ),
    ]);
    Ok(PlannedFile::new(FileKind::Config, "", "tsconfig.json")
        .with_content(marshal_indent_map(&cfg)))
}

pub(crate) const REACT_TYPES_BRIDGE_TARGET: &str = "src/krate-react.d.ts";

/// A declaration file importing @krate/runtime/react-types when the project
/// keeps @types/react.
pub(crate) fn react_types_bridge_plan(root: &str) -> Option<PlannedFile> {
    let data = std::fs::read(join(root, "package.json")).ok()?;
    let pkg = decode_any(&data)?;
    if !has_dependency(&pkg, "@types/react") || file_exists(join(root, REACT_TYPES_BRIDGE_TARGET)) {
        return None;
    }
    let content = "// Makes Krate's JSX element type a React element, so React-typed props\n// (children: ReactNode) accept it. Delete this file if you remove @types/react.\nimport \"@krate/runtime/react-types\";\n";
    Some(PlannedFile::new(FileKind::Config, "", REACT_TYPES_BRIDGE_TARGET).with_content(content))
}

fn krate_includes(v: Option<&Json>) -> Vec<Json> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut add = |out: &mut Vec<Json>, item: &str| {
        if !item.is_empty() && seen.insert(item.to_string()) {
            out.push(string(item));
        }
    };
    if let Some(Json::Array(arr)) = v {
        for item in arr {
            match item.as_str() {
                None => out.push(item.clone()),
                Some(s) => {
                    if s.contains("next-env") || s.contains(".next/") {
                        continue;
                    }
                    add(&mut out, s);
                }
            }
        }
    }
    add(&mut out, "src");
    add(&mut out, ".krate/types");
    out
}

/// Removes // and /* */ comments and trailing commas outside strings.
pub(crate) fn strip_jsonc(src: &str) -> String {
    let b = src.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let (mut in_string, mut escape) = (false, false);
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if in_string {
            out.push(c);
            if escape {
                escape = false;
            } else if c == b'\\' {
                escape = true;
            } else if c == b'"' {
                in_string = false;
            }
            i += 1;
            continue;
        }
        if c == b'"' {
            in_string = true;
            out.push(c);
            i += 1;
            continue;
        }
        if c == b'/' && i + 1 < b.len() {
            if b[i + 1] == b'/' {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
                if i < b.len() {
                    out.push(b'\n');
                }
                i += 1;
                continue;
            }
            if b[i + 1] == b'*' {
                i += 2;
                while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                    i += 1;
                }
                i += 2;
                continue;
            }
        }
        if c == b',' {
            let mut j = i + 1;
            while j < b.len() && matches!(b[j], b' ' | b'\t' | b'\r' | b'\n') {
                j += 1;
            }
            if j < b.len() && (b[j] == b'}' || b[j] == b']') {
                i += 1;
                continue;
            }
        }
        out.push(c);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}
