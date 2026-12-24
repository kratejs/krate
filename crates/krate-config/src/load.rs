//! Loading krate.config.* (Go internal/config: config.go loadWith,
//! extends.go, embed.go, exec.go, syntax.go).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::path::PathBuf;

use krate_diag::Diagnostic;
use oxc_allocator::Allocator;
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::SourceType;

use crate::gotype::{Any, Dec, GoType};
use crate::json::{self, Json};
use crate::model::{Config, RawMessage, StringList};
use crate::paths;
use crate::static_parse::{StaticError, parse_ts_config};
use crate::validate::{apply_normalized_keys, describe_unmarshal_error, unknown_key_warnings};
use crate::{go_struct, go_struct_impl};

/// The marker the bootstrap throws when the config's validate() throws.
pub const VALIDATE_PREFIX: &str = "KRATE_CONFIG_VALIDATION_ERROR: ";

/// The config file names looked for, in order.
pub const CONFIG_NAMES: &[&str] = &[
    "krate.config.ts",
    "krate.config.js",
    "krate.config.mjs",
    "krate.config.json",
];

/// The build context passed to a function-form config.
#[derive(Debug, Clone, Default)]
pub struct LoadOptions {
    /// An explicit config file (--config), relative to the root or absolute.
    pub config_path: String,
    /// "build", "dev", "serve", "config", ...
    pub command: String,
    /// The resolved environment mode.
    pub mode: String,
    /// What the config sees as process.env.
    pub env: BTreeMap<String, String>,
    /// The working directory for relative paths in messages (empty: the
    /// process's).
    pub cwd: String,
}

impl LoadOptions {
    fn wd(&self) -> String {
        if self.cwd.is_empty() {
            paths::getwd()
        } else {
            self.cwd.clone()
        }
    }
}

/// A config load failure: its message, and the source-located diagnostic
/// somewhere in its chain, if any (Go's errors.As for diag.Diagnostic).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError {
    pub message: String,
    pub diagnostic: Option<Box<Diagnostic>>,
}

impl ConfigError {
    pub fn msg(message: impl Into<String>) -> Self {
        ConfigError {
            message: message.into(),
            diagnostic: None,
        }
    }

    fn diag(d: Diagnostic) -> Self {
        ConfigError {
            message: go_diag_error(&d),
            diagnostic: Some(Box::new(d)),
        }
    }

