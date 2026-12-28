// Ports of the in-scope cases of Go's jseval_test.go and resolve_test.go,
// plus config-evaluation cases for the Rust evaluator.

use crate::bootstrap;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use krate_jseval::{EvalError, Options, eval};
use serde_json::{Value, json};

fn write(dir: &Path, rel: &str, body: &str) -> PathBuf {
    let p = dir.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, body).unwrap();
    p
}

fn tempdir() -> tempfile::TempDir {
    // Resolved: macOS's temporary directory is behind a link, and Windows
    // may name it by its short name.
    let base = krate_diag::paths::canonicalize(std::env::temp_dir()).unwrap();
    tempfile::tempdir_in(base).unwrap()
}

fn opts(dir: &Path, source: &str) -> Options {
    Options {
        source: source.into(),
        resolve_dir: dir.to_path_buf(),
        await_jobs: true,
        ..Options::default()
    }
}

fn run(dir: &Path, source: &str) -> Value {
    eval(&opts(dir, source)).unwrap_or_else(|e| panic!("eval failed: {e}"))
}

/// Evaluates `dir/<file>` the way config loading does.
fn eval_config(dir: &Path, file: &str, env: HashMap<String, String>) -> Result<Value, EvalError> {
    eval(&Options {
        source: bootstrap::config_eval_bootstrap(&format!("./{file}"), "build", "production"),
        resolve_dir: dir.to_path_buf(),
        sourcefile: Some("krate-config-bootstrap.ts".into()),
        env,
        await_jobs: true,
        node_shims: true,
        ..Options::default()
    })
}

#[test]
fn basic_value() {
    let d = tempdir();
    let v = run(
        d.path(),
        "globalThis.__krateEvalResult = { a: 1, b: \"x\" };",
    );
    assert_eq!(v, json!({"a": 1, "b": "x"}));
}

#[test]
fn resolves_imports() {
    let d = tempdir();
    write(d.path(), "helper.ts", "export const value = 41;\n");
    let v = run(
        d.path(),
        "import { value } from './helper';\nglobalThis.__krateEvalResult = { n: value + 1 };",
    );
    assert_eq!(v, json!({"n": 42}));
}

#[test]
fn import_meta_dirname_and_filename() {
    let d = tempdir();
    write(
        d.path(),
        "sub/helper.ts",
        "export const here = { dir: import.meta.dirname, file: import.meta.filename, url: import.meta.url, text: 'import.meta.dirname stays', tpl: `${import.meta.filename}!` };\n",
    );
    let v = run(
        d.path(),
        "import { here } from './sub/helper';\nglobalThis.__krateEvalResult = { here };",
    );
    // With "/" on Windows too, as the path shim joins them.
    let sub = krate_diag::paths::canonicalize(d.path().join("sub")).unwrap();
    let sub = sub.to_string_lossy().replace('\\', "/");
    assert_eq!(v["here"]["dir"], sub);
    assert_eq!(v["here"]["file"], format!("{sub}/helper.ts"));
    assert_eq!(v["here"]["tpl"], format!("{sub}/helper.ts!"));
    assert_eq!(v["here"]["text"], "import.meta.dirname stays");
    assert!(v["here"]["url"].as_str().unwrap().starts_with("file:///"));
}

#[test]
fn typescript_type_imports_and_enums() {
    let d = tempdir();
    write(
        d.path(),
        "types.ts",
        "export interface Shape { kind: string }\nexport type Id = string;\n",
    );
    write(
        d.path(),
        "lib.ts",
        "import type { Shape } from './types';\nimport { Id } from './types';\nexport enum Color { Red = 'red', Blue = 'blue' }\nexport const enum Size { S = 1, M }\nexport function make(id: Id): Shape & { id: Id } { return { kind: Color.Blue, id }; }\nexport const m: number = Size.M;\n",
    );
    let v = run(
        d.path(),
        "import { make, Color, m } from './lib';\nconst s = make('a' as string);\nglobalThis.__krateEvalResult = { s, red: Color.Red, m };",
    );
    assert_eq!(
        v,
        json!({"s": {"kind": "blue", "id": "a"}, "red": "red", "m": 2})
    );
}

