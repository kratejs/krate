//! The Opon side: runtime setup, the module resolver/loader, host
//! functions and the job/timer loop.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use opon::context::EvalOptions;
use opon::loader::{ImportAttributes, Loader, Resolver};
use opon::module::Declared;
use opon::promise::PromiseState;
use opon::{Context, Ctx, Error, Exception, Function, Module, Object, Promise, Runtime, Value};

use crate::cache::ModuleCache;
use crate::compile::{self, ClassOptions, Format, JsxSettings};
use crate::error::{EvalError, ModuleMessage, ThrownError};
use crate::host;
use crate::resolve::{self, ImportKind, ResolveHook, Resolved, SHIMMED_BUILTINS};
use crate::tsconfig::TsconfigCache;
use crate::{ConsoleHook, ConsoleLevel, ERROR_GLOBAL, Options, RESULT_GLOBAL};

/// Engine stack limit. Opon counts native stack bytes, and the evaluation
/// may run on a thread with a 2 MiB stack (test threads, rayon workers).
const STACK_LIMIT: usize = 768 << 10;

const PRELUDE: &[(&str, &str)] = &[
    ("core", include_str!("../js/core.js")),
    ("console", include_str!("../js/console.js")),
    ("encoding", include_str!("../js/encoding.js")),
    ("url", include_str!("../js/url.js")),
    ("timers", include_str!("../js/timers.js")),
    ("clone", include_str!("../js/clone.js")),
    ("helpers", include_str!("../js/helpers.js")),
];
const NODE_SHIMS_JS: &str = include_str!("../js/node.js");
const NODE_GLOBALS_JS: &str = include_str!("../js/node_globals.js");
const CJS_JS: &str = include_str!("../js/cjs.js");

/// Module name prefix of the placeholder for an import that did not
/// resolve; the rest of the name is the resolve error.
const UNRESOLVED_PREFIX: &str = "krate:unresolved:";

/// Name of the module-local binding facades use.
const FACADE_BINDING: &str = "__krate_m";

/// Extensions loaded as empty modules (styles, images, fonts, media).
const ASSET_EXTS: &[&str] = &[
    "css", "scss", "sass", "less", "styl", "pcss", "svg", "png", "jpg", "jpeg", "gif", "webp",
    "avif", "ico", "bmp", "woff", "woff2", "ttf", "otf", "eot", "mp4", "webm", "mp3", "wav", "ogg",
    "pdf", "wasm",
];

/// State shared by the loader and the host functions of one evaluation.
struct State {
    /// Shared with the interrupt handler; a session moves it per call.
    deadline: Rc<Cell<Instant>>,
    entry: PathBuf,
    cwd: PathBuf,
    virtual_files: HashMap<PathBuf, String>,
    hook: Option<ResolveHook>,
    node_shims: bool,
    jsx: JsxSettings,
    modules: ModuleCache,
    errors: RefCell<Vec<ModuleMessage>>,
    /// Compiled CommonJS code the loader handed to require(), by module name.
    cjs_code: RefCell<HashMap<String, String>>,
    /// Nesting depth of module loads in progress.
    loading: Cell<u32>,
    /// Set when require() of an ES module was refused during a module load.
    esm_refused: Cell<bool>,
    /// Resolved imports (importer, target) in the order Opon resolved
    /// them, to order module errors the way esbuild does.
    edges: RefCell<Vec<(String, String)>>,
    /// Files oxc_resolver resolved, the ones a tsconfig applies to.
    native: RefCell<HashSet<PathBuf>>,
    tsconfig: TsconfigCache,
    /// The first module that Opon failed to compile ("SyntaxError: ...").
    compile_error: RefCell<Option<String>>,
}

impl State {
    fn record(&self, m: ModuleMessage) {
        let mut errs = self.errors.borrow_mut();
        if !errs.contains(&m) {
            errs.push(m);
        }
    }

    /// Records an import of `spec` from `importer` that did not resolve, at
    /// the specifier's position in the importer.
    fn record_unresolved(&self, importer: &Path, spec: &str, msg: &str) {
        let (line, col, line_text) = self
            .read_source(importer)
            .ok()
            .and_then(|src| locate_specifier(&src, spec))
            .unwrap_or_default();
        self.record(ModuleMessage {
            file: Some(importer.to_path_buf()),
            line,
            col,
            text: msg.to_string(),
            line_text,
        });
    }

    /// The module errors in esbuild's order: files in breadth-first
    /// discovery order from the entry, each file's messages by position.
    fn sorted_errors(&self) -> Vec<ModuleMessage> {
        let mut errors = std::mem::take(&mut *self.errors.borrow_mut());
        let edges = self.edges.borrow();
        let mut order: HashMap<String, usize> = HashMap::new();
        let mut queue = std::collections::VecDeque::new();
        let entry = self.entry.to_string_lossy().into_owned();
        order.insert(entry.clone(), 0);
        queue.push_back(entry);
        while let Some(from) = queue.pop_front() {
            for (a, b) in edges.iter() {
                if *a == from && !order.contains_key(b) {
                    order.insert(b.clone(), order.len());
                    queue.push_back(b.clone());
                }
            }
        }
        let rank = |m: &ModuleMessage| {
            m.file
                .as_ref()
                .and_then(|f| order.get(f.to_string_lossy().as_ref()).copied())
                .unwrap_or(usize::MAX)
        };
        // Stable: messages without a position keep their recording order.
        errors.sort_by_key(|m| (rank(m), m.line, m.col));
        errors
    }

    fn importer<'a>(&'a self, base: &'a str) -> &'a Path {
        if base.is_empty() || base.starts_with("node:") {
            &self.entry
        } else {
            Path::new(base)
        }
    }

