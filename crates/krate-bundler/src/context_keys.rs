//! Keyed `createContext` call sites of island code, as Go's
//! `keyContextCalls` (islandcontext.go): each call becomes
//! `__krateKeyCtx(site, n, createContext)(...)`,
//! with `site` a hash of the module's root-relative path and `n` the
//! call's index. The Preact and the real React copy of a module key their
//! contexts alike, which is how a context crosses from a Preact provider
//! to a React island in its server children (see `js/context-keys.js`).

use std::path::Path;

/// The registry the island runtimes read (`js/context-keys.js`).
pub const SPECIFIER: &str = "krate:context-keys";
pub const SOURCE: &str = include_str!("js/context-keys.js");

/// The helper a keyed module calls, appended to it (a hoisted function,
/// so no line moves and no import order matters): it tags each context
/// with its site and lists it on the global object, where
/// `js/context-keys.js` finds it.
const HELPER: &str = "\nfunction __krateKeyCtx(s, n, c) { return function () { var x = c.apply(this, arguments); if (x && (typeof x === \"object\" || typeof x === \"function\")) { try { Object.defineProperty(x, \"__krateSite\", { value: s + \":\" + n, configurable: true }); } catch (e) {} var l = globalThis.__krateContexts || (globalThis.__krateContexts = []); if (l.length < 8192) l.push(x); } return x; }; }\n";

/// The keyed form of a script module, when it has calls to key.
pub fn key_module(root: &Path, path: &str, source: &str) -> Option<String> {
    if !source.contains("createContext") || skip(path) {
        return None;
    }
    let script = [".js", ".mjs", ".cjs", ".jsx", ".ts", ".tsx", ".mts", ".cts"];
    if !script.iter().any(|e| path.ends_with(e)) || path.ends_with(".d.ts") {
        return None;
    }
    let mut out = key_context_calls(&site(root, path), source)?;
    out.push_str(HELPER);
    Some(out)
}

/// The renderers' own sources stay as they are.
fn skip(path: &str) -> bool {
    let p = path.replace('\\', "/");
    [
        "/node_modules/react/",
        "/node_modules/react-dom/",
        "/node_modules/preact/",
        "/node_modules/scheduler/",
        "/node_modules/react-reconciler/",
        "/@krate/runtime/",
        "/packages/runtime/",
    ]
    .iter()
    .any(|pkg| p.contains(pkg))
}

fn site(root: &Path, path: &str) -> String {
    krate_renderer::client::context_site(root, path)
}

fn is_ident(c: u8) -> bool {
    c == b'_' || c == b'$' || c.is_ascii_alphanumeric() || c >= 0x80
}

/// Steps through code outside strings, templates and comments.
struct Scanner<'s> {
    src: &'s [u8],
    pos: usize,
}