    /// fmt.Errorf(prefix + "%w", self).
    pub fn wrap(self, prefix: &str) -> Self {
        ConfigError {
            message: format!("{prefix}{}", self.message),
            diagnostic: self.diagnostic,
        }
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ConfigError {}

/// Go's diag.Diagnostic.Error().
fn go_diag_error(d: &Diagnostic) -> String {
    let loc = if d.file.is_empty() {
        String::new()
    } else {
        format!("{}:", d.file)
    };
    let code = if d.code.is_empty() {
        String::new()
    } else {
        format!("[{}] ", d.code)
    };
    format!("{loc}{}:{}: {code}{}", d.line, d.col, d.message)
}

/// Go's error text for an os call on path.
pub fn go_io_error(op: &str, path: &str, e: &std::io::Error) -> String {
    let msg = match e.kind() {
        std::io::ErrorKind::NotFound => "no such file or directory".to_string(),
        std::io::ErrorKind::PermissionDenied => "permission denied".to_string(),
        std::io::ErrorKind::IsADirectory => "is a directory".to_string(),
        std::io::ErrorKind::NotADirectory => "not a directory".to_string(),
        _ => {
            let s = e.to_string();
            match s.find(" (os error") {
                Some(i) => s[..i].to_lowercase(),
                None => s,
            }
        }
    };
    format!("{op} {path}: {msg}")
}

/// os.ReadFile's error text.
pub(crate) fn go_read_error(path: &str, e: &std::io::Error) -> String {
    let op = if e.kind() == std::io::ErrorKind::IsADirectory {
        "read"
    } else {
        "open"
    };
    go_io_error(op, path, e)
}

fn resolve_config_path(root: &str, path: &str) -> String {
    if paths::is_abs(path) {
        path.to_string()
    } else {
        paths::join2(root, path)
    }
}

/// Fails when an explicit --config path is missing or not a regular file.
pub fn check_explicit_config(root: &str, path: &str) -> Result<(), String> {
    if path.is_empty() {
        return Ok(());
    }
    let resolved = resolve_config_path(root, path);
    match std::fs::metadata(&resolved) {
        Ok(m) if m.is_dir() => Err(format!(
            "--config {path} is a directory, expected a config file such as krate.config.ts"
        )),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let mut msg = format!("--config {path}: file not found");
            if !paths::is_abs(path) {
                msg.push_str(&format!(
                    " (looked in {resolved}; relative paths are resolved against the project directory)"
                ));
            }
            Err(msg)
        }
        Err(e) => Err(format!(
            "--config {path}: cannot read the config file: {}",
            go_io_error("stat", &resolved, &e)
        )),
    }
}

/// Why evaluating a config module failed.
enum EvalFail {
    Thrown(String),
    Validation(String),
    Other(krate_jseval::EvalError),
}

impl EvalFail {
    fn message(&self, wd: &str) -> String {
        match self {
            EvalFail::Thrown(t) => format!("evaluating config: {t}"),
            EvalFail::Validation(m) => format!("config validation failed: {m}"),
            EvalFail::Other(krate_jseval::EvalError::Module(msgs)) => {
                format!("evaluating config: {}", bundle_error_text(msgs, wd))
            }
            EvalFail::Other(e) => format!("evaluating config: {e}"),
        }
    }
}

/// Go's BundleError text: esbuild prints files relative to the working
/// directory and 0-based columns.
fn bundle_error_text(msgs: &[krate_jseval::ModuleMessage], wd: &str) -> String {
    let mut out = String::from("bundling entry:\n");
    for m in msgs {
        match &m.file {
            Some(file) => {
                let abs = file.to_string_lossy().into_owned();
                let shown = paths::rel(wd, &abs).unwrap_or(abs);
                if m.line > 0 {
                    out.push_str(&format!(
                        "{shown}:{}:{}: {}\n",
                        m.line,
                        m.col.saturating_sub(1),
                        m.text
                    ));
                } else {
                    out.push_str(&format!("{shown}: {}\n", m.text));
                }
            }
            None => {
                out.push_str(&m.text);
                out.push('\n');
            }
        }
    }
    out
}

/// Go's configEvalBootstrap: the synthetic entry that imports the config,
/// calls a function-form config, awaits it, runs validate() and assigns the
/// result.
pub fn config_eval_bootstrap(spec: &str, command: &str, mode: &str) -> String {
    let is_dev = command == "dev" || mode == "development";
    let q = |s: &str| json::marshal(&Json::String(s.to_string()));
    format!(
        r#"function __krateFileURLToPath(u) {{
  var p = String(u).replace(/^file:\/\//, '');
  try {{ p = decodeURIComponent(p); }} catch (e) {{}}
  if (p.charAt(0) === '/' && p.charAt(2) === ':' && /[A-Za-z]/.test(p.charAt(1))) {{ p = p.slice(1); }}
  return p;
}}
function __krateDescribe(e) {{
  if (e && typeof e === 'object') {{
    var m = e.message ? String(e.message) : String(e);
    var name = e.name && e.name !== 'Error' ? e.name + ': ' : '';
    // The stack starts with the name and the message.
    var stack = e.stack ? String(e.stack) : '';
    var head = String(e);
    if (stack.indexOf(head) === 0) stack = stack.slice(head.length).replace(/^\n/, '');
    return name + m + (stack ? '\n' + stack : '');
  }}
  return String(e);
}}
try {{
  var __krateEnv = {{ command: {command}, mode: {mode}, isDev: {is_dev}, dev: {is_dev} }};
  var cfg = await import({spec});
  var config = (cfg && cfg.default) ? cfg.default : cfg;
  // A config that mixes imports with module.exports = cfg exports nothing as
  // ESM; take the CommonJS value instead.
  if (!(cfg && (cfg.default || Object.keys(cfg).length)) && globalThis.module && globalThis.module.exports && Object.keys(globalThis.module.exports).length) {{
    config = globalThis.module.exports.default || globalThis.module.exports;
  }}
  if (typeof config === 'function') {{
    config = config(__krateEnv);
  }}
  config = (await config) || {{}};
  if (Array.isArray(config.plugins)) {{
    for (var i = 0; i < config.plugins.length; i++) {{
      var p = config.plugins[i];
      if (p && typeof p.module === 'string' && p.module.indexOf('file://') === 0) {{ p.module = __krateFileURLToPath(p.module); }}
      var theme = (p && p.options && typeof p.options === 'object') ? p.options.theme : null;
      if (theme && typeof theme === 'object' && typeof theme.module === 'string' && theme.module.indexOf('file://') === 0) {{ theme.module = __krateFileURLToPath(theme.module); }}
    }}
  }}
  if (typeof config.validate === 'function') {{
    try {{
      config.validate(config);
    }} catch (e) {{
      throw new Error('{prefix}' + ((e && e.message) ? e.message : String(e)));
    }}
  }}
  delete config.validate;
  globalThis.{result} = config;
}} catch (e) {{
  globalThis.{error} = __krateDescribe(e);
}}
"#,
        command = q(command),
        mode = q(mode),
        spec = q(spec),
        prefix = VALIDATE_PREFIX,
        result = krate_jseval::RESULT_GLOBAL,
        error = krate_jseval::ERROR_GLOBAL,
    )
}