    fn resolve_name(&self, base: &str, spec: &str, kind: ImportKind) -> Result<String, String> {
        let importer = self.importer(base);
        let (resolved, native) = timed_io(self.deadline.get(), || {
            Ok(self.modules.resolve(
                importer,
                spec,
                kind,
                &self.virtual_files,
                self.hook.as_ref(),
            ))
        })
        .map_err(|e| e.to_string())??;
        match resolved {
            Resolved::File(p) => {
                let name = p.to_string_lossy().into_owned();
                if native {
                    self.native.borrow_mut().insert(p);
                }
                Ok(name)
            }
            Resolved::Builtin(name) if self.node_shims => Ok(format!("node:{name}")),
            Resolved::Builtin(name) => Err(format!(
                "Could not resolve \"{spec}\": the Node built-in node:{name} is not available in the embedded JavaScript runtime"
            )),
        }
    }

    /// The class options esbuild would compile `path` with: those of its
    /// nearest tsconfig, for a TypeScript file esbuild's resolver found
    /// outside node_modules. An entry, virtual file or hook result gets
    /// none, and with a JSX import source (Go passes a raw tsconfig then)
    /// no tsconfig file is read at all. Errs with the messages of a
    /// tsconfig that cannot be parsed, which fails the build in esbuild.
    fn class_options(&self, path: &Path) -> Result<ClassOptions, Vec<ModuleMessage>> {
        if self.jsx.import_source.is_some() || self.virtual_files.contains_key(path) {
            return Ok(ClassOptions::default());
        }
        let Ok(settings) = timed_io(self.deadline.get(), || Ok(self.tsconfig.for_file(path)))
        else {
            return Err(Vec::new());
        };
        let errors = self.tsconfig.take_errors();
        if !errors.is_empty() {
            return Err(errors);
        }
        if !compile::is_typescript_path(path) || !self.native.borrow().contains(path) {
            return Ok(ClassOptions::default());
        }
        Ok(
            settings.map_or_else(ClassOptions::default, |s| ClassOptions {
                legacy_decorators: s.experimental_decorators == Some(true),
                use_define_for_class_fields: s.use_define_for_class_fields(),
            }),
        )
    }

    fn read_source(&self, path: &Path) -> Result<String, String> {
        if let Some(src) = self.virtual_files.get(path) {
            return Ok(src.clone());
        }
        timed_io(self.deadline.get(), || host::read_text(path))
            .map_err(|e| format!("Could not read file: {e}"))
    }
}

/// What a file loads as.
enum FileKind {
    Script,
    Json,
    Asset,
    Unknown(String),
}

fn file_kind(path: &Path) -> FileKind {
    let ext = compile::ext_lower(path).unwrap_or_default();
    if compile::is_script_path(path) {
        FileKind::Script
    } else if ext == "json" {
        FileKind::Json
    } else if ASSET_EXTS.contains(&ext.as_str()) {
        FileKind::Asset
    } else {
        FileKind::Unknown(ext)
    }
}

struct ModLoader(Rc<State>);

impl Resolver for ModLoader {
    fn resolve<'js>(
        &mut self,
        _ctx: &Ctx<'js>,
        base: &str,
        name: &str,
        _attributes: Option<ImportAttributes<'js>>,
    ) -> opon::Result<String> {
        let state = &self.0;
        let importer = state.importer(base).to_string_lossy().into_owned();
        match state.resolve_name(base, name, ImportKind::Import) {
            Ok(resolved) => {
                state.edges.borrow_mut().push((importer, resolved.clone()));
                Ok(resolved)
            }
            Err(msg) => {
                // Record the failure and hand back a placeholder, so the
                // remaining imports (of this and other modules) still get
                // resolved and every failure is reported, as esbuild does.
                state.record_unresolved(Path::new(&importer), name, &msg);
                Ok(format!("{UNRESOLVED_PREFIX}{msg}"))
            }
        }
    }
}

impl Loader for ModLoader {
    fn load<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        name: &str,
        _attributes: Option<ImportAttributes<'js>>,
    ) -> opon::Result<Module<'js, Declared>> {
        let state = self.0.clone();
        state.loading.set(state.loading.get() + 1);
        let res = load_module(ctx, &state, name);
        state.loading.set(state.loading.get() - 1);
        res
    }
}

/// Where the quoted specifier first appears in an importer's source.
fn locate_specifier(src: &str, spec: &str) -> Option<(u32, u32, String)> {
    ['"', '\'', '`']
        .iter()
        .filter_map(|q| src.find(&format!("{q}{spec}{q}")))
        .min()
        .map(|off| compile::locate(src, off))
}

fn loading_error(state: &State, path: &Path, name: &str, msg: String) -> Error {
    state.record(ModuleMessage {
        file: Some(path.to_path_buf()),
        line: 0,
        col: 0,
        text: msg.clone(),
        line_text: String::new(),
    });
    Error::new_loading_message(name, msg)
}

fn load_module<'js>(
    ctx: &Ctx<'js>,
    state: &State,
    name: &str,
) -> opon::Result<Module<'js, Declared>> {
    if let Some(builtin) = name.strip_prefix("node:") {
        let src = builtin_module_source(ctx, builtin)?;
        return Module::declare(ctx.clone(), name, src);
    }
    if let Some(msg) = name.strip_prefix(UNRESOLVED_PREFIX) {
        // Throws if it ever runs; a named import from it fails to link.
        let src = format!(
            "throw new Error({});\nexport default undefined;\n",
            json_str(msg)
        );
        return Module::declare(ctx.clone(), name, src);
    }
    let path = PathBuf::from(name);
    let source = state
        .read_source(&path)
        .map_err(|msg| loading_error(state, &path, name, msg))?;
    let code = match file_kind(&path) {
        FileKind::Asset => "export default {};\n".to_string(),
        FileKind::Json => json_module(&path, &source).map_err(|m| {
            let text = m.text.clone();
            state.record(m);
            Error::new_loading_message(name, text)
        })?,
        FileKind::Unknown(ext) => {
            return Err(loading_error(
                state,
                &path,
                name,
                format!("No loader is configured for \".{ext}\" files"),
            ));
        }
        FileKind::Script => {
            let fail = |msgs: Vec<ModuleMessage>| {
                let text = msgs.first().map(|m| m.text.clone()).unwrap_or_default();
                for m in msgs {
                    state.record(m);
                }
                Error::new_loading_message(name, text)
            };
            let class = state.class_options(&path).map_err(fail)?;
            let compiled = state
                .modules
                .compile(&path, &source, &state.jsx, class)
                .map_err(fail)?;
            if compiled.format == Format::CommonJs {
                state
                    .cjs_code
                    .borrow_mut()
                    .insert(name.to_string(), compiled.code.clone());
                let facade = cjs_facade(ctx, state, name, &compiled.cjs_exports)?;
                return declare(ctx, state, &path, name, facade);
            }
            esm_code(state, &path, &compiled)
        }
    };
    declare(ctx, state, &path, name, code)
}

