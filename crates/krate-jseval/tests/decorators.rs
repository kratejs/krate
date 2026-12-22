// Decorators: TypeScript legacy decorators from tsconfig, Krate tier
// decorators, and standard decorators (rejected as in Go). Expected values
// were checked against Go's krate config (esbuild + QuickJS).

#[path = "support/bootstrap.rs"]
mod bootstrap;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use krate_jseval::{EvalError, Options, eval};
use serde_json::{Value, json};

fn write(dir: &Path, rel: &str, body: &str) -> PathBuf {
    let p = dir.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, body).unwrap();
    p
}

fn eval_config(dir: &Path) -> Result<Value, EvalError> {
    eval(&Options {
        source: bootstrap::config_eval_bootstrap("./krate.config.ts", "build", "production"),
        resolve_dir: dir.to_path_buf(),
        sourcefile: Some("krate-config-bootstrap.ts".into()),
        env: HashMap::new(),
        await_jobs: true,
        node_shims: true,
        ..Options::default()
    })
}

fn config_value(dir: &Path) -> Value {
    eval_config(dir).unwrap_or_else(|e| panic!("eval failed: {e}"))
}

const LEGACY: &str = r#"{ "compilerOptions": { "experimentalDecorators": true } }"#;

const MEMBERS: &str = r#"
const log: string[] = [];
function cls(tag: string) { return (t: any) => { log.push(`class:${tag}:${t.name}`); t.tagged = tag; }; }
function meth(t: any, k: string, d: PropertyDescriptor) { log.push(`meth:${k}:${typeof d.value}`); const o = d.value; d.value = function (...a: any[]) { return "m" + o.apply(this, a); }; return d; }
function acc(t: any, k: string, d: PropertyDescriptor) { log.push(`acc:${k}:${typeof d.get}:${typeof d.set}`); }
function prop(t: any, k: string, d?: any) { log.push(`prop:${k}:${d === undefined}:${typeof t}`); }
function sprop(t: any, k: string) { log.push(`sprop:${k}:${t === Box}`); }
function param(t: any, k: string | undefined, i: number) { log.push(`param:${String(k)}:${i}`); }
function first(_t: any, k: string) { log.push(`first:${k}`); }
function second(_t: any, k: string) { log.push(`second:${k}`); }
@cls("outer") @cls("inner")
class Box {
  @prop width = 3;
  @prop height!: number;
  @sprop static count = 7;
  @first @second hello() { return "hi"; }
  @acc get size() { return 1; }
  set size(_v: number) {}
  constructor(@param a: number, @param b?: string) {}
  greet(@param who: string) { return who; }
  @meth static make() { return "made"; }
}
const b = new Box(1) as any;
export default { log, w: b.width, h: Object.prototype.hasOwnProperty.call(b, "height"), hello: b.hello(), make: (Box as any).make(), tagged: (Box as any).tagged };
"#;

fn members_expected() -> Value {
    json!({
        "log": [
            "prop:width:true:object", "prop:height:true:object", "second:hello", "first:hello",
            "acc:size:function:function", "param:greet:0", "sprop:count:true", "meth:make:function",
            "param:undefined:1", "param:undefined:0", "class:inner:Box", "class:outer:Box"
        ],
        "w": 3, "h": true, "hello": "hi", "make": "mmade", "tagged": "outer"
    })
}

#[test]
fn legacy_class_method_accessor_property_and_parameter_decorators() {
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "tsconfig.json", LEGACY);
    write(d.path(), "krate.config.ts", MEMBERS);
    assert_eq!(config_value(d.path()), members_expected());
}

#[test]
fn emit_decorator_metadata_is_ignored_like_esbuild() {
    // esbuild has no emitDecoratorMetadata: Reflect.metadata is never
    // called, even when it exists.
    let d = tempfile::tempdir().unwrap();
    write(
        d.path(),
        "tsconfig.json",
        r#"{ "compilerOptions": { "experimentalDecorators": true, "emitDecoratorMetadata": true } }"#,
    );
    write(d.path(), "krate.config.ts", MEMBERS);
    assert_eq!(config_value(d.path()), members_expected());

    let d = tempfile::tempdir().unwrap();
    write(
        d.path(),
        "tsconfig.json",
        r#"{ "compilerOptions": { "experimentalDecorators": true, "emitDecoratorMetadata": true } }"#,
    );
    write(
        d.path(),
        "krate.config.ts",
        r#"const store: string[] = [];
(Reflect as any).metadata = (k: string) => () => { store.push(k); };
function dec(_t: any, _k?: any, _d?: any) {}
@dec class Svc { @dec name: string = "x"; @dec run(a: number): boolean { return true; } }
export default { store, n: new Svc().name, reflectDecorate: typeof (Reflect as any).decorate };
"#,
    );
    assert_eq!(
        config_value(d.path()),
        json!({"store": [], "n": "x", "reflectDecorate": "undefined"})
    );
}

const FIELDS: &str = r#"
const seen: string[] = [];
function prop(t: any, k: string) { seen.push(k); }
class Base { set a(v: number) { seen.push("setter:" + v); } }
class Plain extends Base { a = 1; b!: number; static s = 2; declare c: number; @prop d?: string; @prop e = "x"; }
export default { keys: Object.keys(new Plain()), s: (Plain as any).s, seen };
"#;