#[test]
fn krate_package_with_exports() {
    let d = tempdir();
    write(
        d.path(),
        "node_modules/@krate/core/package.json",
        r#"{"name":"@krate/core","type":"module","exports":{".":{"types":"./dist/index.d.ts","import":"./dist/index.js"},"./config":{"import":"./dist/config.js"},"./*":"./dist/*.js"}}"#,
    );
    write(
        d.path(),
        "node_modules/@krate/core/dist/index.js",
        "export function defineConfig(c) { return c; }\nexport const name = 'core';\n",
    );
    write(
        d.path(),
        "node_modules/@krate/core/dist/config.js",
        "export const sub = 'config';\n",
    );
    write(
        d.path(),
        "node_modules/@krate/core/dist/extra.js",
        "export const extra = 'pattern';\n",
    );
    let v = run(
        d.path(),
        "import { defineConfig, name } from '@krate/core';\nimport { sub } from '@krate/core/config';\nimport { extra } from '@krate/core/extra';\nglobalThis.__krateEvalResult = defineConfig({ name, sub, extra });",
    );
    assert_eq!(
        v,
        json!({"name": "core", "sub": "config", "extra": "pattern"})
    );

    let p = krate_jseval::resolve_krate_package(d.path(), "@krate/core").unwrap();
    assert!(p.ends_with("dist/index.js"), "{}", p.display());
    let err = krate_jseval::resolve_krate_package(d.path(), "@krate/missing").unwrap_err();
    assert!(err.contains("npm install"), "{err}");
}

#[test]
fn config_object_function_and_async_forms() {
    let d = tempdir();
    write(
        d.path(),
        "a.config.ts",
        "export default { title: 'obj' };\n",
    );
    write(
        d.path(),
        "b.config.ts",
        "export default ({ command, mode, isDev }: { command: string; mode: string; isDev: boolean }) => ({ command, mode, isDev });\n",
    );
    write(
        d.path(),
        "c.config.ts",
        "export default async function () { await Promise.resolve(); return { title: 'async' }; }\n",
    );
    let env = HashMap::new();
    assert_eq!(
        eval_config(d.path(), "a.config.ts", env.clone()).unwrap(),
        json!({"title": "obj"})
    );
    assert_eq!(
        eval_config(d.path(), "b.config.ts", env.clone()).unwrap(),
        json!({"command": "build", "mode": "production", "isDev": false})
    );
    assert_eq!(
        eval_config(d.path(), "c.config.ts", env).unwrap(),
        json!({"title": "async"})
    );
}

#[test]
fn top_level_await_and_timers() {
    let d = tempdir();
    write(
        d.path(),
        "krate.config.ts",
        "const v = await new Promise<number>((r) => setTimeout(() => r(7), 5));\nawait Promise.resolve();\nexport default { v };\n",
    );
    assert_eq!(
        eval_config(d.path(), "krate.config.ts", HashMap::new()).unwrap(),
        json!({"v": 7})
    );
}

#[test]
fn thrown_error_keeps_text() {
    let d = tempdir();
    write(
        d.path(),
        "krate.config.ts",
        "throw new TypeError('the config is broken: missing site');\nexport default {};\n",
    );
    let err = eval_config(d.path(), "krate.config.ts", HashMap::new()).unwrap_err();
    let t = err
        .as_thrown()
        .unwrap_or_else(|| panic!("not thrown: {err:?}"));
    assert!(
        t.text
            .starts_with("TypeError: the config is broken: missing site"),
        "{}",
        t.text
    );

    write(
        d.path(),
        "v.config.ts",
        "export default { site: 1, validate() { throw new Error('site must be a string'); } };\n",
    );
    let err = eval_config(d.path(), "v.config.ts", HashMap::new()).unwrap_err();
    assert!(
        err.to_string().contains(&format!(
            "{}site must be a string",
            bootstrap::VALIDATE_PREFIX
        )),
        "{err}"
    );
}

#[test]
fn process_env() {
    let d = tempdir();
    write(
        d.path(),
        "krate.config.ts",
        "export default { url: process.env.SITE_URL ?? 'none', missing: process.env.NOPE ?? 'unset' };\n",
    );
    let env = HashMap::from([("SITE_URL".to_string(), "https://example.com".to_string())]);
    assert_eq!(
        eval_config(d.path(), "krate.config.ts", env).unwrap(),
        json!({"url": "https://example.com", "missing": "unset"})
    );
}