fn end_of_line(s: &str, from: usize) -> usize {
    s[from..].find(['\n', '\r']).map_or(s.len(), |i| from + i)
}

/// Go's evalConfigModule.
fn eval_config_module(
    config_path: &str,
    spec: &str,
    virtual_files: HashMap<PathBuf, String>,
    opts: &LoadOptions,
) -> Result<String, EvalFail> {
    let root = paths::dir(config_path);
    let eval_opts = krate_jseval::Options {
        source: config_eval_bootstrap(spec, &opts.command, &opts.mode),
        resolve_dir: PathBuf::from(&root),
        sourcefile: Some("krate-config-bootstrap.ts".into()),
        env: opts
            .env
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
        await_jobs: true,
        node_shims: true,
        virtual_files,
        ..Default::default()
    };
    if let Some(ts) = broken_tsconfig(&root) {
        return Err(EvalFail::Other(krate_jseval::EvalError::Module(vec![
            krate_jseval::ModuleMessage {
                file: Some(PathBuf::from(&ts)),
                line: 0,
                col: 0,
                text: "invalid tsconfig.json".into(),
                line_text: String::new(),
            },
        ])));
    }
    match krate_jseval::eval_raw(&eval_opts) {
        Ok(s) => Ok(s),
        Err(err) => {
            if let krate_jseval::EvalError::Thrown(t) = &err
                && !t.text.contains(VALIDATE_PREFIX)
            {
                // The engine Go embeds ends a stack trace with a line
                // break; keep that shape.
                let mut text = t.text.clone();
                if text.contains("\n    at ") && !text.ends_with('\n') {
                    text.push('\n');
                }
                return Err(EvalFail::Thrown(text));
            }
            let msg = err.to_string();
            if let Some(i) = msg.find(VALIDATE_PREFIX) {
                let idx = i + VALIDATE_PREFIX.len();
                let m = msg[idx..end_of_line(&msg, idx)].trim().to_string();
                return Err(EvalFail::Validation(m));
            }
            Err(EvalFail::Other(err))
        }
    }
}

/// Whether a config source relies on imports/requires the static parser
/// cannot handle.
fn config_uses_modules(src: &str) -> bool {
    src.split('\n')
        .any(|line| line.trim().starts_with("import ") || line.contains("require("))
}

fn config_syntax_hint(path: &str) -> String {
    format!(
        "check {} near this position for a missing comma, bracket, quote or stray text",
        paths::base(path)
    )
}

/// Parses one file on its own and reports the first syntax error.
fn parse_failure(path: &str, src: &str) -> Option<Diagnostic> {
    let ext = paths::ext(path).to_lowercase();
    let st = match ext.as_str() {
        ".js" | ".mjs" | ".cjs" => SourceType::mjs(),
        ".jsx" => SourceType::jsx().with_module(true),
        ".tsx" => SourceType::tsx(),
        _ => SourceType::ts(),
    };
    let alloc = Allocator::default();
    let ret = Parser::new(&alloc, src, st).parse();
    let first = if ret.diagnostics.has_errors() {
        ret.diagnostics.errors().next().cloned()
    } else {
        let sem = SemanticBuilder::new()
            .with_check_syntax_error(true)
            .build(&ret.program);
        sem.diagnostics.errors().next().cloned()
    }?;
    let off = first
        .labels
        .iter()
        .find(|l| l.primary())
        .or_else(|| first.labels.first())
        .map(|l| l.offset());
    let message = esbuild_message(&first.message, src, off.map(|o| o as usize));
    let mut d = Diagnostic::new(path, 1, 1, message, config_syntax_hint(path), "");
    if let Some(off) = off {
        let (line, col, text) = locate(src, off as usize);
        d.line = line;
        d.col = col;
        d.source = text;
    }
    Some(d)
}

