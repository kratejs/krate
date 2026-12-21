//! tsconfig.json path aliases, baseUrl and the compiler options Krate honours
//! (Go internal/config/tsconfig_paths.go).

use std::collections::BTreeMap;

use crate::gotype::{Any, GoMap, NilVec, unmarshal};
use crate::json::{Json, go_quote};
use crate::model::{Config, PathAlias, RawMessage};
use crate::paths;
use crate::{go_struct, go_struct_impl};

/// Removes comments, a leading BOM and trailing commas from JSONC. String
/// literals are left untouched.
pub fn strip_jsonc(src: &[u8]) -> Vec<u8> {
    let src = src.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(src);
    let mut out = Vec::with_capacity(src.len());
    let mut i = 0;
    while i < src.len() {
        let c = src[i];
        if c == b'"' {
            out.push(c);
            i += 1;
            while i < src.len() {
                out.push(src[i]);
                if src[i] == b'\\' && i + 1 < src.len() {
                    i += 1;
                    out.push(src[i]);
                    i += 1;
                    continue;
                }
                if src[i] == b'"' {
                    break;
                }
                i += 1;
            }
        } else if c == b'/' && i + 1 < src.len() && src[i + 1] == b'/' {
            while i < src.len() && src[i] != b'\n' {
                i += 1;
            }
            if i < src.len() {
                out.push(b'\n');
            }
        } else if c == b'/' && i + 1 < src.len() && src[i + 1] == b'*' {
            i += 2;
            while i + 1 < src.len() && !(src[i] == b'*' && src[i + 1] == b'/') {
                if src[i] == b'\n' {
                    out.push(b'\n');
                }
                i += 1;
            }
            i += 1;
        } else {
            out.push(c);
        }
        i += 1;
    }
    drop_trailing_commas(&out)
}

fn drop_trailing_commas(src: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(src.len());
    let mut i = 0;
    while i < src.len() {
        let c = src[i];
        if c == b'"' {
            out.push(c);
            i += 1;
            while i < src.len() {
                out.push(src[i]);
                if src[i] == b'\\' && i + 1 < src.len() {
                    i += 1;
                    out.push(src[i]);
                    i += 1;
                    continue;
                }
                if src[i] == b'"' {
                    break;
                }
                i += 1;
            }
            i += 1;
            continue;
        }
        if c == b',' {
            let mut j = i + 1;
            while j < src.len() && matches!(src[j], b' ' | b'\t' | b'\n' | b'\r') {
                j += 1;
            }
            if j < src.len() && (src[j] == b'}' || src[j] == b']') {
                i += 1;
                continue;
            }
        }
        out.push(c);
        i += 1;
    }
    out
}

#[derive(Debug, Clone, Default)]
struct TsOpts {
    experimental_decorators: Option<bool>,
    use_define_for_class_fields: Option<bool>,
    base_url: String,
    has_base_url: bool,
    paths: Option<BTreeMap<String, Vec<String>>>,
    paths_dir: String,
}

go_struct! {
    pub struct TsRaw as "" {
        extends: RawMessage => "extends";
        compiler_options: GoMap<Any> => "compilerOptions";
    }
}
go_struct_impl!(TsRaw);

fn ts_slashes(p: &str) -> String {
    p.replace('\\', "/")
}

fn merge_ts_opts(base: TsOpts, child: TsOpts) -> TsOpts {
    let mut out = base;
    if child.experimental_decorators.is_some() {
        out.experimental_decorators = child.experimental_decorators;
    }
    if child.use_define_for_class_fields.is_some() {
        out.use_define_for_class_fields = child.use_define_for_class_fields;
    }
    if child.has_base_url {
        out.has_base_url = true;
        out.base_url = child.base_url;
    }
    if child.paths.is_some() {
        out.paths = child.paths;
        out.paths_dir = child.paths_dir;
    }
    out
}

fn is_file(p: &str) -> bool {
    std::fs::metadata(p).is_ok_and(|m| !m.is_dir())
}

fn resolve_ts_extends(dir: &str, spec: &str) -> String {
    let try_base = |base: &str| -> String {
        for c in [
            base.to_string(),
            format!("{base}.json"),
            paths::join2(base, "tsconfig.json"),
        ] {
            if is_file(&c) {
                return c;
            }
        }
        String::new()
    };
    if spec.starts_with('.') || paths::is_abs(spec) {
        if paths::is_abs(spec) {
            return try_base(spec);
        }
        return try_base(&paths::join2(dir, &paths::from_slash(spec)));
    }
    let mut d = dir.to_string();
    loop {
        let p = try_base(&paths::join(&[
            &d,
            "node_modules",
            &paths::from_slash(spec),
        ]));
        if !p.is_empty() {
            return p;
        }
        let parent = paths::dir(&d);
        if parent == d {
            return String::new();
        }
        d = parent;
    }
}