fn declare<'js>(
    ctx: &Ctx<'js>,
    state: &State,
    path: &Path,
    name: &str,
    code: String,
) -> opon::Result<Module<'js, Declared>> {
    let recorded = state.errors.borrow().len();
    let module = match Module::declare(ctx.clone(), name, code) {
        Ok(m) => m,
        // Declaring resolves the module's imports; a failed one is already
        // recorded with a better message.
        Err(Error::Exception) if state.errors.borrow().len() > recorded => {
            return Err(Error::Exception);
        }
        // Opon rejected the compiled code (a syntax error the parser lets pass, say).
        // Go runs one bundled module, so its error is the plain
        // "SyntaxError: ..." of the engine, without a file or stack.
        Err(Error::Exception) => {
            let msg = exception_text(ctx.catch());
            state.compile_error.borrow_mut().get_or_insert(msg.clone());
            return Err(Error::new_loading_message(name, msg));
        }
        Err(e) => return Err(e),
    };
    let meta = module.meta()?;
    meta.set("url", host::file_url(path))?;
    meta.set("filename", host::to_slash(path))?;
    meta.set(
        "dirname",
        host::to_slash(path.parent().unwrap_or(Path::new("/"))),
    )?;
    Ok(module)
}

/// The final source of a compiled ES module: CommonJS-style free names the
/// module reads get module-local definitions on its first line.
fn esm_code(state: &State, path: &Path, c: &compile::Compiled) -> String {
    let name_json = json_str(&path.to_string_lossy());
    let mut prefix = String::new();
    if c.free.require {
        prefix.push_str(&format!(
            "var require = globalThis.__krateRequireFrom({name_json});"
        ));
    }
    if state.node_shims && c.free.dirname {
        let dir = host::to_slash(path.parent().unwrap_or(Path::new("/")));
        prefix.push_str(&format!("var __dirname = {};", json_str(&dir)));
    }
    if state.node_shims && c.free.filename {
        prefix.push_str(&format!(
            "var __filename = {};",
            json_str(&host::to_slash(path))
        ));
    }
    // An ES module that also assigns module.exports: its CommonJS value
    // becomes the default export.
    let cjs_mix = (c.free.module || c.free.exports)
        && !c.has_default_export
        && (c.code.contains("module.exports") || c.code.contains("exports."));
    if cjs_mix {
        prefix.push_str("var module = { exports: {} }; var exports = module.exports;");
    }
    let mut code = prefix + &c.code;
    if cjs_mix {
        code.push_str("\nexport default module.exports;\n");
    }
    code
}

fn json_str(s: &str) -> String {
    serde_json::Value::String(s.to_string()).to_string()
}

/// An ES module re-exporting `expr`: `default_expr` as the default and each
/// key as a named export.
fn facade(expr: &str, default_expr: &str, keys: &[String]) -> String {
    let mut out = format!("const {FACADE_BINDING} = {expr};\nexport default {default_expr};\n");
    let named: Vec<String> = keys
        .iter()
        .filter(|k| host::is_export_ident(k) && k.as_str() != FACADE_BINDING)
        .map(|k| format!("{k} = {FACADE_BINDING}[{}]", json_str(k)))
        .collect();
    if !named.is_empty() {
        out.push_str(&format!("export const {};\n", named.join(", ")));
    }
    out
}

fn export_keys<'js>(ctx: &Ctx<'js>, v: Value<'js>) -> opon::Result<Vec<String>> {
    let f: Function = ctx.globals().get("__krateExportKeys")?;
    f.call((v,))
}

/// The source of the ES module facade over a CommonJS module's exports.
///
/// The module runs now, at load time, so the facade can export every key
/// its exports object ends up with (esbuild-like). When it require()s an ES
/// module, which cannot load while another module is loading, it runs when
/// the facade evaluates instead, and only the statically visible names in
/// `static_names` are exported. The default export follows esbuild:
/// exports.default for a transpiled ES module (__esModule), module.exports
/// otherwise.
fn cjs_facade<'js>(
    ctx: &Ctx<'js>,
    state: &State,
    name: &str,
    static_names: &[String],
) -> opon::Result<String> {
    let load: Function = ctx.globals().get("__krateCjsLoad")?;
    state.esm_refused.set(false);
    let ran: opon::Result<Value> = load.call((name,));
    let keys = if state.esm_refused.replace(false) {
        if matches!(ran, Err(Error::Exception)) {
            let _ = ctx.catch();
        }
        let forget: Function = ctx.globals().get("__krateCjsForget")?;
        forget.call::<_, ()>((name,))?;
        static_names.to_vec()
    } else {
        export_keys(ctx, ran?)?
    };
    let b = FACADE_BINDING;
    Ok(facade(
        &format!("globalThis.__krateCjsLoad({})", json_str(name)),
        &format!("({b} && {b}.__esModule && \"default\" in {b}) ? {b}.default : {b}"),
        &keys,
    ))
}