/// The token at a byte offset as esbuild quotes it, or "end of file".
fn token_text(src: &str, off: usize) -> String {
    let rest = src.get(off..).unwrap_or("");
    let Some(c) = rest.chars().next() else {
        return "end of file".into();
    };
    let tok: String = if c.is_alphanumeric() || c == '_' || c == '$' {
        rest.chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '$')
            .collect()
    } else if c == '"' || c == '\'' || c == '`' {
        return "string".into();
    } else {
        let two = rest.get(..2).unwrap_or("");
        let three = rest.get(..3).unwrap_or("");
        if ["===", "!==", "...", "**=", "<<=", ">>="].contains(&three) {
            three.to_string()
        } else if [
            "=>", "==", "!=", "<=", ">=", "&&", "||", "??", "?.", "++", "--", "+=", "-=", "*=",
            "/=", "**",
        ]
        .contains(&two)
        {
            two.to_string()
        } else {
            c.to_string()
        }
    };
    format!("\"{tok}\"")
}

/// Rewrites the common oxc parser messages in esbuild's wording, which Go
/// reports.
fn esbuild_message(msg: &str, src: &str, off: Option<usize>) -> String {
    let Some(off) = off else {
        return msg.to_string();
    };
    if msg == "Unexpected token" {
        let tok = token_text(src, off);
        return format!("Unexpected {tok}");
    }
    if let Some(rest) = msg.strip_prefix("Expected ")
        && let Some((want, _)) = rest.split_once(" but found ")
    {
        let last = want.rsplit(" or ").next().unwrap_or(want).trim_matches('`');
        return format!("Expected \"{last}\" but found {}", token_text(src, off));
    }
    // esbuild messages never end with a period; oxc's often do.
    msg.strip_suffix('.').unwrap_or(msg).to_string()
}

/// The nearest tsconfig.json at or above dir, when esbuild could not parse
/// it. Go's bundler (esbuild) reads it and fails the bundle on such a file.
fn broken_tsconfig(dir: &str) -> Option<String> {
    let mut d = dir.to_string();
    loop {
        let p = paths::join2(&d, "tsconfig.json");
        if let Ok(data) = krate_jseval::read_regular(&p) {
            let lenient = crate::tsconfig_paths::strip_jsonc(&data);
            return json::check_valid(&lenient).is_err().then_some(p);
        }
        let parent = paths::dir(&d);
        if parent == d || paths::base(&d) == "node_modules" {
            return None;
        }
        d = parent;
    }
}

/// 1-based line and UTF-16 column of a byte offset, and the line text.
fn locate(src: &str, off: usize) -> (i64, i64, String) {
    let off = off.min(src.len());
    let before = &src[..off];
    let line_start = before.rfind('\n').map_or(0, |i| i + 1);
    let line = before.matches('\n').count() + 1;
    let col = src[line_start..off].encode_utf16().count() + 1;
    let line_end = src[line_start..]
        .find('\n')
        .map_or(src.len(), |i| line_start + i);
    let text = src[line_start..line_end]
        .trim_end_matches(['\r', '\n'])
        .to_string();
    (line as i64, col as i64, text)
}

/// Go's configSyntaxError.
fn config_syntax_error(path: &str, src: &[u8]) -> Option<Diagnostic> {
    if paths::ext(path).eq_ignore_ascii_case(".json") {
        return json_syntax_error(path, src);
    }
    let mut d = parse_failure(path, &String::from_utf8_lossy(src))?;
    d.message = format!("syntax error in config: {}", d.message);
    Some(d)
}

/// Go's importedSyntaxError.
fn imported_syntax_error(config_path: &str, err: &EvalFail) -> Option<Diagnostic> {
    let EvalFail::Other(krate_jseval::EvalError::Module(msgs)) = err else {
        return None;
    };
    let mut seen = HashSet::new();
    for m in msgs {
        let Some(file) = &m.file else { continue };
        let file = file.to_string_lossy().into_owned();
        if file.is_empty()
            || !seen.insert(file.clone())
            || paths::clean(&file) == paths::clean(config_path)
        {
            continue;
        }
        let Ok(src) = krate_jseval::read_regular(&file) else {
            continue;
        };
        if paths::ext(&file).eq_ignore_ascii_case(".json") {
            if let Some(d) = json_syntax_error(&paths::to_slash(&file), &src) {
                return Some(d);
            }
            continue;
        }
        if let Some(mut d) = parse_failure(&paths::to_slash(&file), &String::from_utf8_lossy(&src))
        {
            d.message = format!(
                "syntax error in {}, imported by the config: {}",
                paths::base(&file),
                d.message
            );
            return Some(d);
        }
    }
    None
}