impl Scanner<'_> {
    fn next(&mut self) -> bool {
        let src = self.src;
        while self.pos < src.len() {
            let c = src[self.pos];
            if c == b'/' && src.get(self.pos + 1) == Some(&b'/') {
                match src[self.pos..].iter().position(|&b| b == b'\n') {
                    Some(nl) => self.pos += nl + 1,
                    None => {
                        self.pos = src.len();
                        return false;
                    }
                }
            } else if c == b'/' && src.get(self.pos + 1) == Some(&b'*') {
                match find(&src[self.pos + 2..], b"*/") {
                    Some(end) => self.pos += end + 4,
                    None => {
                        self.pos = src.len();
                        return false;
                    }
                }
            } else if matches!(c, b'"' | b'\'' | b'`') {
                self.pos = skip_quoted(src, self.pos);
            } else {
                return true;
            }
        }
        false
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn skip_quoted(src: &[u8], i: usize) -> usize {
    let q = src[i];
    let mut k = i + 1;
    while k < src.len() {
        match src[k] {
            b'\\' => k += 1,
            c if c == q => return k + 1,
            b'\n' if q != b'`' => return k + 1,
            _ => {}
        }
        k += 1;
    }
    src.len()
}

fn skip_space(src: &[u8], mut i: usize) -> usize {
    while i < src.len() && matches!(src[i], b' ' | b'\t' | b'\n' | b'\r') {
        i += 1;
    }
    i
}

fn skip_space_back(src: &[u8], mut i: usize) -> usize {
    while i > 0 && matches!(src[i - 1], b' ' | b'\t' | b'\n' | b'\r') {
        i -= 1;
    }
    i
}

/// Where the callee ending in the identifier at `i` begins (the start of
/// a member chain); None for a declaration (`function createContext`).
fn callee_start(src: &[u8], i: usize) -> Option<usize> {
    let mut j = i;
    loop {
        let mut k = skip_space_back(src, j);
        if k > 0 && src[k - 1] == b'.' {
            k -= 1;
            if k > 0 && src[k - 1] == b'?' {
                k -= 1;
            }
            k = skip_space_back(src, k);
            let mut s = k;
            while s > 0 && is_ident(src[s - 1]) {
                s -= 1;
            }
            if s == k {
                return None;
            }
            j = s;
            continue;
        }
        if j == i {
            let mut word = k;
            while word > 0 && is_ident(src[word - 1]) {
                word -= 1;
            }
            if matches!(
                &src[word..k],
                b"function"
                    | b"get"
                    | b"set"
                    | b"static"
                    | b"async"
                    | b"class"
                    | b"new"
                    | b"interface"
                    | b"type"
                    | b"declare"
            ) {
                return None;
            }
        }
        return Some(j);
    }
}

/// The index after the `<...>` type arguments at `i`.
fn skip_type_args(src: &[u8], i: usize) -> Option<usize> {
    let (mut angle, mut nest) = (0i32, 0i32);
    let mut s = Scanner { src, pos: i };
    while s.next() && s.pos < i + 4096 {
        let k = s.pos;
        s.pos += 1;
        match src[k] {
            b'{' | b'(' | b'[' => nest += 1,
            b'}' | b')' | b']' => {
                nest -= 1;
                if nest < 0 {
                    return None;
                }
            }
            b';' if nest == 0 => return None,
            b'<' if nest == 0 => angle += 1,
            b'>' => {
                if nest > 0 || src[k - 1] == b'=' {
                    continue;
                }
                angle -= 1;
                if angle == 0 {
                    return Some(k + 1);
                }
            }
            _ => {}
        }
    }
    None
}

fn match_paren(src: &[u8], open: usize) -> Option<usize> {
    let mut s = Scanner { src, pos: open };
    let mut depth = 0;
    while s.next() {
        match src[s.pos] {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(s.pos);
                }
            }
            _ => {}
        }
        s.pos += 1;
    }
    None
}