fn builtin_module_source(ctx: &Ctx<'_>, name: &str) -> opon::Result<String> {
    if SHIMMED_BUILTINS.contains(&name) {
        let shims: Object = ctx.globals().get("__krateNodeShims")?;
        let obj: Value = shims.get(name)?;
        let keys = export_keys(ctx, obj)?;
        return Ok(facade(
            &format!("globalThis.__krateNodeShims[{}]", json_str(name)),
            FACADE_BINDING,
            &keys,
        ));
    }
    Ok(format!(
        "throw new Error({});\nexport default {{}};\n",
        json_str(&resolve::unsupported_builtin_message(name))
    ))
}

fn json_module(path: &Path, source: &str) -> Result<String, ModuleMessage> {
    let value: serde_json::Value = serde_json::from_str(source).map_err(|e| {
        let line_text = source
            .lines()
            .nth(e.line().saturating_sub(1))
            .unwrap_or("")
            .to_string();
        ModuleMessage {
            file: Some(path.to_path_buf()),
            line: e.line() as u32,
            col: e.column() as u32,
            text: format!("Invalid JSON: {e}"),
            line_text,
        }
    })?;
    let keys: Vec<String> = value
        .as_object()
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    Ok(facade(source.trim(), FACADE_BINDING, &keys))
}

/// "Name: message" of a thrown value, without the stack.
fn exception_text(v: Value<'_>) -> String {
    if let Some(obj) = v.as_object() {
        let message: Option<String> = obj.get("message").ok().flatten();
        if let Some(message) = message {
            let name: Option<String> = obj.get("name").ok().flatten();
            return match name {
                Some(n) if !n.is_empty() => format!("{n}: {message}"),
                _ => message,
            };
        }
    }
    describe(v)
}

/// Text of a thrown value: "Name: message" plus the stack when there is one.
fn describe(v: Value<'_>) -> String {
    if let Some(obj) = v.as_object() {
        let message: Option<String> = obj.get("message").ok().flatten();
        if let Some(message) = message {
            let name: Option<String> = obj.get("name").ok().flatten();
            let stack: Option<String> = obj.get("stack").ok().flatten();
            let mut s = match name {
                Some(n) if !n.is_empty() => format!("{n}: {message}"),
                _ => message,
            };
            if let Some(st) = stack {
                // Some engines repeat the name and message there.
                let frames = st.strip_prefix(s.as_str()).unwrap_or(&st).trim_end();
                let frames = frames.trim_start_matches('\n');
                if !frames.trim().is_empty() {
                    s.push('\n');
                    s.push_str(frames);
                }
            }
            return s;
        }
    }
    if let Some(s) = v.as_string().and_then(|s| s.to_string().ok()) {
        return s;
    }
    let ctx = v.ctx().clone();
    ctx.json_stringify(v)
        .ok()
        .flatten()
        .and_then(|s| s.to_string().ok())
        .unwrap_or_else(|| "unknown error".into())
}

fn throw(ctx: &Ctx<'_>, msg: &str) -> Error {
    Exception::throw_message(ctx, msg)
}

/// Installs the host functions the polyfills, node shims and CommonJS
/// loader call.
fn register_hosts<'js>(
    ctx: &Ctx<'js>,
    state: &Rc<State>,
    console: Option<ConsoleHook>,
) -> opon::Result<()> {
    let g = ctx.globals();
    for (name, level) in [
        ("console_log", ConsoleLevel::Log),
        ("console_warn", ConsoleLevel::Warn),
        ("console_error", ConsoleLevel::Error),
    ] {
        let hook = console.clone();
        g.set(
            name,
            Function::new(ctx.clone(), move |line: String| match &hook {
                Some(h) => h(level, &line),
                None => match level {
                    ConsoleLevel::Log => krate_diag::outln!("{line}"),
                    ConsoleLevel::Warn => krate_diag::errln!("WARN: {line}"),
                    ConsoleLevel::Error => krate_diag::errln!("ERROR: {line}"),
                },
            })?,
        )?;
    }
    g.set(
        "__go_url_parse",
        Function::new(ctx.clone(), |input: String, base: String| {
            host::url_parse(&input, &base)
        })?,
    )?;

    let st = state.clone();
    g.set(
        "__krateHostResolve",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, spec: String, from: String| -> opon::Result<String> {
                st.resolve_name(&from, &spec, ImportKind::Require)
                    .map_err(|msg| {
                        st.record_unresolved(Path::new(&from), &spec, &msg);
                        throw(
                            &ctx,
                            &format!("Cannot find module '{spec}' from '{from}': {msg}"),
                        )
                    })
            },
        )?,
    )?;

    let st = state.clone();
    g.set(
        "__krateHostLoad",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, name: String| -> opon::Result<Object<'js>> {
                host_load(&ctx, &st, &name)
            },
        )?,
    )?;

    let st = state.clone();
    g.set(
        "__krateHostImportSync",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, name: String| -> opon::Result<Value<'js>> {
                if st.loading.get() > 0 {
                    st.esm_refused.set(true);
                    return Err(throw(
                        &ctx,
                        &format!("require() of the ES module {name} is not supported while modules are loading; import it instead"),
                    ));
                }
                let promise = Module::import(&ctx, name.clone())?;
                match promise.finish::<Value>() {
                    Err(Error::WouldBlock) => Err(throw(
                        &ctx,
                        &format!("require() of the ES module {name}, which uses top-level await, is not supported; import it instead"),
                    )),
                    other => other,
                }
            },
        )?,
    )?;

    g.set(
        "__krateHostBuiltinError",
        Function::new(ctx.clone(), |name: String| {
            resolve::unsupported_builtin_message(&name)
        })?,
    )?;
    Ok(())
}