/// Go's jsonSyntaxError.
fn json_syntax_error(path: &str, src: &[u8]) -> Option<Diagnostic> {
    let se = json::check_valid(src).err()?;
    let off = se.offset.saturating_sub(1).min(src.len());
    let (mut line, mut col, mut line_start) = (1i64, 1i64, 0usize);
    for (i, &b) in src.iter().enumerate().take(off) {
        if b == b'\n' {
            line += 1;
            col = 1;
            line_start = i + 1;
            continue;
        }
        col += 1;
    }
    let mut line_end = line_start;
    while line_end < src.len() && src[line_end] != b'\n' && src[line_end] != b'\r' {
        line_end += 1;
    }
    Some(Diagnostic::new(
        path,
        line,
        col,
        format!("invalid JSON in config: {}", se.msg),
        format!(
            "check {} near this position for a missing comma, bracket or quote; JSON does not allow comments or trailing commas",
            paths::base(path)
        ),
        String::from_utf8_lossy(&src[line_start..line_end]).into_owned(),
    ))
}

/// A merge failure: a real error, or Go's errStaticFallback.
enum MergeErr {
    Fail(ConfigError),
    StaticFallback(String),
}

impl MergeErr {
    fn wrap(self, prefix: &str) -> MergeErr {
        match self {
            MergeErr::Fail(e) => MergeErr::Fail(e.wrap(prefix)),
            other => other,
        }
    }
}

fn fail(msg: impl Into<String>) -> MergeErr {
    MergeErr::Fail(ConfigError::msg(msg))
}

/// Decodes raw into map[string]any like Go: null is a nil map.
fn unmarshal_map(raw: &Json) -> Result<Option<BTreeMap<String, Any>>, String> {
    match raw {
        Json::Null => Ok(None),
        Json::Object(_) => {
            let mut d = Dec::new();
            let any = Any::from_json(raw, &mut d);
            d.finish().map_err(|e| e.to_string())?;
            match any {
                Any::Object(m) => Ok(Some(m)),
                _ => Ok(None),
            }
        }
        other => Err(format!(
            "json: cannot unmarshal {} into Go value of type map[string]interface {{}}",
            other.kind_word()
        )),
    }
}

/// Resolves relative plugin, theme and markdown plugin modules against dir.
fn absolutize_config_paths(raw: Json, dir: &str) -> Result<Json, String> {
    let Some(mut obj) = unmarshal_map(&raw)? else {
        return Ok(raw);
    };
    let mut changed = false;
    let abs = |p: &str| -> String {
        if p.is_empty() || paths::is_abs(p) {
            p.to_string()
        } else {
            paths::join2(dir, p)
        }
    };
    if let Some(Any::Array(plugins)) = obj.get_mut("plugins") {
        for pe in plugins.iter_mut() {
            let Any::Object(pm) = pe else { continue };
            if let Some(Any::String(m)) = pm.get_mut("module") {
                let next = abs(m);
                if next != *m {
                    *m = next;
                    changed = true;
                }
            }
            if let Some(Any::Object(opts)) = pm.get_mut("options")
                && let Some(Any::Object(theme)) = opts.get_mut("theme")
                && let Some(Any::String(tm)) = theme.get_mut("module")
            {
                let next = abs(tm);
                if next != *tm {
                    *tm = next;
                    changed = true;
                }
            }
        }
    }
    if let Some(Any::Object(md)) = obj.get_mut("markdown")
        && let Some(Any::Array(list)) = md.get_mut("plugins")
    {
        for v in list.iter_mut() {
            if let Any::String(s) = v {
                let next = abs(s);
                if next != *s {
                    *s = next;
                    changed = true;
                }
            }
        }
    }
    if !changed {
        return Ok(raw);
    }
    Ok(Any::Object(obj).encode())
}

const ADDITIVE_ARRAY_KEYS: &[&str] = &[
    "plugins",
    "redirects",
    "rewrites",
    "serverComponents",
    "runtimeComponents",
    "serverDirs",
    "cssImportRoots",
    "runtimeDirs",
    "hostFunctions",
    "hostDirs",
];

fn deep_merge(base: &BTreeMap<String, Any>, over: &BTreeMap<String, Any>) -> BTreeMap<String, Any> {
    let mut out = base.clone();
    for (k, v) in over {
        if let Some(bv) = out.get(k) {
            if let (Any::Object(bm), Any::Object(om)) = (bv, v) {
                let m = deep_merge(bm, om);
                out.insert(k.clone(), Any::Object(m));
                continue;
            }
            if ADDITIVE_ARRAY_KEYS.contains(&k.as_str())
                && let (Any::Array(ba), Any::Array(oa)) = (bv, v)
            {
                let merged = if k == "plugins" {
                    merge_plugins(ba, oa)
                } else {
                    ba.iter().chain(oa.iter()).cloned().collect()
                };
                out.insert(k.clone(), Any::Array(merged));
                continue;
            }
        }
        out.insert(k.clone(), v.clone());
    }
    out
}

