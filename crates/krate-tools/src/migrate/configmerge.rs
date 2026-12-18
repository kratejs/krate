//! Merging Next-derived values into an existing Krate config (Go's
//! configmerge.go): existing keys always win.

use krate_config::json::{self, Json};
use oxc_ast::ast::{
    Argument, ArrowFunctionBody, ExportDefaultDeclarationKind, Expression, ObjectExpression,
    Program, Statement,
};
use oxc_span::GetSpan;

use super::gojson::{decode_any, set};
use super::jsscan::identifiers;
use super::nextconfig::{NextConfigData, config_values, prop};
use super::nextconfig_code::{active_texts, code_pieces, expand_code_markers, key_pieces};
use super::shell::parses;
use super::types::{FileKind, PlannedFile};
use super::util::{file_exists, fp, join};

const MERGE_KEYS: [&str; 18] = [
    "basePath",
    "redirects",
    "rewrites",
    "headers",
    "images",
    "site",
    "head",
    "serverExternalPackages",
    "outputFileTracingIncludes",
    "outputFileTracingRoot",
    "deploy",
    "output",
    "ssr",
    "trailingSlash",
    "tailwind",
    "envDir",
    "envPrefix",
    "compress",
];

/// Adds missing Next-derived values to an existing config. The planned file
/// has an empty target when nothing was added.
pub(crate) fn merge_krate_config(
    root: &str,
    next: &NextConfigData,
) -> Result<(PlannedFile, Vec<String>), String> {
    let values = config_values("", next, false);
    if values.is_empty() {
        return Ok((PlannedFile::default_empty(), Vec::new()));
    }
    let existing = [
        "krate.config.ts",
        "krate.config.js",
        "krate.config.mjs",
        "krate.config.json",
    ]
    .iter()
    .map(|n| join(root, n))
    .find(|p| file_exists(p))
    .ok_or_else(|| "no existing Krate config".to_string())?;
    let rel = fp::rel(root, &existing).unwrap_or_default();
    let data = std::fs::read(&existing).map_err(|e| super::go_io_error("open", &existing, &e))?;
    let pieces = code_pieces(next);
    if existing.ends_with(".json") {
        if !pieces.is_empty() {
            return Err(format!(
                "{rel} is JSON and cannot hold the computed headers/images values from next.config; convert it to krate.config.ts"
            ));
        }
        let (out, notes) = merge_json_config(&data, &values)?;
        return Ok((
            PlannedFile::new(FileKind::Config, &rel, &rel).with_content(out),
            notes,
        ));
    }
    let text = String::from_utf8_lossy(&data).into_owned();
    let alloc = oxc_allocator::Allocator::default();
    let parsed = oxc_parser::Parser::new(&alloc, &text, oxc_span::SourceType::tsx()).parse();
    let Some(obj) = config_object(&parsed.program) else {
        return Err("config is not a static object or defineConfig({...})".into());
    };
    let mut additions = Vec::new();
    let mut notes = Vec::new();
    let mut need_texts = Vec::new();
    for key in MERGE_KEYS {
        let Some(value) = values.get(key) else {
            continue;
        };
        if prop(obj, key).is_some() {
            notes.push(format!(
                "existing {key} was kept; merge Next.js {key} manually if needed"
            ));
            continue;
        }
        let mut text = go_marshal_indent_prefixed(value, "  ");
        if !pieces.is_empty() && (key == "headers" || key == "images") {
            text = expand_code_markers(&text, &pieces);
            need_texts.extend(active_texts(&key_pieces(next, key)));
        }
        additions.push(format!("  {}: {text},", json::go_quote(key)));
    }
    if additions.is_empty() {
        return Ok((PlannedFile::default_empty(), notes));
    }
    let end = object_end(&text, obj.span.start as usize)
        .ok_or("could not find the end of the config object")?;
    let mut insert = format!("\n{}\n", additions.join("\n"));
    let prefix = &text[..end];
    let mut preamble = String::new();
    if let Some(pre) = &next.preamble {
        let built = pre.build(&need_texts);
        if !built.is_empty() {
            let taken = identifiers(&text);
            for name in pre.bound_names(&need_texts) {
                if taken.contains(&name) {
                    return Err(format!(
                        "the next.config helper code needs the name {}, which the existing config already uses; add the headers/images by hand",
                        json::go_quote(&name)
                    ));
                }
            }
            preamble = built;
        }
    }
    let last = prefix.trim().chars().last();
    if last.is_some_and(|c| c != '{' && c != ',') {
        insert = format!(",{insert}");
    }
    let mut out = format!("{prefix}{insert}{}", &text[end..]);
    if !preamble.is_empty() {
        let mut at = preamble_insert_offset(&parsed.program, &text);
        if at >= end {
            at += insert.len();
        }
        out = format!("{}{preamble}\n\n{}", &out[..at], &out[at..]);
    }
    if !parses(&out) {
        return Err("merged config does not parse".into());
    }
    Ok((
        PlannedFile::new(FileKind::Config, &rel, &rel).with_content(out),
        notes,
    ))
}