/// require()'s view of a file: JSON text, an empty asset, an ES module to
/// import, or a compiled CommonJS wrapper function.
fn host_load<'js>(ctx: &Ctx<'js>, state: &State, name: &str) -> opon::Result<Object<'js>> {
    let out = Object::new(ctx.clone())?;
    let path = PathBuf::from(name);
    let fail = |msgs: Vec<ModuleMessage>| {
        let text = msgs
            .first()
            .map(|m| match &m.file {
                Some(f) if m.line > 0 => {
                    format!("{}:{}:{}: {}", f.display(), m.line, m.col, m.text)
                }
                _ => m.text.clone(),
            })
            .unwrap_or_default();
        for m in msgs {
            state.record(m);
        }
        throw(ctx, &text)
    };
    let pending = state.cjs_code.borrow_mut().remove(name);
    let code = match pending {
        Some(code) => code,
        None => {
            let source = state.read_source(&path).map_err(|msg| {
                fail(vec![ModuleMessage {
                    file: Some(path.clone()),
                    line: 0,
                    col: 0,
                    text: msg,
                    line_text: String::new(),
                }])
            })?;
            match file_kind(&path) {
                FileKind::Json => {
                    out.set("kind", "json")?;
                    out.set("text", source)?;
                    return Ok(out);
                }
                FileKind::Asset => {
                    out.set("kind", "asset")?;
                    return Ok(out);
                }
                FileKind::Unknown(ext) => {
                    return Err(throw(
                        ctx,
                        &format!("No loader is configured for \".{ext}\" files: {name}"),
                    ));
                }
                FileKind::Script => {}
            }
            let class = state.class_options(&path).map_err(fail)?;
            let compiled = state
                .modules
                .compile(&path, &source, &state.jsx, class)
                .map_err(fail)?;
            if compiled.format == Format::Esm && compiled.module_syntax {
                out.set("kind", "esm")?;
                return Ok(out);
            }
            if compiled.format == Format::Esm {
                compile::compile(&path, &source, &state.jsx, Some(Format::CommonJs), class)
                    .map_err(fail)?
                    .code
            } else {
                compiled.code.clone()
            }
        }
    };
    let wrapped =
        format!("(function (exports, require, module, __filename, __dirname) {{{code}\n}})");
    let mut eval_opts = EvalOptions::default();
    eval_opts.strict = false;
    eval_opts.filename = Some(name.to_string());
    let f: Function = ctx.eval_with_options(wrapped, eval_opts)?;
    out.set("kind", "cjs")?;
    out.set("fn", f)?;
    Ok(out)
}

fn install<'js>(ctx: &Ctx<'js>, state: &Rc<State>, opts: &Options) -> opon::Result<()> {
    register_hosts(ctx, state, opts.console.clone())?;
    let origin = Instant::now();
    ctx.globals().set(
        "__krateClock",
        Function::new(ctx.clone(), move || origin.elapsed().as_secs_f64() * 1000.0)?,
    )?;
    let deadline = state.deadline.clone();
    for (name, src) in PRELUDE {
        run_script(ctx, &format!("krate:webapi/{name}.js"), src)?;
    }
    let g = ctx.globals();
    let process = Object::new(ctx.clone())?;
    let env = Object::new(ctx.clone())?;
    for (k, v) in &opts.env {
        env.set(k.as_str(), v.as_str())?;
    }
    process.set("env", env)?;
    g.set("process", process)?;

    if state.node_shims {
        g.set("__krateCwd", host::to_slash(&state.cwd))?;
        g.set("__krateOS", ctx.json_parse(host::os_info().to_string())?)?;
        let argv: Vec<String> = std::env::args().collect();
        let info = serde_json::json!({ "argv": argv, "platform": host::node_platform() });
        g.set("__krateNodeInfo", ctx.json_parse(info.to_string())?)?;
        let cwd = state.cwd.clone();
        let dl = deadline.clone();
        g.set(
            "__krateFsRead",
            Function::new(ctx.clone(), move |ctx: Ctx<'js>, p: String| match timed_io(
                dl.get(),
                || host::read_text(host::fs_path(&cwd, &p)),
            ) {
                Ok(s) => Ok(Some(s)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(Exception::throw_message(&ctx, &e.to_string())),
            })?,
        )?;
        let cwd = state.cwd.clone();
        let dl = deadline.clone();
        g.set(
            "__krateFsExists",
            Function::new(ctx.clone(), move |p: String| {
                i32::from(
                    timed_io(dl.get(), || host::fs_path(&cwd, &p).try_exists()).unwrap_or(false),
                )
            })?,
        )?;
        let cwd = state.cwd.clone();
        let dl = deadline.clone();
        g.set(
            "__krateFsStat",
            Function::new(ctx.clone(), move |p: String| {
                timed_io(dl.get(), || std::fs::metadata(host::fs_path(&cwd, &p)))
                    .ok()
                    .map(|m| if m.is_dir() { "d" } else { "f" })
            })?,
        )?;
        let cwd = state.cwd.clone();
        let dl = deadline.clone();
        g.set(
            "__krateFsReaddir",
            Function::new(ctx.clone(), move |p: String| {
                timed_io(dl.get(), || {
                    std::fs::read_dir(host::fs_path(&cwd, &p)).map(|rd| {
                        let mut names: Vec<String> = rd
                            .filter_map(|e| e.ok())
                            .map(|e| e.file_name().to_string_lossy().into_owned())
                            .collect();
                        names.sort();
                        names
                    })
                })
                .ok()
            })?,
        )?;
        run_script(ctx, "krate:node/shims.js", NODE_SHIMS_JS)?;
        run_script(ctx, "krate:node/globals.js", NODE_GLOBALS_JS)?;
    }
    run_script(ctx, "krate:node/cjs.js", CJS_JS)?;
    let keys: Function = ctx.eval(
        "(function (v) { if (v === null || v === undefined) return []; return Object.keys(Object(v)); })",
    )?;
    g.set("__krateExportKeys", keys)?;
    Ok(())
}