fn merge_plugins(base: &[Any], over: &[Any]) -> Vec<Any> {
    let mut out: Vec<Any> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    let key_of = |v: &Any| -> String {
        let Any::Object(m) = v else {
            return String::new();
        };
        if let Some(Any::String(n)) = m.get("name")
            && !n.is_empty()
        {
            return format!("n:{n}");
        }
        if let Some(Any::String(n)) = m.get("module")
            && !n.is_empty()
        {
            return format!("m:{n}");
        }
        String::new()
    };
    for v in base.iter().chain(over.iter()) {
        let key = key_of(v);
        if key.is_empty() {
            out.push(v.clone());
            continue;
        }
        if let Some(&i) = index.get(&key) {
            out[i] = v.clone();
            continue;
        }
        index.insert(key, out.len());
        out.push(v.clone());
    }
    out
}

fn config_file_candidates(p: &str) -> Vec<String> {
    if !paths::ext(p).is_empty() {
        return vec![p.to_string()];
    }
    vec![
        p.to_string(),
        format!("{p}.ts"),
        format!("{p}.js"),
        format!("{p}.mjs"),
        format!("{p}.json"),
        paths::join2(p, "krate.config.ts"),
        paths::join2(p, "krate.config.js"),
        paths::join2(p, "index.ts"),
        paths::join2(p, "index.js"),
    ]
}

fn first_file(cands: &[String]) -> Option<String> {
    cands
        .iter()
        .find(|p| std::fs::metadata(p).is_ok_and(|m| !m.is_dir()))
        .cloned()
}

go_struct! {
    pub struct PackageJson as "" {
        krate: RawMessage => "krate";
        module: String => "module";
        main: String => "main";
        exports: RawMessage => "exports";
    }
}
go_struct_impl!(PackageJson);

go_struct! {
    pub struct ExtendsHead as "" {
        extends: StringList => "extends";
    }
}
go_struct_impl!(ExtendsHead);

fn json_string(raw: &Json) -> Option<String> {
    match raw {
        Json::String(s) => Some(s.clone()),
        Json::Null => Some(String::new()),
        _ => None,
    }
}

fn krate_entry(raw: &RawMessage) -> String {
    let Some(raw) = &raw.0 else {
        return String::new();
    };
    if let Some(s) = json_string(raw) {
        return s;
    }
    if let Json::Object(_) = raw
        && let Some(c) = raw.get("config")
        && let Some(s) = json_string(c)
    {
        return s;
    }
    String::new()
}

fn export_entry(raw: Option<&Json>) -> String {
    let Some(raw) = raw else { return String::new() };
    if let Some(s) = json_string(raw) {
        return s;
    }
    let Json::Object(_) = raw else {
        return String::new();
    };
    if let Some(v) = raw.get(".") {
        let s = export_entry(Some(v));
        if !s.is_empty() {
            return s;
        }
    }
    for key in ["import", "default", "require"] {
        if let Some(v) = raw.get(key)
            && let Some(s) = json_string(v)
        {
            return s;
        }
    }
    String::new()
}

fn resolve_package_entry(base: &str) -> String {
    let Ok(data) = krate_jseval::read_regular(paths::join2(base, "package.json")) else {
        return String::new();
    };
    let Ok(j) = json::parse(&data) else {
        return String::new();
    };
    let mut pkg = PackageJson::default();
    if crate::gotype::unmarshal(&j, &mut pkg).is_err() {
        return String::new();
    }
    let s = krate_entry(&pkg.krate);
    if !s.is_empty() {
        return s;
    }
    let s = export_entry(pkg.exports.0.as_ref());
    if !s.is_empty() {
        return s;
    }
    if !pkg.module.is_empty() {
        return pkg.module;
    }
    pkg.main
}

fn resolve_extends_path(dir: &str, spec: &str) -> Result<String, String> {
    let spec = spec.trim();
    if spec.is_empty() {
        return Err("extends: empty path".into());
    }
    let cand = if paths::is_abs(spec) {
        spec.to_string()
    } else {
        paths::join2(dir, &paths::from_slash(spec))
    };
    if let Some(p) = first_file(&config_file_candidates(&cand)) {
        return Ok(p);
    }
    if !spec.starts_with('.') && !paths::is_abs(spec) {
        let mut d = dir.to_string();
        loop {
            let base = paths::join(&[&d, "node_modules", &paths::from_slash(spec)]);
            if let Some(p) = first_file(&config_file_candidates(&base)) {
                return Ok(p);
            }
            let entry = resolve_package_entry(&base);
            if !entry.is_empty() {
                let cand = paths::join2(&base, &paths::from_slash(&entry));
                if let Some(p) = first_file(&config_file_candidates(&cand)) {
                    return Ok(p);
                }
            }
            let parent = paths::dir(&d);
            if parent == d {
                break;
            }
            d = parent;
        }
    }
    Err(format!(
        "extends {} not found (resolved relative to {dir})",
        json::go_quote(spec)
    ))
}