/// Go's json.MarshalIndent(v, prefix, "  ") (HTML-escaped).
fn go_marshal_indent_prefixed(v: &Json, prefix: &str) -> String {
    let plain = json::marshal_indent(v);
    plain.replace('\n', &format!("\n{prefix}"))
}

fn merge_json_config(
    data: &[u8],
    values: &std::collections::BTreeMap<String, Json>,
) -> Result<(String, Vec<String>), String> {
    let mut obj = decode_any(data).ok_or_else(|| "invalid JSON config".to_string())?;
    if !matches!(obj, Json::Object(_)) {
        return Err("json: cannot unmarshal into Go value of type map[string]interface {}".into());
    }
    let mut notes = Vec::new();
    for key in MERGE_KEYS {
        let Some(value) = values.get(key) else {
            continue;
        };
        if obj.get(key).is_some() {
            notes.push(format!(
                "existing {key} was kept; merge Next.js {key} manually if needed"
            ));
            continue;
        }
        set(&mut obj, key, value.clone());
    }
    Ok((super::gojson::marshal_indent_map(&obj), notes))
}

/// The object literal of `export default {...}` or
/// `export default defineConfig({...})`.
fn config_object<'b, 'a>(prog: &'b Program<'a>) -> Option<&'b ObjectExpression<'a>> {
    for stmt in &prog.body {
        let Statement::ExportDefaultDeclaration(exp) = stmt else {
            continue;
        };
        let e = match &exp.declaration {
            ExportDefaultDeclarationKind::FunctionDeclaration(_)
            | ExportDefaultDeclarationKind::ClassDeclaration(_)
            | ExportDefaultDeclarationKind::TSInterfaceDeclaration(_) => continue,
            other => match other.as_expression() {
                Some(e) => e,
                None => continue,
            },
        };
        if let Expression::ObjectExpression(o) = e {
            return Some(o);
        }
        let Expression::CallExpression(call) = e else {
            continue;
        };
        if !matches!(&call.callee, Expression::Identifier(id) if id.name.as_str() == "defineConfig")
        {
            continue;
        }
        match call.arguments.first() {
            Some(Argument::ObjectExpression(o)) => return Some(o),
            Some(Argument::ArrowFunctionExpression(a)) => match &a.body {
                ArrowFunctionBody::FunctionBody(b) => {
                    if b.statements.len() == 1 {
                        if let Statement::ReturnStatement(r) = &b.statements[0] {
                            if let Some(Expression::ObjectExpression(o)) = &r.argument {
                                return Some(o);
                            }
                        }
                    }
                }
                ArrowFunctionBody::ObjectExpression(o) => return Some(o),
                ArrowFunctionBody::ParenthesizedExpression(p) => {
                    if let Expression::ObjectExpression(o) = &p.expression {
                        return Some(o);
                    }
                }
                _ => {}
            },
            Some(Argument::FunctionExpression(f)) => {
                if let Some(b) = &f.body {
                    if b.statements.len() == 1 {
                        if let Statement::ReturnStatement(r) = &b.statements[0] {
                            if let Some(Expression::ObjectExpression(o)) = &r.argument {
                                return Some(o);
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    None
}

/// The index of the "}" closing the object at start.
fn object_end(src: &str, start: usize) -> Option<usize> {
    let b = src.as_bytes();
    if start >= b.len() || b[start] != b'{' {
        return None;
    }
    let mut depth = 0i32;
    let mut quote = 0u8;
    let (mut line, mut block) = (false, false);
    let mut i = start;
    while i < b.len() {
        let c = b[i];
        if line {
            if c == b'\n' {
                line = false;
            }
        } else if block {
            if c == b'*' && i + 1 < b.len() && b[i + 1] == b'/' {
                block = false;
                i += 1;
            }
        } else if quote != 0 {
            if c == b'\\' {
                i += 1;
            } else if c == quote {
                quote = 0;
            }
        } else {
            match c {
                b'/' if i + 1 < b.len() && b[i + 1] == b'/' => {
                    line = true;
                    i += 1;
                }
                b'/' if i + 1 < b.len() && b[i + 1] == b'*' => {
                    block = true;
                    i += 1;
                }
                b'\'' | b'"' | b'`' => quote = c,
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i);
                    }
                }
                _ => {}
            }
        }
        i += 1;
    }
    None
}

/// Where copied helper code goes in an existing config: before its first
/// statement that is not an import.
fn preamble_insert_offset(prog: &Program<'_>, src: &str) -> usize {
    for s in &prog.body {
        if matches!(s, Statement::ImportDeclaration(i) if i.import_kind.is_type()) {
            continue;
        }
        if !matches!(s, Statement::ImportDeclaration(_)) {
            let off = s.span().start as usize;
            if off <= src.len() {
                return off;
            }
        }
    }
    src.len()
}

impl PlannedFile {
    /// Go's zero PlannedFile (no target): nothing to plan.
    pub(crate) fn default_empty() -> Self {
        PlannedFile::default()
    }
}