fn run_script(ctx: &Ctx<'_>, name: &str, src: &str) -> opon::Result<()> {
    let mut o = EvalOptions::default();
    o.strict = false;
    o.filename = Some(name.to_string());
    ctx.eval_with_options::<(), _>(src, o)
}

fn error_expr() -> String {
    format!("typeof globalThis.{ERROR_GLOBAL} === \"string\" ? globalThis.{ERROR_GLOBAL} : \"\"")
}
fn result_expr() -> String {
    format!("JSON.stringify(globalThis.{RESULT_GLOBAL} ?? null)")
}
fn until_expr() -> String {
    format!(
        "globalThis.{RESULT_GLOBAL} !== undefined || typeof globalThis.{ERROR_GLOBAL} === \"string\""
    )
}

/// A Opon runtime set up for one set of options: the loader, the
/// limits and the evaluation state.
pub(crate) struct Engine {
    // Dropped in this order: the context before its runtime.
    pub(crate) context: Context,
    pub(crate) rt: Runtime,
    state: Rc<State>,
    limit: Duration,
    mem_limit: usize,
}

impl Engine {
    pub(crate) fn new(opts: &Options) -> Result<Engine, EvalError> {
        let engine = |e: Error| EvalError::Engine {
            message: format!("creating JS runtime: {e}"),
        };
        let cwd = resolve::clean(
            &std::path::absolute(&opts.resolve_dir).unwrap_or_else(|_| opts.resolve_dir.clone()),
        );
        let sourcefile = opts.sourcefile.as_deref().unwrap_or("__krate_entry.ts");
        let entry = resolve::clean(&cwd.join(sourcefile));
        let mut virtual_files: HashMap<PathBuf, String> = opts
            .virtual_files
            .iter()
            .map(|(p, s)| (resolve::clean(p), s.clone()))
            .collect();
        virtual_files.insert(entry.clone(), opts.source.clone());

        let limit = crate::timeout(opts)?;
        let deadline = Rc::new(Cell::new(deadline_after(limit)?));
        let state = Rc::new(State {
            deadline: deadline.clone(),
            entry,
            cwd,
            virtual_files,
            hook: opts.resolve_import.clone(),
            node_shims: opts.node_shims,
            jsx: JsxSettings {
                import_source: opts.jsx_import_source.clone(),
            },
            modules: opts.modules.clone().unwrap_or_default(),
            errors: RefCell::default(),
            cjs_code: RefCell::default(),
            loading: Cell::new(0),
            esm_refused: Cell::new(false),
            edges: RefCell::default(),
            native: RefCell::default(),
            tsconfig: TsconfigCache::default(),
            compile_error: RefCell::default(),
        });

        let rt = Runtime::new().map_err(engine)?;
        let mem_limit = crate::memory_limit(opts);
        rt.set_memory_limit(mem_limit);
        rt.set_max_stack_size(STACK_LIMIT);
        rt.set_interrupt_handler(Some(Box::new(move || Instant::now() >= deadline.get())));
        rt.set_loader(ModLoader(state.clone()), ModLoader(state.clone()));
        let context = Context::full(&rt).map_err(engine)?;
        Ok(Engine {
            context,
            rt,
            state,
            limit,
            mem_limit,
        })
    }

    pub(crate) fn deadline(&self) -> Instant {
        self.state.deadline.get()
    }

    /// Gives the next piece of work the full time limit again.
    pub(crate) fn reset_deadline(&self) -> Result<(), EvalError> {
        self.state.deadline.set(deadline_after(self.limit)?);
        Ok(())
    }

    pub(crate) fn timeout_err(&self) -> EvalError {
        EvalError::Timeout {
            message: format!(
                "the evaluation ran longer than {} (KRATE_JS_TIMEOUT raises the limit)",
                format_duration(self.limit)
            ),
        }
    }