#[test]
fn node_path_url_fs_os() {
    let d = tempdir();
    write(d.path(), "data/info.txt", "hello");
    write(
        d.path(),
        "krate.config.ts",
        r#"import path, { join, dirname } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import fs from 'fs';
import * as os from 'node:os';
const here = dirname(fileURLToPath(import.meta.url));
export default {
  joined: join('a', 'b', '..', 'c'),
  rel: path.relative('/a/b', '/a/c/d'),
  same: here === __dirname,
  text: fs.readFileSync(path.join(here, 'data/info.txt'), 'utf8'),
  exists: fs.existsSync('data/info.txt'),
  list: fs.readdirSync('data'),
  cwd: process.cwd() === here,
  href: pathToFileURL('/x y/z').href,
  eol: os.EOL,
  platform: typeof process.platform,
};
"#,
    );
    let v = eval_config(
        &krate_diag::paths::canonicalize(d.path()).unwrap(),
        "krate.config.ts",
        HashMap::new(),
    )
    .unwrap();
    assert_eq!(
        v,
        json!({
            "joined": "a/c", "rel": "../c/d", "same": true, "text": "hello", "exists": true,
            "list": ["info.txt"], "cwd": true, "href": "file:///x%20y/z", "eol": if cfg!(windows) { "\r\n" } else { "\n" },
            "platform": "string",
        })
    );
}

#[test]
fn unsupported_node_builtin_message() {
    let d = tempdir();
    write(
        d.path(),
        "krate.config.ts",
        "import { execSync } from 'node:child_process';\nexport default { v: String(execSync) };\n",
    );
    let err = eval_config(d.path(), "krate.config.ts", HashMap::new()).unwrap_err();
    let t = err
        .as_thrown()
        .unwrap_or_else(|| panic!("not thrown: {err:?}"));
    assert!(
        t.text.contains(
            "imports node:child_process, which the embedded config runtime does not provide"
        ),
        "{}",
        t.text
    );
}

#[test]
fn web_globals() {
    let d = tempdir();
    let v = run(
        d.path(),
        r#"const u = new URL('/docs/x?a=1#h', 'https://example.com/base/');
u.searchParams.append('b', 'two words');
const bytes = new TextEncoder().encode('hé');
const clone = structuredClone({ d: new Date(0), m: new Map([[1, 2]]) });
let micro = 0;
queueMicrotask(() => { micro = 1; });
await null;
globalThis.__krateEvalResult = {
  href: u.href, host: u.host, path: u.pathname, q: u.searchParams.get('a'),
  bytes: Array.from(bytes), text: new TextDecoder().decode(bytes),
  b64: btoa('hi'), raw: atob('aGk='), cloned: clone.m.get(1), micro,
  timer: typeof setTimeout === 'function' && typeof clearTimeout === 'function',
};"#,
    );
    assert_eq!(
        v,
        json!({
            "href": "https://example.com/docs/x?a=1&b=two+words#h", "host": "example.com",
            "path": "/docs/x", "q": "1", "bytes": [104, 195, 169], "text": "hé",
            "b64": "aGk=", "raw": "hi", "cloned": 2, "micro": 1, "timer": true,
        })
    );
}