/// Go's evaluateConfigJSON: .json files are read, the rest evaluated.
fn evaluate_config_json(path: &str, opts: &LoadOptions) -> Result<Vec<u8>, EvalFail> {
    if paths::ext(path).eq_ignore_ascii_case(".json") {
        return krate_jseval::read_regular(path).map_err(|e| {
            EvalFail::Other(krate_jseval::EvalError::Engine {
                message: go_read_error(path, &e),
            })
        });
    }
    eval_config_module(
        path,
        &format!("./{}", paths::base(path)),
        HashMap::new(),
        opts,
    )
    .map(String::into_bytes)
}

fn parse_raw(path: &str, raw: &[u8]) -> Result<Json, MergeErr> {
    json::parse(raw).map_err(|e| fail(format!("parsing config {path}: {}", e.msg)))
}

/// Go's loadConfigMerged.
fn load_config_merged(
    path: &str,
    opts: &LoadOptions,
    seen: &mut Vec<String>,
) -> Result<Json, MergeErr> {
    let abs = paths::abs_from(&opts.wd(), path);
    if seen.contains(&abs) {
        return Err(fail(format!("config extends cycle at {path}")));
    }
    seen.push(abs.clone());
    let r = load_config_merged_inner(path, opts, seen);
    seen.retain(|s| *s != abs);
    r
}

fn load_config_merged_inner(
    path: &str,
    opts: &LoadOptions,
    seen: &mut Vec<String>,
) -> Result<Json, MergeErr> {
    let raw_bytes = match evaluate_config_json(path, opts) {
        Ok(r) => r,
        Err(err) => {
            if matches!(err, EvalFail::Thrown(_) | EvalFail::Validation(_)) {
                return Err(fail(format!("config {path}: {}", err.message(&opts.wd()))));
            }
            let src = krate_jseval::read_regular(path).unwrap_or_default();
            if let Some(d) = config_syntax_error(path, &src) {
                return Err(MergeErr::Fail(ConfigError::diag(d)));
            }
            if let Some(d) = imported_syntax_error(path, &err) {
                return Err(MergeErr::Fail(ConfigError::diag(d)));
            }
            let cause = err.message(&opts.wd());
            if config_uses_modules(&String::from_utf8_lossy(&src)) {
                return Err(fail(format!(
                    "parsing config {path}: config uses imports/requires but could not be evaluated. This usually means a dependency isn't installed - run `npm install` in the project root. Underlying error: {cause}"
                )));
            }
            return Err(MergeErr::StaticFallback(cause));
        }
    };
    if paths::ext(path).eq_ignore_ascii_case(".json")
        && let Some(d) = json_syntax_error(path, &raw_bytes)
    {
        return Err(MergeErr::Fail(ConfigError::diag(d)));
    }
    let raw = parse_raw(path, &raw_bytes)?;
    let raw = absolutize_config_paths(raw, &paths::dir(path))
        .map_err(|e| fail(format!("parsing config {path}: {e}")))?;

    let mut head = ExtendsHead::default();
    if let Err(e) = crate::gotype::unmarshal(&raw, &mut head) {
        return Err(fail(format!("parsing config {path}: {e}")));
    }
    if head.extends.0.is_empty() {
        return Ok(raw);
    }
    let dir = paths::dir(path);
    let mut merged: BTreeMap<String, Any> = BTreeMap::new();
    for spec in &head.extends.0 {
        let base_path = resolve_extends_path(&dir, spec).map_err(fail)?;
        let prefix = format!("extends {}: ", json::go_quote(spec));
        let base_raw = load_config_merged(&base_path, opts, seen).map_err(|e| e.wrap(&prefix))?;
        let base_obj = unmarshal_map(&base_raw).map_err(|e| fail(format!("{prefix}{e}")))?;
        merged = deep_merge(&merged, &base_obj.unwrap_or_default());
    }
    let child = unmarshal_map(&raw).map_err(|e| fail(format!("parsing config {path}: {e}")))?;
    let mut child = child.unwrap_or_default();
    child.remove("extends");
    Ok(Any::Object(deep_merge(&merged, &child)).encode())
}