    /// Installs the globals (and `extra`), evaluates the entry and returns
    /// the result JSON.
    pub(crate) fn evaluate(
        &self,
        opts: &Options,
        extra: impl for<'js> FnOnce(&Ctx<'js>) -> opon::Result<()>,
    ) -> Result<String, EvalError> {
        let state = &self.state;
        let deadline = self.deadline();
        let timeout_err = || self.timeout_err();
        let res = self.context.with(|ctx| {
            if let Err(e) = install(&ctx, state, opts).and_then(|()| extra(&ctx)) {
                let msg = caught(&ctx, e);
                return Err(classify(msg, deadline, &timeout_err, |m| {
                    EvalError::Engine {
                        message: format!("installing the JS runtime globals: {m}"),
                    }
                }));
            }

            let entry_name = state.entry.to_string_lossy().into_owned();
            let mut rejected: Option<String> = None;
            match Module::import(&ctx, entry_name) {
                Ok(promise) => {
                    let job_failure = drive(&ctx, &promise, opts.await_jobs, deadline);
                    match promise.state() {
                        PromiseState::Rejected => {
                            let reason = match promise.result::<Value>() {
                                Some(Err(e)) => caught(&ctx, e),
                                _ => "module evaluation failed".into(),
                            };
                            rejected = Some(reason);
                        }
                        // Timer hooks can fail after the entry settles.
                        _ if job_failure.is_some() => rejected = job_failure,
                        _ => {}
                    }
                }
                Err(e) => rejected = Some(caught(&ctx, e)),
            }

            if Instant::now() >= deadline {
                return Err(timeout_err());
            }
            let thrown = match ctx.eval::<String, _>(error_expr()) {
                Ok(s) if !s.is_empty() => Some(s),
                Ok(_) => None,
                Err(e) => Some(caught(&ctx, e)),
            };
            let result = if rejected.is_none() && thrown.is_none() {
                match ctx.eval::<Option<String>, _>(result_expr()) {
                    Ok(s) => s.filter(|s| s != "null"),
                    Err(e) => {
                        rejected = Some(caught(&ctx, e));
                        None
                    }
                }
            } else {
                None
            };

            let module_errors = state.sorted_errors();
            if !module_errors.is_empty() && result.is_none() {
                return Err(EvalError::Module(module_errors));
            }
            if let Some(msg) = state.compile_error.borrow_mut().take()
                && result.is_none()
            {
                return Err(EvalError::Runtime { message: msg });
            }
            if let Some(text) = thrown {
                return Err(EvalError::Thrown(ThrownError {
                    text: explain_missing_builtin(text),
                }));
            }
            if let Some(msg) = rejected {
                return Err(classify(msg, deadline, &timeout_err, |m| {
                    EvalError::Runtime {
                        message: explain_missing_builtin(m),
                    }
                }));
            }
            result.ok_or(EvalError::NoResult)
        });
        if Instant::now() >= deadline {
            return Err(timeout_err());
        }
        self.out_of_memory_check(res)
    }

    /// Out of memory with the heap still full (the data stays reachable
    /// from the module scope) leaves the engine unable to allocate the
    /// error or the rejection: the exception is null, or dropped so that
    /// the entry promise never settles and no result is set. Tell those
    /// apart from a plain missing result by how close the heap is to the
    /// limit.
    pub(crate) fn out_of_memory_check(
        &self,
        res: Result<String, EvalError>,
    ) -> Result<String, EvalError> {
        match res {
            Err(EvalError::NoResult) if heap_exhausted(&self.rt, self.mem_limit) => {
                Err(out_of_memory(None))
            }
            Err(EvalError::Runtime { message })
                if (message == "null" || message == "unknown error")
                    && heap_exhausted(&self.rt, self.mem_limit) =>
            {
                Err(out_of_memory(None))
            }
            other => other,
        }
    }

    /// Calls the global function `func` with string arguments. It returns
    /// a string, or a Promise of one, which is awaited (jobs and timers
    /// run until it settles or the time limit passes).
    pub(crate) fn call(&self, func: &str, args: &[String]) -> Result<String, EvalError> {
        self.reset_deadline()?;
        let deadline = self.deadline();
        let timeout_err = || self.timeout_err();
        let res = self.context.with(|ctx| {
            let f: Function = ctx.globals().get(func).map_err(|e| EvalError::Engine {
                message: format!("{func} is not a function: {e}"),
            })?;
            let args: Vec<Value> = args
                .iter()
                .map(|a| opon::String::from_str(ctx.clone(), a).map(|s| s.into_value()))
                .collect::<opon::Result<_>>()
                .map_err(|e| EvalError::Engine {
                    message: e.to_string(),
                })?;
            let mut list = opon::function::Args::new(ctx.clone(), args.len());
            for a in args {
                list.push_arg(a).map_err(|e| EvalError::Engine {
                    message: e.to_string(),
                })?;
            }
            let out: Value = match f.call_arg(list) {
                Ok(v) => v,
                Err(e) => {
                    let msg = caught(&ctx, e);
                    return Err(classify(msg, deadline, &timeout_err, |m| {
                        EvalError::Runtime { message: m }
                    }));
                }
            };
            let value = match out.as_promise() {
                Some(p) => {
                    let p = p.clone();
                    let failure = settle(&ctx, &p, deadline);
                    match p.state() {
                        PromiseState::Resolved => p.result::<Value>().and_then(|r| r.ok()),
                        PromiseState::Rejected => {
                            let reason = match p.result::<Value>() {
                                Some(Err(e)) => caught(&ctx, e),
                                _ => "the call was rejected".into(),
                            };
                            return Err(classify(reason, deadline, &timeout_err, |m| {
                                EvalError::Runtime { message: m }
                            }));
                        }
                        PromiseState::Pending => {
                            if Instant::now() >= deadline {
                                return Err(timeout_err());
                            }
                            return Err(EvalError::Runtime {
                                message: failure
                                    .unwrap_or_else(|| "the returned Promise never settled".into()),
                            });
                        }
                    }
                }
                None => {
                    // Work the call queued (an unawaited promise) still runs.
                    let _ = ctx.drain_jobs();
                    Some(out)
                }
            };
            match value.and_then(|v| v.as_string().map(|s| s.to_string())) {
                Some(Ok(s)) => Ok(s),
                Some(Err(e)) => Err(EvalError::Engine {
                    message: e.to_string(),
                }),
                None => Err(EvalError::NoResult),
            }
        });
        if Instant::now() >= deadline {
            return Err(timeout_err());
        }
        self.out_of_memory_check(res)
    }
}

impl Engine {
    pub(crate) fn exec(&self, src: &str) -> Result<(), EvalError> {
        self.reset_deadline()?;
        self.context.with(|ctx| {
            run_script(&ctx, "krate:session.js", src).map_err(|e| EvalError::Runtime {
                message: caught(&ctx, e),
            })
        })
    }
}

fn deadline_after(limit: Duration) -> Result<Instant, EvalError> {
    Instant::now()
        .checked_add(limit)
        .ok_or_else(|| EvalError::Engine {
            message: "evaluation timeout is out of range".into(),
        })
}

/// Evaluates the options' entry and returns the result JSON.
pub(crate) fn run(opts: &Options) -> Result<String, EvalError> {
    Engine::new(opts)?.evaluate(opts, |_| Ok(()))
}