#[test]
fn class_fields_follow_use_define_for_class_fields() {
    // Define semantics by default: `b!` and `d?` stay as fields.
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "tsconfig.json", LEGACY);
    write(d.path(), "krate.config.ts", FIELDS);
    assert_eq!(
        config_value(d.path()),
        json!({"keys": ["a", "b", "d", "e"], "s": 2, "seen": ["d", "e"]})
    );
    // useDefineForClassFields: false, or a target below ES2022, assigns.
    for ts in [
        r#"{ "compilerOptions": { "experimentalDecorators": true, "useDefineForClassFields": false } }"#,
        r#"{ "compilerOptions": { "experimentalDecorators": true, "target": "ES2020" } }"#,
    ] {
        let d = tempfile::tempdir().unwrap();
        write(d.path(), "tsconfig.json", ts);
        write(d.path(), "krate.config.ts", FIELDS);
        assert_eq!(
            config_value(d.path()),
            json!({"keys": ["e"], "s": 2, "seen": ["d", "e", "setter:1"]}),
            "{ts}"
        );
    }
}

const SEAL: &str = "function seal(t: any) { t.sealedName = t.name; }\n@seal export class Site {}\n";
const IMPORT_SEAL: &str =
    "import { Site } from './lib/helper';\nexport default { name: (Site as any).sealedName };\n";

#[test]
fn tsconfig_extends_provides_experimental_decorators() {
    let d = tempfile::tempdir().unwrap();
    write(
        d.path(),
        "tsconfig.json",
        r#"{
  // JSONC with comments and trailing commas
  "extends": "./configs/base.json",
  "compilerOptions": { "strict": true, },
}"#,
    );
    write(
        d.path(),
        "configs/base.json",
        r#"{ "extends": "@scope/tsbase/tsconfig.json" }"#,
    );
    write(
        d.path(),
        "node_modules/@scope/tsbase/package.json",
        r#"{ "name": "@scope/tsbase" }"#,
    );
    write(d.path(), "node_modules/@scope/tsbase/tsconfig.json", LEGACY);
    write(d.path(), "lib/helper.ts", SEAL);
    write(d.path(), "krate.config.ts", IMPORT_SEAL);
    assert_eq!(config_value(d.path()), json!({"name": "Site"}));
}

#[test]
fn nearest_tsconfig_wins_and_node_modules_get_none() {
    // A nearer tsconfig without the option turns legacy decorators off.
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "tsconfig.json", LEGACY);
    write(
        d.path(),
        "lib/tsconfig.json",
        r#"{ "compilerOptions": {} }"#,
    );
    write(d.path(), "lib/helper.ts", SEAL);
    write(d.path(), "krate.config.ts", IMPORT_SEAL);
    let err = eval_config(d.path()).unwrap_err();
    assert_eq!(
        err.to_string(),
        "SyntaxError: unexpected token in expression: '@'"
    );

    // A package keeps no tsconfig, its own or the project's.
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "tsconfig.json", LEGACY);
    write(d.path(), "node_modules/decopkg/tsconfig.json", LEGACY);
    write(
        d.path(),
        "node_modules/decopkg/package.json",
        r#"{ "name": "decopkg", "main": "index.ts" }"#,
    );
    write(d.path(), "node_modules/decopkg/index.ts", SEAL);
    write(
        d.path(),
        "krate.config.ts",
        "import { Site } from 'decopkg';\nexport default { name: (Site as any).sealedName };\n",
    );
    assert!(matches!(
        eval_config(d.path()),
        Err(EvalError::Runtime { .. })
    ));

    // A .js file never takes TypeScript decorators.
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "tsconfig.json", LEGACY);
    write(
        d.path(),
        "lib/helper.js",
        "function seal(t) { t.sealedName = t.name; }\n@seal export class Site {}\n",
    );
    write(
        d.path(),
        "krate.config.ts",
        IMPORT_SEAL.replace("helper", "helper.js").as_str(),
    );
    assert!(eval_config(d.path()).is_err());
}

#[test]
fn entry_and_virtual_files_get_no_tsconfig() {
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "tsconfig.json", LEGACY);
    let entry =
        "function seal(t: any) { t.x = 1; }\n@seal class A {}\nglobalThis.__krateEvalResult = 1;\n";
    let err = eval(&Options {
        source: entry.into(),
        resolve_dir: d.path().to_path_buf(),
        ..Options::default()
    })
    .unwrap_err();
    assert!(err.to_string().starts_with("SyntaxError"), "{err}");

    let virt = d.path().join("virt.ts");
    let err = eval(&Options {
        source: format!(
            "import {{ Site }} from {:?};\nglobalThis.__krateEvalResult = (Site as any).sealedName;\n",
            virt.to_string_lossy()
        ),
        resolve_dir: d.path().to_path_buf(),
        virtual_files: HashMap::from([(virt, SEAL.to_string())]),
        ..Options::default()
    })
    .unwrap_err();
    assert!(err.to_string().starts_with("SyntaxError"), "{err}");
}

