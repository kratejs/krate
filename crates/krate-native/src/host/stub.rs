//! The generated texts around host code: what the UI gets in place of a host
//! module, what registers the functions in the host, and the types of both.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use super::Registration;
use super::exports::{Export, Kind};

/// The module that every stub gets its functions from. It installs the client
/// with the signals of Krate, so that a page that reads a host signal follows
/// it. Stubs call it when they are used and never while they load.
const CLIENT: &str = "// generated: the client of host code
import { createClient, getClient, setClient } from \"@krate/app\";
import { createSignal } from \"@krate/runtime\";
let ready = false;
function client() {
  if (!ready) {
    ready = true;
    setClient(createClient({ createSignal }));
  }
  return getClient();
}
export const call = (fn, args, options) => client().call(fn, args, options);
export const stream = (fn, args, options) => client().stream(fn, args, options);
export const signal = (name) => client().signal(name);
";

/// The module of the client, with the values of build functions.
pub fn client(baked: &super::bake::Table) -> String {
    format!("{CLIENT}{}", baked.module())
}

fn quote(text: &str) -> String {
    serde_json::Value::from(text).to_string()
}

/// The names a stub needs of `@krate/app`.
#[derive(Default)]
pub struct Needs {
    pub call: bool,
    pub stream: bool,
    pub signal: bool,
    pub baked: bool,
}

impl Needs {
    /// The function that stands for a host function in the UI.
    pub fn function(&mut self, id: &str, kind: Kind, baked: bool) -> String {
        let id = quote(id);
        let by = if baked {
            self.baked = true;
            "__krateBaked"
        } else if kind == Kind::Stream {
            self.stream = true;
            "__krateStream"
        } else {
            self.call = true;
            "__krateCall"
        };
        format!("(...a) => {by}({id}, a)")
    }

    /// `client` is the specifier of that module.
    pub fn import(&self, client: &str) -> String {
        let all = [
            (self.call, "call as __krateCall"),
            (self.signal, "signal as __krateSignal"),
            (self.stream, "stream as __krateStream"),
            (self.baked, "baked as __krateBaked"),
        ];
        let names: Vec<&str> = all.iter().filter(|(on, _)| *on).map(|(_, n)| *n).collect();
        if names.is_empty() {
            return String::new();
        }
        format!(
            "import {{ {} }} from {};\n",
            names.join(", "),
            quote(client)
        )
    }
}

/// A signal connects when it is first read, after the page has installed its
/// reactive client, and never while the module loads.
const LAZY_SIGNAL: &str = "const __krateSig = (name) => {
  let s;
  const get = () => (s ??= __krateSignal(name));
  const f = () => get()();
  f.subscribe = (fn) => get().subscribe(fn);
  return f;
};
";

/// The module the UI gets in place of a host module. The functions of `baked`
/// read values that the build has made.
pub fn module(id: &str, exports: &[Export], baked: &BTreeSet<String>, client: &str) -> String {
    let mut needs = Needs::default();
    let mut body = String::new();
    for e in exports.iter().filter(|e| e.kind != Kind::Value) {
        let full = format!("{id}.{}", e.name);
        let value = if e.kind == Kind::Signal && !baked.contains(&e.name) {
            needs.signal = true;
            format!("__krateSig({})", quote(&full))
        } else {
            needs.function(&full, e.kind, baked.contains(&e.name))
        };
        let _ = if e.name == "default" {
            writeln!(
                body,
                "const __default = {value};\nexport default __default;"
            )
        } else {
            writeln!(body, "export const {} = {value};", e.name)
        };
    }
    let lazy = if needs.signal { LAZY_SIGNAL } else { "" };
    format!(
        "// generated: host stub for {id}\n{}{lazy}{body}",
        needs.import(client)
    )
}