/// Runs jobs and timers until `promise` settles or the deadline passes;
/// the text of the first job that failed outright.
fn settle(ctx: &Ctx<'_>, promise: &Promise<'_>, deadline: Instant) -> Option<String> {
    let mut failed: Option<String> = None;
    let globals = ctx.globals();
    loop {
        while let Err(e) = ctx.drain_jobs() {
            let text = match e.into_value(ctx) {
                Ok(v) => describe(v),
                Err(err) => caught(ctx, err),
            };
            failed.get_or_insert(text);
            if Instant::now() >= deadline {
                return failed;
            }
        }
        if Instant::now() >= deadline || promise.state() != PromiseState::Pending {
            return failed;
        }
        let next: f64 = match globals
            .get::<_, Function>("__krate_timers_next")
            .and_then(|f| f.call(()))
        {
            Ok(next) => next,
            Err(e) => return Some(caught(ctx, e)),
        };
        if next == -1.0 {
            return failed;
        }
        let Ok(wait) = Duration::try_from_secs_f64(next / 1000.0) else {
            return Some("invalid JavaScript timer delay".into());
        };
        let remaining = deadline.saturating_duration_since(Instant::now());
        std::thread::sleep(wait.min(remaining));
        if Instant::now() >= deadline {
            return failed;
        }
        if let Err(e) = globals
            .get::<_, Function>("__krate_timers_run")
            .and_then(|f| f.call::<_, Value>(()))
        {
            return Some(caught(ctx, e));
        }
    }
}

/// Whether the heap is within 1/16 of the memory limit.
fn heap_exhausted(rt: &Runtime, limit: usize) -> bool {
    let used = rt.memory_usage().used;
    used + (limit / 16).max(256 << 10) >= limit
}

fn out_of_memory(detail: Option<&str>) -> EvalError {
    let base =
        "the embedded JavaScript engine ran out of memory (KRATE_JS_MEMORY_MB raises the limit)";
    EvalError::OutOfMemory {
        message: match detail {
            Some(d) => format!("{base}: {d}"),
            None => base.to_string(),
        },
    }
}

/// Runs pending jobs. With `await_jobs`, it also runs timers until the result
/// or error global is set or nothing is left to run; otherwise only until the
/// entry's evaluation settles.
///
/// Returns the text of the first job that failed outright. A job fails
/// rather than rejecting a promise when the engine itself gives up (out of
/// memory, interrupted), and then the entry promise may never settle.
fn drive(
    ctx: &Ctx<'_>,
    promise: &Promise<'_>,
    await_jobs: bool,
    deadline: Instant,
) -> Option<String> {
    let mut failed: Option<String> = None;
    let mut note = |text: String| {
        failed.get_or_insert(text);
    };
    if !await_jobs {
        match promise.finish::<Value>() {
            Ok(_) | Err(Error::WouldBlock) => {}
            Err(e) if promise.state() == PromiseState::Pending => note(caught(ctx, e)),
            // A rejection of the entry promise; the caller reads it.
            Err(_) => {
                let _ = ctx.catch();
            }
        }
        return failed;
    }
    let globals = ctx.globals();
    let until_src = until_expr();
    let until = |ctx: &Ctx<'_>| ctx.eval::<bool, _>(until_src.as_str()).unwrap_or(true);
    loop {
        while let Err(e) = ctx.drain_jobs() {
            match e.into_value(ctx) {
                Ok(v) => note(describe(v)),
                Err(err) => note(caught(ctx, err)),
            }
            if Instant::now() >= deadline {
                return failed;
            }
        }
        if Instant::now() >= deadline || until(ctx) {
            return failed;
        }
        let next: f64 = match globals
            .get::<_, Function>("__krate_timers_next")
            .and_then(|f| f.call(()))
        {
            Ok(next) => next,
            Err(e) => return Some(caught(ctx, e)),
        };
        if next == -1.0 {
            return failed;
        }
        let Ok(wait) = Duration::try_from_secs_f64(next / 1000.0) else {
            return Some("invalid JavaScript timer delay".into());
        };
        let remaining = deadline.saturating_duration_since(Instant::now());
        if wait >= remaining {
            std::thread::sleep(remaining);
            return failed;
        }
        std::thread::sleep(wait);
        if Instant::now() >= deadline {
            return failed;
        }
        if let Err(e) = globals
            .get::<_, Function>("__krate_timers_run")
            .and_then(|f| f.call::<_, Value>(()))
        {
            return Some(caught(ctx, e));
        }
    }
}

/// The text of a failed call's exception.
fn caught(ctx: &Ctx<'_>, e: Error) -> String {
    match e {
        Error::Exception => describe(ctx.catch()),
        other => other.to_string(),
    }
}

fn classify(
    msg: String,
    deadline: Instant,
    timeout_err: &dyn Fn() -> EvalError,
    other: impl FnOnce(String) -> EvalError,
) -> EvalError {
    if msg.contains("out of memory") || msg.contains("Allocation failed") {
        return out_of_memory(Some(&msg));
    }
    if msg.contains("interrupted") && Instant::now() >= deadline {
        return timeout_err();
    }
    other(msg)
}

/// A named import from a built-in the runtime lacks fails to link before
/// its stub can throw; report it with the stub's message.
fn explain_missing_builtin(text: String) -> String {
    const MARK: &str = "module 'node:";
    let Some(i) = text.find(MARK) else {
        return text;
    };
    let rest = &text[i + MARK.len()..];
    let name = rest.split('\'').next().unwrap_or("");
    if name.is_empty() || SHIMMED_BUILTINS.contains(&name) {
        return text;
    }
    resolve::unsupported_builtin_message(name)
}

fn format_duration(d: Duration) -> String {
    if d.subsec_millis() == 0 {
        format!("{}s", d.as_secs())
    } else {
        format!("{}ms", d.as_millis())
    }
}

fn timed_io<T>(deadline: Instant, op: impl FnOnce() -> std::io::Result<T>) -> std::io::Result<T> {
    let check = || {
        if Instant::now() >= deadline {
            Err(std::io::ErrorKind::TimedOut.into())
        } else {
            Ok::<_, std::io::Error>(())
        }
    };
    check()?;
    let result = op();
    check()?;
    result
}

#[test]
fn host_io_checks_both_sides_of_deadline() {
    assert!(timed_io::<()>(Instant::now(), || panic!()).is_err());
    let deadline = Instant::now() + Duration::from_millis(5);
    assert!(
        timed_io(deadline, || {
            std::thread::sleep(Duration::from_millis(10));
            Ok(())
        })
        .is_err()
    );
}