#[test]
fn broken_nested_tsconfig_is_a_module_error() {
    let d = tempfile::tempdir().unwrap();
    let ts = write(
        d.path(),
        "lib/tsconfig.json",
        "{ \"compilerOptions\": { \"experimentalDecorators\": true ",
    );
    write(d.path(), "lib/helper.ts", "export const v = 1;\n");
    write(
        d.path(),
        "krate.config.ts",
        "import { v } from './lib/helper';\nexport default { v };\n",
    );
    let err = eval_config(d.path()).unwrap_err();
    let ts = krate_diag::paths::canonicalize(ts).unwrap();
    assert!(
        err.module_messages()
            .iter()
            .any(|m| m.file.as_deref() == Some(ts.as_path())),
        "{err:?}"
    );
}

#[test]
fn standard_decorators_fail_like_go() {
    let d = tempfile::tempdir().unwrap();
    write(
        d.path(),
        "krate.config.ts",
        "function tag(value: any, ctx: ClassDecoratorContext) { (value as any).tagged = String(ctx.name); }\n@tag class Site {}\nexport default { name: (Site as any).tagged };\n",
    );
    let err = eval_config(d.path()).unwrap_err();
    assert!(matches!(err, EvalError::Runtime { .. }), "{err:?}");
    assert_eq!(
        err.to_string(),
        "SyntaxError: unexpected token in expression: '@'"
    );

    // An exported class fails on the `@` too, not on the export.
    write(
        d.path(),
        "lib/helper.ts",
        "function seal(v: any, _c: any) { return v; }\n@seal export class Site {}\nexport default @seal class Other {}\n",
    );
    write(d.path(), "krate.config.ts", IMPORT_SEAL);
    assert_eq!(
        eval_config(d.path()).unwrap_err().to_string(),
        "SyntaxError: unexpected token in expression: '@'"
    );

    // A member decorator is a property name QuickJS rejects.
    write(
        d.path(),
        "krate.config.ts",
        "function dec(v: any, _c: any) { return v; }\nclass Site { @dec run() { return 1; } }\nexport default { n: new Site().run() };\n",
    );
    assert_eq!(
        eval_config(d.path()).unwrap_err().to_string(),
        "SyntaxError: invalid property name"
    );
}

#[test]
fn tier_decorators_are_blanked() {
    let d = tempfile::tempdir().unwrap();
    write(
        d.path(),
        "parts.tsx",
        "@server\nexport function fn() { return \"fn\"; }\n@client\nexport const arrow = () => \"arrow\";\n@static\nexport class Box { v = \"class\"; }\n@host\nexport async function hostFn() { return \"host\"; }\n@build export const built = \"build\";\nexport const tpl = `\n@server\nnot a decorator`;\n",
    );
    write(
        d.path(),
        "def.ts",
        "@server\nexport default function () { return \"default\"; }\n",
    );
    write(
        d.path(),
        "crlf.ts",
        "\u{feff}@server\r\nexport function crlf() {\r\n  return \"crlf-bom\";\r\n}\r\n",
    );
    write(
        d.path(),
        "node_modules/tierpkg/package.json",
        r#"{ "name": "tierpkg", "main": "index.ts" }"#,
    );
    write(
        d.path(),
        "node_modules/tierpkg/index.ts",
        "@server\nexport function nm() { return \"nm\"; }\n",
    );
    write(
        d.path(),
        "krate.config.ts",
        "import { fn, arrow, Box, hostFn, built, tpl } from './parts';\nimport def from './def';\nimport { crlf } from './crlf';\nimport { nm } from 'tierpkg';\n@static\nconst h = await hostFn();\nexport default { parts: [fn(), arrow(), new Box().v, h, built, def(), crlf(), nm()], tpl };\n",
    );
    assert_eq!(
        config_value(d.path()),
        json!({
            "parts": ["fn", "arrow", "class", "host", "build", "default", "crlf-bom", "nm"],
            "tpl": "\n@server\nnot a decorator"
        })
    );
}

#[test]
fn blanking_keeps_error_positions() {
    let d = tempfile::tempdir().unwrap();
    write(
        d.path(),
        "helper.ts",
        "@server\nexport function ok() { return 1; }\n@client\nexport const bad = 1 +;\n",
    );
    write(
        d.path(),
        "krate.config.ts",
        "import { ok } from './helper';\nexport default { ok: ok() };\n",
    );
    // The file does not parse, so nothing is blanked and the first
    // decorator is the error, as in Go.
    let err = eval_config(d.path()).unwrap_err();
    let m = &err.module_messages()[0];
    assert_eq!((m.line, m.col), (1, 1), "{err:?}");

    // A decorator Go rejects (@static on an async function) stays put.
    write(
        d.path(),
        "helper.ts",
        "@server\nexport function ok() { return 1; }\n@static\nexport async function slow() {}\n",
    );
    let err = eval_config(d.path()).unwrap_err();
    let m = &err.module_messages()[0];
    assert_eq!(
        (m.line, m.col, m.line_text.as_str()),
        (3, 1, "@static"),
        "{err:?}"
    );
}