fn load_ts_opts(
    path: &str,
    seen: &mut std::collections::HashSet<String>,
    warn: &mut Vec<String>,
) -> Option<TsOpts> {
    let abs = paths::abs(path);
    if !seen.insert(abs.clone()) {
        warn.push(format!("tsconfig extends cycle at {abs}"));
        return None;
    }
    let data = match krate_jseval::read_regular(&abs) {
        Ok(d) => d,
        Err(e) => {
            warn.push(format!(
                "tsconfig: cannot read {abs}: {}",
                crate::load::go_read_error(&abs, &e)
            ));
            return None;
        }
    };
    let parse_err = |msg: String| {
        format!(
            "tsconfig: could not parse {abs}: {msg}; path aliases and compiler options from it are ignored"
        )
    };
    let json = match crate::json::parse(&strip_jsonc(&data)) {
        Ok(j) => j,
        Err(e) => {
            warn.push(parse_err(e.msg));
            return None;
        }
    };
    let mut raw = TsRaw::default();
    if let Err(e) = unmarshal(&json, &mut raw) {
        warn.push(parse_err(e.to_string()));
        return None;
    }
    let dir = paths::dir(&abs);

    let mut specs: Vec<String> = Vec::new();
    if let Some(ext) = &raw.extends.0 {
        match ext {
            Json::String(s) if !s.is_empty() => specs = vec![s.clone()],
            Json::Array(_) => {
                let mut many: Vec<String> = Vec::new();
                if unmarshal(ext, &mut many).is_ok() {
                    specs = many;
                }
            }
            Json::Null => {}
            _ => {}
        }
    }
    let mut res = TsOpts::default();
    for spec in &specs {
        let p = resolve_ts_extends(&dir, spec);
        if p.is_empty() {
            warn.push(format!(
                "tsconfig: extends {} in {abs} was not found; its path aliases are ignored",
                go_quote(spec)
            ));
            continue;
        }
        if let Some(base) = load_ts_opts(&p, seen, warn) {
            res = merge_ts_opts(res, base);
        }
    }

    let empty = BTreeMap::new();
    let co = raw.compiler_options.0.as_ref().unwrap_or(&empty);
    let mut own = TsOpts::default();
    if let Some(Any::Bool(v)) = co.get("experimentalDecorators") {
        own.experimental_decorators = Some(*v);
    }
    if let Some(Any::Bool(v)) = co.get("useDefineForClassFields") {
        own.use_define_for_class_fields = Some(*v);
    }
    if let Some(Any::String(b)) = co.get("baseUrl")
        && !b.is_empty()
    {
        own.has_base_url = true;
        own.base_url = paths::join2(&dir, &paths::from_slash(&ts_slashes(b)));
    }
    if let Some(Any::Object(pm)) = co.get("paths") {
        let mut map = BTreeMap::new();
        own.paths_dir = dir.clone();
        for (prefix, tv) in pm {
            let targets: Vec<String> = match tv {
                Any::Array(v) => v
                    .iter()
                    .filter_map(|t| t.as_str().map(ts_slashes))
                    .collect(),
                Any::String(s) => vec![ts_slashes(s)],
                _ => Vec::new(),
            };
            if !targets.is_empty() {
                map.insert(prefix.clone(), targets);
            }
        }
        own.paths = Some(map);
    }
    Some(merge_ts_opts(res, own))
}

#[derive(Default)]
struct RootShim {
    count: usize,
    repeating: usize,
    example: String,
}

impl RootShim {
    fn message(&self, root: &str, base_dir: &str) -> String {
        let rel = paths::rel(root, base_dir).unwrap_or_default();
        let msg = format!(
            "[KR7125] tsconfig.json: paths target {} does not exist under baseUrl {} but does under the project root; Krate resolves it there, tsc does not. ",
            go_quote(&self.example),
            go_quote(&format!("./{}", paths::to_slash(&rel)))
        );
        if self.repeating == self.count {
            msg + "Run `krate fix --apply` to set baseUrl to \".\""
        } else {
            msg + "Set baseUrl to \".\" or write the targets relative to baseUrl"
        }
    }
}