/// Loads the config for root and returns it with the warnings of the load.
/// The warnings are returned on failure too.
pub fn load_with(root: &str, opts: &LoadOptions) -> (Result<Config, ConfigError>, Vec<String>) {
    let mut warnings = Vec::new();
    let r = load_inner(root, opts, &mut warnings);
    (r, warnings)
}

fn load_inner(
    root: &str,
    opts: &LoadOptions,
    warnings: &mut Vec<String>,
) -> Result<Config, ConfigError> {
    let mut cfg = Config::go_default();
    let ts_path = if !opts.config_path.is_empty() {
        check_explicit_config(root, &opts.config_path).map_err(ConfigError::msg)?;
        resolve_config_path(root, &opts.config_path)
    } else {
        CONFIG_NAMES
            .iter()
            .map(|n| paths::join2(root, n))
            .find(|p| std::fs::metadata(p).is_ok())
            .unwrap_or_else(|| paths::join2(root, "krate.config.ts"))
    };

    if std::fs::metadata(&ts_path).is_ok() {
        let base = paths::base(&ts_path);
        match load_config_merged(&ts_path, opts, &mut Vec::new()) {
            Ok(merged) => {
                let mut d = Dec::new();
                let r = cfg.decode(&merged, &mut d).and_then(|()| d.finish());
                if let Err(e) = r {
                    return Err(ConfigError::msg(describe_unmarshal_error(&base, &e)));
                }
                apply_normalized_keys(&merged, &mut cfg)
                    .map_err(|e| ConfigError::msg(format!("config {base}: {e}")))?;
                warnings.extend(unknown_key_warnings(&merged));
            }
            Err(MergeErr::StaticFallback(cause)) => {
                let src = krate_jseval::read_regular(&ts_path).unwrap_or_default();
                let text = String::from_utf8_lossy(&src);
                match parse_ts_config(&text, &mut cfg) {
                    Ok(w) => warnings.extend(w),
                    Err(StaticError::Type(e)) => {
                        return Err(ConfigError::msg(describe_unmarshal_error(&base, &e)));
                    }
                    Err(StaticError::Msg(e)) => {
                        return Err(ConfigError::msg(format!(
                            "parsing config {ts_path}: {e} (the embedded evaluator could not run it either: {cause}; the static parser only reads a plain `export default {{ ... }}` literal)"
                        )));
                    }
                }
                warnings.push(format!(
                    "config was parsed statically because the embedded evaluator could not run it: {cause}"
                ));
                if text.contains("extends") {
                    warnings.push("extends is ignored when the config is parsed statically".into());
                }
            }
            Err(MergeErr::Fail(e)) => return Err(e),
        }
        let dir = paths::dir(&ts_path);
        for p in &mut cfg.plugins {
            if !p.module.is_empty() && !paths::is_abs(&p.module) {
                p.module = paths::join2(&dir, &p.module);
            }
        }
    }

    match cfg.validate() {
        Ok(w) => warnings.extend(w),
        Err(e) => return Err(ConfigError::msg(format!("invalid config: {e}"))),
    }
    cfg.resolve(root);
    cfg.load_tsconfig_paths(root, warnings);
    Ok(cfg)
}

/// Go's EvaluateSource: evaluates src as the project's krate.config.ts with
/// env as process.env (build command, production mode), never falling back
/// to the static parser.
pub fn evaluate_source(
    root: &str,
    src: &str,
    env: BTreeMap<String, String>,
) -> Result<Config, ConfigError> {
    let path = paths::abs(&paths::join2(root, "krate.config.ts"));
    let opts = LoadOptions {
        command: "build".into(),
        mode: "production".into(),
        env,
        ..Default::default()
    };
    let mut vf = HashMap::new();
    vf.insert(PathBuf::from(paths::clean(&path)), src.to_string());
    let raw = eval_config_module(&path, &path, vf, &opts)
        .map_err(|e| ConfigError::msg(e.message(&opts.wd())))?;
    let raw = json::parse(raw.as_bytes()).map_err(|e| ConfigError::msg(e.msg))?;
    let mut cfg = Config::go_default();
    let mut d = Dec::new();
    if let Err(e) = cfg.decode(&raw, &mut d).and_then(|()| d.finish()) {
        return Err(ConfigError::msg(describe_unmarshal_error(
            "krate.config.ts",
            &e,
        )));
    }
    apply_normalized_keys(&raw, &mut cfg)
        .map_err(|e| ConfigError::msg(format!("config krate.config.ts: {e}")))?;
    cfg.validate()
        .map_err(|e| ConfigError::msg(format!("invalid config: {e}")))?;
    Ok(cfg)
}