/// The module that registers host functions. A `child` runs in a process of its
/// own and starts to serve them at the end.
pub fn entry(all: &[Registration], child: bool) -> String {
    let mut out = String::from("// generated host entry\n");
    if child {
        out.push_str("import { start as __krateStart } from \"krate-hostchild:runtime\";\n");
    }
    let mut froms: Vec<&str> = Vec::new();
    for r in all {
        if !froms.contains(&&*r.from) {
            froms.push(&r.from);
        }
    }
    for from in froms {
        let own = all.iter().enumerate().filter(|(_, r)| r.from == from);
        let names: Vec<String> = own.map(|(n, r)| format!("{} as __e{n}", r.local)).collect();
        let _ = writeln!(
            out,
            "import {{ {} }} from {};",
            names.join(", "),
            quote(from)
        );
    }
    out.push_str(
        r#"const __h = globalThis.__krateHost;
function __auto(id, v) {
  if (typeof v === "function") {
    const c = v.constructor && v.constructor.name;
    __h.register(id, v, c === "AsyncGeneratorFunction" || c === "GeneratorFunction" ? "stream" : "func");
  } else if (typeof v === "object" && v && v.__krateHostSignal === true) {
    __h.registerSignal(id, v);
  }
}
"#,
    );
    for (n, r) in all.iter().enumerate() {
        let id = quote(&r.id);
        let _ = match r.kind {
            Kind::Func | Kind::Stream => {
                writeln!(
                    out,
                    "__h.register({id}, __e{n}, {});",
                    quote(r.kind.as_str())
                )
            }
            Kind::Signal => writeln!(out, "__h.registerSignal({id}, __e{n});"),
            Kind::Auto | Kind::Value => writeln!(out, "__auto({id}, __e{n});"),
        };
    }
    if child {
        out.push_str("__krateStart();\n");
    }
    out
}

/// The entry of a worker: the module takes its messages with `onMessage` of
/// `@krate/app/worker-host` before the server starts.
pub fn worker(module: &str) -> String {
    format!(
        "// generated worker entry\nimport {{ start as __krateStart }} from \"krate-hostchild:runtime\";\nimport {};\n__krateStart();\n",
        quote(module)
    )
}

const ITEM: &str = "type __Item<R> = R extends AsyncIterable<infer T> ? T : R extends Iterable<infer T> ? T : unknown;\n";
const REMOTE: &str = "type __Remote<F> = F extends (...a: infer A) => infer R
  ? R extends AsyncIterable<infer T> ? (...a: A) => AsyncIterable<T> : (...a: A) => Promise<Awaited<R>>
  : F extends import(\"@krate/app\").HostSignal<infer T> ? import(\"@krate/app\").ReadonlyHostSignal<T, T | undefined> : never;
";

/// The declarations of a stub: calls are async. `module` is the specifier of
/// the host module as the file sees it.
pub fn types(module: &str, exports: &[Export], baked: &BTreeSet<String>) -> String {
    let of = format!("typeof import({})", quote(module));
    let (mut item, mut remote) = (false, false);
    let mut body = String::new();
    for e in exports.iter().filter(|e| e.kind != Kind::Value) {
        let f = format!("{of}[{}]", quote(&e.name));
        let t = match e.kind {
            _ if baked.contains(&e.name) => {
                format!("(...a: Parameters<{f}>) => Awaited<ReturnType<{f}>>")
            }
            Kind::Func => format!("(...a: Parameters<{f}>) => Promise<Awaited<ReturnType<{f}>>>"),
            Kind::Stream => {
                item = true;
                format!("(...a: Parameters<{f}>) => AsyncIterable<__Item<ReturnType<{f}>>>")
            }
            Kind::Signal => format!(
                "{f} extends import(\"@krate/app\").HostSignal<infer T> ? import(\"@krate/app\").ReadonlyHostSignal<T, T | undefined> : never"
            ),
            Kind::Auto | Kind::Value => {
                remote = true;
                format!("__Remote<{f}>")
            }
        };
        let _ = if e.name == "default" {
            writeln!(
                body,
                "declare const __default: {t};\nexport default __default;"
            )
        } else {
            writeln!(body, "export declare const {}: {t};", e.name)
        };
    }
    let mut out = String::from("// generated: types of the host stub; calls are async\n");
    if item || remote {
        out.push_str(ITEM);
    }
    if remote {
        out.push_str(REMOTE);
    }
    out + &body
}