fn alias_target_exists(dir: &str, target: &str) -> bool {
    let mut lit = target;
    if let Some(i) = lit.find('*') {
        lit = &lit[..i];
    }
    let lit = lit.trim_end_matches('/');
    if lit.is_empty() || lit == "." {
        return true;
    }
    let p = paths::join2(dir, &paths::from_slash(lit));
    if std::fs::metadata(&p).is_ok() {
        return true;
    }
    for ext in [
        ".ts", ".tsx", ".mts", ".js", ".jsx", ".mjs", ".cjs", ".json", ".css", ".md", ".mdx",
    ] {
        if is_file(&format!("{p}{ext}")) {
            return true;
        }
    }
    false
}

fn root_relative_targets(
    root: &str,
    base_dir: &str,
    targets: Vec<String>,
    shim: &mut RootShim,
) -> Vec<String> {
    let rel = match paths::rel(root, base_dir) {
        Ok(r) if r != "." && r != ".." && !r.starts_with("../") => paths::to_slash(&r),
        _ => return targets,
    };
    targets
        .into_iter()
        .map(|t| {
            if paths::is_abs(&t)
                || alias_target_exists(base_dir, &t)
                || !alias_target_exists(root, &t)
            {
                return t;
            }
            let out = paths::to_slash(&paths::join2(root, &paths::from_slash(&t)));
            shim.count += 1;
            let clean = t.strip_prefix("./").unwrap_or(&t);
            if clean == rel || clean.starts_with(&format!("{rel}/")) {
                shim.repeating += 1;
            }
            if shim.example.is_empty() {
                shim.example = t.clone();
            }
            out
        })
        .collect()
}

fn literal_prefix_len(p: &str) -> usize {
    match p.find('*') {
        Some(i) => i,
        None => p.len() + 1,
    }
}

impl Config {
    /// Reads tsconfig.json (JSONC, following `extends`) into pathAliases,
    /// tsBaseDir and the compiler options. Problems become warnings.
    pub fn load_tsconfig_paths(&mut self, root: &str, warnings: &mut Vec<String>) {
        let tsconfig_path = paths::join2(root, "tsconfig.json");
        let tsconfig_path = if matches!(std::fs::exists(&tsconfig_path), Ok(false)) {
            paths::join2(root, "jsconfig.json")
        } else {
            tsconfig_path
        };
        if std::fs::metadata(&tsconfig_path).is_err() {
            return;
        }
        let mut seen = std::collections::HashSet::new();
        let Some(o) = load_ts_opts(&tsconfig_path, &mut seen, warnings) else {
            return;
        };
        if let Some(v) = o.experimental_decorators {
            self.ts_compiler_options.experimental_decorators = v;
        }
        if o.use_define_for_class_fields.is_some() {
            self.ts_compiler_options.use_define_for_class_fields = o.use_define_for_class_fields;
        }
        let base_dir = if o.has_base_url {
            o.base_url.clone()
        } else {
            root.to_string()
        };
        self.ts_base_dir = base_dir.clone();
        if o.has_base_url {
            self.ts_base_url = base_dir.clone();
        }
        let path_map = o.paths.clone().unwrap_or_default();
        let mut prefixes: Vec<&String> = path_map.keys().collect();
        prefixes.sort_by(|a, b| {
            let (la, lb) = (literal_prefix_len(a), literal_prefix_len(b));
            lb.cmp(&la).then_with(|| a.cmp(b))
        });
        let mut shim = RootShim::default();
        for prefix in prefixes {
            let mut targets = path_map[prefix].clone();
            if !o.has_base_url && !o.paths_dir.is_empty() && o.paths_dir != root {
                targets = targets
                    .into_iter()
                    .map(|t| {
                        if paths::is_abs(&t) {
                            t
                        } else {
                            paths::join2(&o.paths_dir, &paths::from_slash(&t))
                        }
                    })
                    .collect();
            }
            if o.has_base_url {
                targets = root_relative_targets(root, &base_dir, targets, &mut shim);
            }
            self.path_aliases.0.push(PathAlias {
                prefix: prefix.clone(),
                targets: NilVec(Some(targets)),
            });
        }
        if shim.count > 0 {
            warnings.push(shim.message(root, &base_dir));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_comments_and_commas() {
        let out = strip_jsonc(b"{\n // c\n \"a\": \"//x\", /* b */ \"b\": [1,],\n}");
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "{\n \n \"a\": \"//x\",  \"b\": [1]\n}"
        );
    }
}