/// Keys each `createContext(...)` call (also as a member, with type
/// arguments, and through a renamed import at the module's top level).
/// Strings, comments and declarations are left alone; the inserted text
/// has no quotes and balanced parentheses.
pub fn key_context_calls(site: &str, source: &str) -> Option<String> {
    const NAME: &str = "createContext";
    let src = source.as_bytes();
    let mut aliases: Vec<&str> = Vec::new();
    let mut rest = source;
    while let Some(at) = rest.find("createContext") {
        let after = &rest[at + NAME.len()..];
        let t = after.trim_start();
        if let Some(t) = t.strip_prefix("as")
            && t.starts_with(char::is_whitespace)
        {
            let t = t.trim_start();
            let end = t
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '$'))
                .unwrap_or(t.len());
            if end > 0 && &t[..end] != NAME {
                aliases.push(&t[..end]);
            }
        }
        rest = after;
    }
    let ident_at = |i: usize, id: &str| {
        src[i..].starts_with(id.as_bytes())
            && (i == 0 || !is_ident(src[i - 1]))
            && (i + id.len() >= src.len() || !is_ident(src[i + id.len()]))
    };
    let mut out = String::with_capacity(source.len() + 64);
    let (mut last, mut n, mut depth) = (0usize, 0usize, 0i32);
    let mut s = Scanner { src, pos: 0 };
    while s.next() {
        let i = s.pos;
        match src[i] {
            b'{' => depth += 1,
            b'}' => depth -= 1,
            _ => {}
        }
        let matched: Option<&str> = if ident_at(i, NAME) {
            Some(NAME)
        } else if depth == 0
            && !aliases.is_empty()
            && is_ident(src[i])
            && (i == 0 || !is_ident(src[i - 1]))
        {
            let mut k = i;
            while k < src.len() && is_ident(src[k]) {
                k += 1;
            }
            aliases.iter().copied().find(|a| a.as_bytes() == &src[i..k])
        } else {
            None
        };
        let Some(matched) = matched else {
            s.pos += 1;
            continue;
        };
        let end = i + matched.len();
        s.pos = end;
        let Some(start) = callee_start(src, i) else {
            continue;
        };
        if matched != NAME && start != i {
            continue;
        }
        let mut after = end;
        let j = skip_space(src, after);
        if j < src.len()
            && src[j] == b'<'
            && let Some(k) = skip_type_args(src, j)
        {
            after = k;
        }
        let mut call = skip_space(src, after);
        if call < src.len()
            && src[call] == b')'
            && start > 0
            && source[..start].trim_end().ends_with(',')
        {
            call = skip_space(src, call + 1);
        }
        if call >= src.len() || src[call] != b'(' {
            continue;
        }
        let Some(close) = match_paren(src, call) else {
            continue;
        };
        let j = skip_space(src, close + 1);
        if j < src.len() && (src[j] == b'{' || src[j] == b':' || src[j..].starts_with(b"=>")) {
            continue;
        }
        out.push_str(&source[last..start]);
        out.push_str(&format!("__krateKeyCtx({site}, {n}, "));
        out.push_str(&source[start..after]);
        out.push(')');
        last = after;
        n += 1;
    }
    if n == 0 {
        return None;
    }
    out.push_str(&source[last..]);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const K: &str = "__krateKeyCtx";

    // Go's TestKeyContextCallsRenamedImport.
    #[test]
    fn renamed_import_is_keyed_at_the_top_level_only() {
        let src = r#"import{createContext as e,useContext as r}from"react";const g=e(void 0);function w({children:e}){return e(r(g))}export{g};"#;
        let out = key_context_calls("7", src).unwrap();
        assert!(
            out.contains(&format!("const g={K}(7, 0, e)(void 0)")),
            "{out}"
        );
        assert!(
            !out.contains("(7, 1, ") && out.contains("return e(r(g))"),
            "{out}"
        );
        let plain = key_context_calls(
            "7",
            r#"import { createContext } from "react"; const C = React.createContext(1); const D = createContext(2); obj.e(3);"#,
        )
        .unwrap();
        assert!(
            plain.contains(&format!("{K}(7, 0, React.createContext)(1)")),
            "{plain}"
        );
        assert!(
            plain.contains(&format!("{K}(7, 1, createContext)(2)")),
            "{plain}"
        );
        assert!(plain.contains("obj.e(3)"), "{plain}");
    }

    #[test]
    fn declarations_strings_and_type_arguments() {
        let src = "export function createContext(a) {}\nconst s = 'createContext(1)';\n// createContext(2)\nconst C = createContext<{ n: number } | null>(null);\n";
        let out = key_context_calls("1", src).unwrap();
        assert!(out.contains("export function createContext(a) {}"), "{out}");
        assert!(
            out.contains("'createContext(1)'") && out.contains("// createContext(2)"),
            "{out}"
        );
        assert!(
            out.contains(&format!(
                "{K}(1, 0, createContext<{{ n: number }} | null>)(null)"
            )),
            "{out}"
        );
        assert!(key_context_calls("1", "const x = 1;").is_none());
    }

    #[test]
    fn renderer_sources_are_skipped() {
        let root = Path::new("/p");
        assert!(key_module(root, "/p/node_modules/react/index.js", "createContext(1)").is_none());
        assert!(key_module(root, "/p/node_modules/kit/index.js", "createContext(1)").is_some());
        assert!(key_module(root, "/p/src/a.css", "createContext(1)").is_none());
    }
}