#[test]
fn commonjs_dependencies() {
    let d = tempdir();
    write(
        d.path(),
        "util.cjs",
        "exports.double = (n) => n * 2;\nexports.name = 'util';\n",
    );
    write(
        d.path(),
        "node_modules/cjs-pkg/package.json",
        r#"{"name":"cjs-pkg","main":"lib/index.js"}"#,
    );
    write(
        d.path(),
        "node_modules/cjs-pkg/lib/index.js",
        "const helper = require('./helper');\nconst path = require('path');\nmodule.exports = { triple: (n) => helper.times(n, 3), base: path.basename('/a/b.txt'), json: require('../data.json').v };\n",
    );
    write(
        d.path(),
        "node_modules/cjs-pkg/lib/helper.js",
        "module.exports.times = function (a, b) { return a * b; };\n",
    );
    write(d.path(), "node_modules/cjs-pkg/data.json", r#"{"v": 5}"#);
    write(
        d.path(),
        "transpiled.js",
        "\"use strict\";\nObject.defineProperty(exports, \"__esModule\", { value: true });\nexports.default = { from: 'ts' };\nexports.extra = 1;\n",
    );
    write(
        d.path(),
        "krate.config.ts",
        "import util, { double } from './util.cjs';\nimport pkg from 'cjs-pkg';\nimport { triple } from 'cjs-pkg';\nimport t, { extra } from './transpiled';\nexport default { d: double(2), n: util.name, t: triple(2), base: pkg.base, json: pkg.json, t2: t, extra };\n",
    );
    assert_eq!(
        eval_config(d.path(), "krate.config.ts", HashMap::new()).unwrap(),
        json!({"d": 4, "n": "util", "t": 6, "base": "b.txt", "json": 5, "t2": {"from": "ts"}, "extra": 1})
    );
}

#[test]
fn commonjs_config_and_mixed_module_exports() {
    let d = tempdir();
    write(d.path(), "helper.ts", "export const port = 3000;\n");
    write(
        d.path(),
        "krate.config.cjs",
        "const { port } = require('./helper');\nmodule.exports = { port, kind: 'cjs' };\n",
    );
    assert_eq!(
        eval_config(d.path(), "krate.config.cjs", HashMap::new()).unwrap(),
        json!({"port": 3000, "kind": "cjs"})
    );
    write(
        d.path(),
        "krate.config.ts",
        "import { port } from './helper';\nconst cfg = { port, kind: 'mixed' };\nmodule.exports = cfg;\n",
    );
    assert_eq!(
        eval_config(d.path(), "krate.config.ts", HashMap::new()).unwrap(),
        json!({"port": 3000, "kind": "mixed"})
    );
}

#[test]
fn json_import() {
    let d = tempdir();
    write(
        d.path(),
        "pkg.json",
        r#"{"name":"site","version":"1.2.3","default-x":1}"#,
    );
    let v = run(
        d.path(),
        "import pkg from './pkg.json';\nimport { version } from './pkg.json';\nglobalThis.__krateEvalResult = { n: pkg.name, version, x: pkg['default-x'] };",
    );
    assert_eq!(v, json!({"n": "site", "version": "1.2.3", "x": 1}));
}

#[test]
fn virtual_files() {
    let d = tempdir();
    write(d.path(), "real.ts", "export const real = 'disk';\n");
    let virt = d.path().join("krate.config.ts");
    let mut o = opts(
        d.path(),
        &bootstrap::config_eval_bootstrap(&virt.to_string_lossy(), "build", "production"),
    );
    o.node_shims = true;
    o.virtual_files.insert(
        virt.clone(),
        "import { real } from './real';\nimport { more } from './more';\nexport default { real, more };\n".into(),
    );
    o.virtual_files.insert(
        d.path().join("more.ts"),
        "export const more = 'virtual';\n".into(),
    );
    assert_eq!(
        eval(&o).unwrap(),
        json!({"real": "disk", "more": "virtual"})
    );
}

#[test]
fn resolve_import_hook() {
    let d = tempdir();
    let target = write(
        d.path(),
        "impl/content.ts",
        "export const posts = ['a', 'b'];\n",
    );
    let seen = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let seen2 = seen.clone();
    let mut o = opts(
        d.path(),
        "import { posts } from 'krate/content';\nglobalThis.__krateEvalResult = posts;",
    );
    o.resolve_import = Some(Arc::new(move |importer: &Path, spec: &str| {
        seen2
            .lock()
            .unwrap()
            .push(format!("{}|{spec}", importer.display()));
        (spec == "krate/content").then(|| target.clone())
    }));
    assert_eq!(eval(&o).unwrap(), json!(["a", "b"]));
    assert!(
        seen.lock()
            .unwrap()
            .iter()
            .any(|s| s.ends_with("__krate_entry.ts|krate/content"))
    );
}

#[test]
fn syntax_error_reports_file_and_line() {
    let d = tempdir();
    let bad = write(
        d.path(),
        "bad.ts",
        "export const a = 1;\nexport const b = {;\n",
    );
    write(
        d.path(),
        "krate.config.ts",
        "import { a } from './bad';\nexport default { a };\n",
    );
    let err = eval_config(d.path(), "krate.config.ts", HashMap::new()).unwrap_err();
    let msgs = err.module_messages();
    assert!(!msgs.is_empty(), "{err:?}");
    assert_eq!(msgs[0].file.as_deref(), Some(bad.as_path()));
    assert_eq!(msgs[0].line, 2);
    assert_eq!(msgs[0].line_text, "export const b = {;");
    assert!(err.to_string().starts_with("bundling entry:\n"), "{err}");
}

#[test]
fn missing_module_is_a_module_error() {
    let d = tempdir();
    write(
        d.path(),
        "krate.config.ts",
        "import x from 'not-installed-pkg';\nexport default { x };\n",
    );
    let err = eval_config(d.path(), "krate.config.ts", HashMap::new()).unwrap_err();
    assert!(
        err.module_messages()
            .iter()
            .any(|m| m.text.contains("Could not resolve \"not-installed-pkg\"")),
        "{err:?}"
    );
}

#[test]
fn memory_limit() {
    let d = tempdir();
    let mut o = opts(
        d.path(),
        "const parts = []; for (let i = 0; i < 1e7; i++) parts.push('x'.repeat(1024) + i);\nglobalThis.__krateEvalResult = parts.length;",
    );
    o.memory_limit = Some(16 << 20);
    let err = eval(&o).unwrap_err();
    assert!(matches!(err, EvalError::OutOfMemory { .. }), "{err:?}");
    assert!(err.to_string().contains("KRATE_JS_MEMORY_MB"), "{err}");
}

#[test]
fn timeout() {
    let d = tempdir();
    let mut o = opts(d.path(), "for (;;) {}");
    o.timeout = Some(std::time::Duration::from_millis(200));
    let err = eval(&o).unwrap_err();
    assert!(matches!(err, EvalError::Timeout { .. }), "{err:?}");
}

#[test]
fn no_result() {
    let d = tempdir();
    let err = eval(&opts(d.path(), "const a = 1;")).unwrap_err();
    assert!(matches!(err, EvalError::NoResult), "{err:?}");
}

#[test]
fn uncaught_exception_is_a_runtime_error() {
    let d = tempdir();
    let err = eval(&opts(d.path(), "throw new RangeError('boom');")).unwrap_err();
    match err {
        EvalError::Runtime { message } => {
            assert!(message.starts_with("RangeError: boom"), "{message}")
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn jsx_automatic_runtime() {
    let d = tempdir();
    write(
        d.path(),
        "node_modules/@krate/runtime/package.json",
        r#"{"name":"@krate/runtime","exports":{"./server/jsx-runtime":"./jsx.js"}}"#,
    );
    write(
        d.path(),
        "node_modules/@krate/runtime/jsx.js",
        "export function jsx(t, p) { return { t, p }; }\nexport const jsxs = jsx;\nexport const Fragment = 'frag';\n",
    );
    write(
        d.path(),
        "page.tsx",
        "export const meta = { el: <div id=\"x\">hi</div> };\n",
    );
    let mut o = opts(
        d.path(),
        "import { meta } from './page';\nglobalThis.__krateEvalResult = meta;",
    );
    o.jsx_import_source = Some("@krate/runtime/server".into());
    assert_eq!(
        eval(&o).unwrap(),
        json!({"el": {"t": "div", "p": {"id": "x", "children": "hi"}}})
    );
}

#[test]
fn require_in_esm_and_tsconfig_paths() {
    let d = tempdir();
    write(
        d.path(),
        "tsconfig.json",
        r#"{"compilerOptions":{"baseUrl":".","paths":{"@/*":["src/*"]}}}"#,
    );
    write(
        d.path(),
        "src/lib/site.ts",
        "export const site = 'aliased';\n",
    );
    write(d.path(), "esm.ts", "export const fromEsm = 'esm';\n");
    write(
        d.path(),
        "data.cjs",
        "module.exports = { fromCjs: 'cjs' };\n",
    );
    write(
        d.path(),
        "krate.config.ts",
        "import { site } from '@/lib/site';\nconst { fromCjs } = require('./data.cjs');\nconst { fromEsm } = require('./esm');\nexport default { site, fromCjs, fromEsm };\n",
    );
    assert_eq!(
        eval_config(d.path(), "krate.config.ts", HashMap::new()).unwrap(),
        json!({"site": "aliased", "fromCjs": "cjs", "fromEsm": "esm"})
    );
}

#[test]
fn asset_imports_load_empty() {
    let d = tempdir();
    write(d.path(), "styles.css", "body { color: red }");
    let v = run(
        d.path(),
        "import css from './styles.css';\nglobalThis.__krateEvalResult = { t: typeof css };",
    );
    assert_eq!(v, json!({"t": "object"}));
}

// Every unresolved import is reported, ordered as Go's esbuild bundling
// orders them: files breadth-first from the entry, each by position.
#[test]
fn reports_every_unresolved_import_in_go_order() {
    let d = tempdir();
    write(
        d.path(),
        "krate.config.ts",
        "import { a } from './sub/a';\nimport m1 from 'missing-one';\nimport { b } from './sub/b';\nimport m2 from 'missing-two';\nexport default { a, b, m1, m2 };\n",
    );
    write(
        d.path(),
        "sub/a.ts",
        "import x from 'missing-a1';\nimport y from './nope';\nexport const a = [x, y];\n",
    );
    write(
        d.path(),
        "sub/b.ts",
        "import z from 'missing-b1';\nexport const b = z;\n",
    );
    let err = eval_config(d.path(), "krate.config.ts", HashMap::new()).unwrap_err();
    let got: Vec<String> = err
        .module_messages()
        .iter()
        .map(|m| {
            let file = m.file.as_ref().unwrap().strip_prefix(d.path()).unwrap();
            let file = file.to_string_lossy().replace('\\', "/");
            format!("{file}:{}:{}: {}", m.line, m.col - 1, m.text)
        })
        .collect();
    assert_eq!(
        got,
        [
            "krate.config.ts:2:15: Could not resolve \"missing-one\"",
            "krate.config.ts:4:15: Could not resolve \"missing-two\"",
            "sub/a.ts:1:14: Could not resolve \"missing-a1\"",
            "sub/a.ts:2:14: Could not resolve \"./nope\"",
            "sub/b.ts:1:14: Could not resolve \"missing-b1\"",
        ]
    );

    // A failed optional dynamic import that the config catches still
    // evaluates, as in Go.
    write(
        d.path(),
        "dyn.config.ts",
        "export default { v: await import('dyn-missing').catch(() => 1) };\n",
    );
    assert_eq!(
        eval_config(d.path(), "dyn.config.ts", HashMap::new()).unwrap(),
        json!({"v": 1})
    );
}

#[test]
fn checked_timer_clock_and_timeout() {
    let d = tempdir();
    let src =
        "Date.now=()=>NaN; await new Promise(r=>setTimeout(r,1)); globalThis.__krateEvalResult=42";
    assert_eq!(run(d.path(), src), json!(42));
    for n in ["NaN", "Infinity", "1e300"] {
        let src = format!("globalThis.__krate_timers_next=()=>{n}; {src}");
        assert!(
            eval(&opts(d.path(), &src))
                .unwrap_err()
                .to_string()
                .contains("invalid JavaScript timer delay")
        );
    }
    let mut o = opts(d.path(), src);
    o.source = "await new Promise(r=>setTimeout(r,60000))".into();
    o.timeout = Some(std::time::Duration::from_millis(50));
    assert!(matches!(eval(&o), Err(EvalError::Timeout { .. })));
    o.timeout = Some(std::time::Duration::MAX);
    assert!(eval(&o).is_err());
}

#[test]
fn trusted_file_reads_are_bounded() {
    let d = tempdir();
    let root = d.path().join("app");
    write(d.path(), "shared", "ok");
    std::fs::File::create(d.path().join("large"))
        .unwrap()
        .set_len(64 * 1024 * 1024 + 1)
        .unwrap();
    for (p, msg) in [
        ("../shared", ""),
        ("..", "regular file"),
        ("../large", "64 MiB"),
    ] {
        write(
            &root,
            "config.ts",
            &format!(
                "import fs from 'node:fs'; export default {{value:fs.readFileSync('{p}','utf8')}}"
            ),
        );
        let r = eval_config(&root, "config.ts", HashMap::new());
        if msg.is_empty() {
            assert_eq!(r.unwrap()["value"], "ok");
        } else {
            assert!(r.unwrap_err().to_string().contains(msg));
        }
    }
}
