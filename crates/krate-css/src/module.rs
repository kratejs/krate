//! Go `css_module.go`: CSS Modules scoping, keyframes renaming and composes.

// Mirrors the Go control flow case by case, so nested ifs stay as in Go.
#![allow(clippy::collapsible_match, clippy::collapsible_if)]
use std::collections::{BTreeMap, HashMap};

use crate::goutil::{
    contains_any, eq_fold, eq_fold_ascii, fields, find_byte, go_quote, into_string, join, lossy,
    replace, rfind_byte, to_lower, trim_prefix, trim_right_set, trim_set, trim_space, trim_suffix,
};
use crate::scan::{
    css_skip_string, has_fold_at, is_css_space, is_ident_char, is_word_end, match_paren,
    skip_comment,
};

/// The class mapping of a module: local name to space-separated class list.
pub type Mapping = BTreeMap<String, String>;

/// Returns the mapping of the module named by `composes: x from "spec"`.
pub type ComposedFn<'a> = dyn FnMut(&str) -> Result<Mapping, String> + 'a;

/// ModuleOptions configures [`process_module_with`].
#[derive(Default)]
pub struct ModuleOptions<'a> {
    /// Returns the class mapping of the module named by
    /// `composes: x from "spec"`. The caller makes that module's CSS part of
    /// the bundle.
    pub composed: Option<Box<ComposedFn<'a>>>,
}

/// ModuleResult is the outcome of scoping a CSS Module.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModuleResult {
    pub css: String,
    pub mapping: Mapping,
    /// Every `from "spec"` file named by a composes declaration, in source
    /// order and without duplicates.
    pub composes_from: Vec<String>,
    /// Constructs that could not be honoured. Go builds the mapping in map
    /// order; here local classes resolve in sorted order.
    pub warnings: Vec<String>,
}

/// ProcessModule scopes a CSS Module without resolving cross-file composes.
pub fn process_module(path: &str, content: &str) -> (String, Mapping) {
    let r = process_module_with(path, content, ModuleOptions::default());
    (r.css, r.mapping)
}

#[derive(Clone, Default)]
struct ModuleRule {
    decls: bool,
    classes: Vec<Vec<u8>>,
    single: bool,
}

struct ComposeDecl {
    owner: Vec<u8>,
    names: Vec<Vec<u8>>,
    /// Empty for local, "global", or a module specifier.
    from: Vec<u8>,
}

struct Scoper {
    hash: Vec<u8>,
    own: BTreeMap<Vec<u8>, Vec<u8>>,
    keyframe: BTreeMap<Vec<u8>, Vec<u8>>,
    composes: Vec<ComposeDecl>,
    warns: Vec<String>,
}

/// hashPath: FNV-1a 32 of path, as six base-36 characters.
pub fn hash_path(path: &str) -> String {
    let mut h: u32 = 0x811c_9dc5;
    for &b in path.as_bytes() {
        h ^= u32::from(b);
        h = h.wrapping_mul(0x0100_0193);
    }
    const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let mut buf = [0u8; 6];
    for i in (0..6).rev() {
        buf[i] = CHARS[(h % 36) as usize];
        h /= 36;
    }
    String::from_utf8(buf.to_vec()).unwrap()
}

/// ProcessModuleWith scopes a CSS Module. Local class selectors become
/// `<name>_<hash>`; `:global(...)`, bare `:global` and `:local` switch
/// scoping; local @keyframes names and their references are scoped;
/// `composes:` declarations are removed and merged into the class mapping.
pub fn process_module_with(path: &str, content: &str, opts: ModuleOptions<'_>) -> ModuleResult {
    let content = content.as_bytes();
    let mut sc = Scoper {
        hash: hash_path(path).into_bytes(),
        own: BTreeMap::new(),
        keyframe: BTreeMap::new(),
        composes: Vec::new(),
        warns: Vec::new(),
    };
    for name in keyframe_names(content) {
        let mut scoped = name.clone();
        scoped.push(b'_');
        scoped.extend_from_slice(&sc.hash);
        sc.keyframe.insert(name, scoped);
    }

    let mut stack = vec![ModuleRule::default()];
    let mut out: Vec<u8> = Vec::with_capacity(content.len() + content.len() / 4);
    let n = content.len();
    let mut i = 0;
    let mut prelude_start = 0;
    while i < n {
        let c = content[i];
        if c == b'/' && i + 1 < n && content[i + 1] == b'*' {
            i = skip_comment(content, i);
        } else if c == b'"' || c == b'\'' {
            i = css_skip_string(content, i);
        } else if c == b'{' {
            let prelude = &content[prelude_start..i];
            let cur = stack.last().unwrap().clone();
            if !cur.decls {
                if let Some(at) = at_rule_name(prelude) {
                    if is_keyframes_at_rule(&at) {
                        out.extend_from_slice(&sc.rename_keyframes(prelude));
                    } else {
                        out.extend_from_slice(prelude);
                    }
                    out.push(b'{');
                    stack.push(ModuleRule {
                        decls: decl_body_at_rule(&at),
                        ..Default::default()
                    });
                } else {
                    let (scoped, classes) = sc.scope_selector(prelude);
                    out.extend_from_slice(&scoped);
                    out.push(b'{');
                    stack.push(ModuleRule {
                        decls: true,
                        classes,
                        single: is_single_class_selector(prelude),
                    });
                }
            } else {
                let cut = rfind_byte(prelude, b';').map_or(0, |k| k + 1);
                let decls = sc.scope_decls(&prelude[..cut], &cur);
                out.extend_from_slice(&decls);
                out.extend_from_slice(&prelude[cut..]);
                out.push(b'{');
                stack.push(ModuleRule {
                    decls: true,
                    ..Default::default()
                });
            }
            i += 1;
            prelude_start = i;
        } else if c == b'}' {
            let body = &content[prelude_start..i];
            let cur = stack.last().unwrap().clone();
            if cur.decls {
                out.extend_from_slice(&sc.scope_decls(body, &cur));
            } else {
                out.extend_from_slice(body);
            }
            out.push(b'}');
            if stack.len() > 1 {
                stack.pop();
            }
            i += 1;
            prelude_start = i;
        } else {
            i += 1;
        }
    }
    let tail = &content[prelude_start.min(n)..];
    let cur = stack.last().unwrap().clone();
    if cur.decls {
        out.extend_from_slice(&sc.scope_decls(tail, &cur));
    } else {
        out.extend_from_slice(tail);
    }

    let mut res = ModuleResult {
        css: into_string(out),
        ..Default::default()
    };
    let mapping = sc.build_mapping(opts, &mut res);
    res.mapping = mapping;
    res.warnings = std::mem::take(&mut sc.warns);
    res
}

struct Resolver<'s, 'o> {
    own: &'s BTreeMap<Vec<u8>, Vec<u8>>,
    by_owner: HashMap<Vec<u8>, Vec<&'s ComposeDecl>>,
    external: HashMap<Vec<u8>, Option<Mapping>>,
    composed: Option<Box<ComposedFn<'o>>>,
    finals: HashMap<Vec<u8>, Vec<u8>>,
    state: HashMap<Vec<u8>, u8>,
    warns: &'s mut Vec<String>,
}

impl Resolver<'_, '_> {
    fn load_external(&mut self, spec: &[u8]) -> Option<Mapping> {
        if let Some(m) = self.external.get(spec) {
            return m.clone();
        }
        let s = lossy(spec).into_owned();
        let m = match self.composed.as_mut() {
            None => {
                self.warns.push(format!(
                    "composes from {}: cross-file composes is not available here",
                    go_quote(spec)
                ));
                None
            }
            Some(f) => match f(&s) {
                Err(e) => {
                    self.warns
                        .push(format!("composes from {}: {e}", go_quote(spec)));
                    None
                }
                Ok(m) => Some(m),
            },
        };
        self.external.insert(spec.to_vec(), m.clone());
        m
    }

    fn own_of(&self, name: &[u8]) -> Vec<u8> {
        self.own.get(name).cloned().unwrap_or_default()
    }

    fn resolve(&mut self, name: &[u8]) -> Vec<u8> {
        match self.state.get(name).copied().unwrap_or(0) {
            2 => return self.finals.get(name).cloned().unwrap_or_default(),
            1 => {
                self.warns
                    .push(format!("composes cycle through .{}", lossy(name)));
                return self.own_of(name);
            }
            _ => {}
        }
        self.state.insert(name.to_vec(), 1);
        let first = self.own_of(name);
        let mut parts: Vec<Vec<u8>> = vec![first.clone()];
        let mut seen: std::collections::HashSet<Vec<u8>> = std::collections::HashSet::new();
        seen.insert(first);
        let add =
            |v: &[u8], parts: &mut Vec<Vec<u8>>, seen: &mut std::collections::HashSet<Vec<u8>>| {
                for tok in fields(v) {
                    if seen.insert(tok.to_vec()) {
                        parts.push(tok.to_vec());
                    }
                }
            };
        let decls = self.by_owner.get(name).cloned().unwrap_or_default();
        for cd in decls {
            for nm in &cd.names {
                match cd.from.as_slice() {
                    b"global" => add(nm, &mut parts, &mut seen),
                    b"" => {
                        if !self.own.contains_key(nm) {
                            self.warns.push(format!(
                                ".{} composes undefined class {}",
                                lossy(name),
                                go_quote(nm)
                            ));
                            continue;
                        }
                        let v = self.resolve(nm);
                        add(&v, &mut parts, &mut seen);
                    }
                    from => {
                        let Some(m) = self.load_external(from) else {
                            continue;
                        };
                        match m.get(lossy(nm).as_ref()) {
                            None => {
                                self.warns.push(format!(
                                    ".{} composes {}, which {} does not define",
                                    lossy(name),
                                    go_quote(nm),
                                    go_quote(from)
                                ));
                                continue;
                            }
                            Some(v) => add(v.as_bytes(), &mut parts, &mut seen),
                        }
                    }
                }
            }
        }
        self.state.insert(name.to_vec(), 2);
        let refs: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
        let v = join(&refs, b" ");
        self.finals.insert(name.to_vec(), v.clone());
        v
    }
}

impl Scoper {
    fn warn(&mut self, msg: String) {
        self.warns.push(msg);
    }

    fn build_mapping(&mut self, opts: ModuleOptions<'_>, res: &mut ModuleResult) -> Mapping {
        let mut by_owner: HashMap<Vec<u8>, Vec<&ComposeDecl>> = HashMap::new();
        for cd in &self.composes {
            by_owner.entry(cd.owner.clone()).or_default().push(cd);
            if !cd.from.is_empty() && cd.from != b"global" {
                let f = lossy(&cd.from).into_owned();
                if !res.composes_from.contains(&f) {
                    res.composes_from.push(f);
                }
            }
        }
        let mut r = Resolver {
            own: &self.own,
            by_owner,
            external: HashMap::new(),
            composed: opts.composed,
            finals: HashMap::new(),
            state: HashMap::new(),
            warns: &mut self.warns,
        };
        let mut mapping = Mapping::new();
        let names: Vec<Vec<u8>> = self.own.keys().cloned().collect();
        for name in names {
            let v = r.resolve(&name);
            mapping.insert(into_string(name), into_string(v));
        }
        for (name, scoped) in &self.keyframe {
            let name = lossy(name).into_owned();
            mapping
                .entry(name)
                .or_insert_with(|| lossy(scoped).into_owned());
        }
        let snapshot: Vec<(String, String)> = mapping
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for (name, v) in snapshot {
            let alias = camel_case_name(&name);
            if alias != name {
                mapping.entry(alias).or_insert(v);
            }
        }
        mapping
    }

    fn rename_keyframes(&self, prelude: &[u8]) -> Vec<u8> {
        let at = find_byte(prelude, b'@').map_or(-1, |k| k as isize);
        let mut j = (at + 1) as usize;
        while j < prelude.len() && is_ident_char(prelude[j]) {
            j += 1;
        }
        let head = &prelude[..j];
        let mut name: Vec<u8> = trim_space(&prelude[j..]).to_vec();
        let trail = &prelude[trim_right_set(prelude, b" \t\r\n").len()..];
        if name.starts_with(b":global(") && name.ends_with(b")") {
            name = trim_space(&name[8..name.len() - 1]).to_vec();
        } else if name.starts_with(b":local(") && name.ends_with(b")") {
            name = trim_space(&name[7..name.len() - 1]).to_vec();
            if let Some(s) = self.keyframe.get(&name) {
                name = s.clone();
            }
        } else if let Some(s) = self.keyframe.get(trim_set(&name, b"\"'")) {
            name = s.clone();
        }
        let mut out = head.to_vec();
        out.push(b' ');
        out.extend_from_slice(&name);
        out.extend_from_slice(trail);
        out
    }

    fn scope_decls(&mut self, body: &[u8], rule: &ModuleRule) -> Vec<u8> {
        if !body.contains(&b':') {
            return body.to_vec();
        }
        let segs = split_top_level(body, b';');
        let mut out = Vec::with_capacity(body.len());
        let count = segs.len();
        for (k, seg) in segs.into_iter().enumerate() {
            let last = k == count - 1;
            let Some(colon) = find_byte(seg, b':') else {
                out.extend_from_slice(seg);
                if !last {
                    out.push(b';');
                }
                continue;
            };
            let prop = to_lower(trim_space(&seg[..colon])).into_owned();
            let value = &seg[colon + 1..];
            let mut seg_out: Vec<u8> = seg.to_vec();
            if prop == b"composes" {
                self.record_composes(trim_space(value), rule);
                continue;
            } else if is_animation_prop(&prop) && !self.keyframe.is_empty() {
                seg_out = seg[..colon + 1].to_vec();
                seg_out.extend_from_slice(&self.scope_animation(value, &prop));
            }
            out.extend_from_slice(&seg_out);
            if !last {
                out.push(b';');
            }
        }
        out
    }

    fn scope_animation(&self, value: &[u8], prop: &[u8]) -> Vec<u8> {
        let mut items: Vec<Vec<u8>> = split_top_level(value, b',')
            .into_iter()
            .map(<[u8]>::to_vec)
            .collect();
        let longhand = prop.ends_with(b"animation-name");
        for slot in &mut items {
            let item = slot.clone();
            for t in split_top_level_fields(&item) {
                if t.starts_with(b":global(") && t.ends_with(b")") {
                    let inner = trim_space(&t[8..t.len() - 1]);
                    *slot = replace(slot, t, inner, Some(1));
                    continue;
                }
                if contains_any(t, b"()\"'") {
                    continue;
                }
                if !longhand && is_animation_keyword(&to_lower(t)) {
                    continue;
                }
                if longhand && eq_fold(t, b"none") {
                    continue;
                }
                if let Some(scoped) = self.keyframe.get(t) {
                    *slot = replace(slot, t, scoped, Some(1));
                    break;
                }
            }
        }
        let refs: Vec<&[u8]> = items.iter().map(Vec::as_slice).collect();
        join(&refs, b",")
    }

    fn record_composes(&mut self, value: &[u8], rule: &ModuleRule) {
        if !rule.single || rule.classes.len() != 1 {
            self.warn(format!(
                "composes: {} is ignored because composes is only allowed in a rule whose selector is a single class",
                lossy(value)
            ));
            return;
        }
        let mut names: Vec<&[u8]> = fields(value);
        let mut from: Vec<u8> = Vec::new();
        for k in 0..names.len() {
            if names[k] == b"from" && k + 1 < names.len() {
                let spec = join(&names[k + 1..], b" ");
                names.truncate(k);
                from = if spec == b"global" {
                    spec
                } else {
                    trim_set(&spec, b"\"'").to_vec()
                };
                break;
            }
        }
        if names.is_empty() {
            self.warn(format!("composes: {} names no classes", lossy(value)));
            return;
        }
        self.composes.push(ComposeDecl {
            owner: rule.classes[0].clone(),
            names: names.into_iter().map(<[u8]>::to_vec).collect(),
            from,
        });
    }

    fn scope_selector(&mut self, sel: &[u8]) -> (Vec<u8>, Vec<Vec<u8>>) {
        let mut out: Vec<u8> = Vec::with_capacity(sel.len() + 16);
        let mut classes: Vec<Vec<u8>> = Vec::new();
        let mut global = false;
        let n = sel.len();
        let mut i = 0;
        while i < n {
            let c = sel[i];
            if c == b'/' && i + 1 < n && sel[i + 1] == b'*' {
                let j = skip_comment(sel, i);
                out.extend_from_slice(&sel[i..j]);
                i = j;
            } else if c == b'"' || c == b'\'' {
                let j = css_skip_string(sel, i);
                out.extend_from_slice(&sel[i..j]);
                i = j;
            } else if c == b',' {
                global = false;
                out.push(c);
                i += 1;
            } else if c == b':'
                && (has_fold_at(sel, i, b":global") || has_fold_at(sel, i, b":local"))
                && is_word_end(sel, i + word_len(sel, i))
            {
                let name = &sel[i..i + word_len(sel, i)];
                let is_global = eq_fold_ascii(name, b":global");
                let after = i + name.len();
                if after < n && sel[after] == b'(' {
                    let Some(close) = match_paren(sel, after) else {
                        out.extend_from_slice(&sel[i..]);
                        return (out, classes);
                    };
                    let inner = &sel[after + 1..close];
                    if is_global {
                        out.extend_from_slice(inner);
                    } else {
                        let (s, cl) = self.scope_selector(inner);
                        out.extend_from_slice(&s);
                        classes.extend(cl);
                    }
                    i = close + 1;
                    continue;
                }
                global = is_global;
                i = after;
                let ws = i;
                while i < n && is_css_space(sel[i]) {
                    i += 1;
                }
                if i > ws && out.last().is_some_and(|&b| !is_css_space(b)) {
                    out.push(b' ');
                }
            } else if c == b'.' {
                let mut k = i + 1;
                while k < n && is_ident_char(sel[k]) {
                    k += 1;
                }
                if k == i + 1 {
                    out.push(b'.');
                    i += 1;
                    continue;
                }
                if !global {
                    let name = sel[i + 1..k].to_vec();
                    let scoped = match self.own.get(&name) {
                        Some(s) => s.clone(),
                        None => {
                            let mut s = name.clone();
                            s.push(b'_');
                            s.extend_from_slice(&self.hash);
                            self.own.insert(name.clone(), s.clone());
                            s
                        }
                    };
                    if !classes.contains(&name) {
                        classes.push(name);
                    }
                    out.push(b'.');
                    out.extend_from_slice(&scoped);
                    i = k;
                    continue;
                }
                out.extend_from_slice(&sel[i..k]);
                i = k;
            } else {
                out.push(c);
                i += 1;
            }
        }
        (out, classes)
    }
}

/// camelCaseName converts dashed and underscored names to camelCase.
pub fn camel_case_name(name: &str) -> String {
    if !name.contains(['-', '_']) {
        return name.to_string();
    }
    let mut b: Vec<u8> = Vec::with_capacity(name.len());
    let mut up = false;
    for &c in name.as_bytes() {
        if c == b'-' || c == b'_' {
            if !b.is_empty() {
                up = true;
            }
            continue;
        }
        let c = if up && c.is_ascii_lowercase() {
            c - 32
        } else {
            c
        };
        up = false;
        b.push(c);
    }
    if b.is_empty() {
        return name.to_string();
    }
    into_string(b)
}

fn is_single_class_selector(sel: &[u8]) -> bool {
    let s = trim_space(sel);
    s.len() > 1
        && s[0] == b'.'
        && s[1..]
            .iter()
            .all(|&c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
}

fn is_keyframes_at_rule(name: &[u8]) -> bool {
    matches!(
        name,
        b"keyframes" | b"-webkit-keyframes" | b"-moz-keyframes" | b"-o-keyframes"
    )
}

/// keyframeNames: names of local @keyframes rules.
fn keyframe_names(content: &[u8]) -> Vec<Vec<u8>> {
    let mut names = Vec::new();
    let mut i = 0;
    while i < content.len() {
        let c = content[i];
        if c == b'/' && i + 1 < content.len() && content[i + 1] == b'*' {
            i = skip_comment(content, i);
        } else if c == b'"' || c == b'\'' {
            i = css_skip_string(content, i);
        } else if c == b'@' {
            let mut j = i + 1;
            while j < content.len() && is_ident_char(content[j]) {
                j += 1;
            }
            if is_keyframes_at_rule(&content[i + 1..j].to_ascii_lowercase()) {
                let Some(end) = find_byte(&content[j..], b'{') else {
                    return names;
                };
                let name = trim_set(trim_space(&content[j..j + end]), b"\"'");
                if !name.is_empty() && !name.starts_with(b":global") {
                    names.push(trim_suffix(trim_prefix(name, b":local("), b")").to_vec());
                }
            }
            i = j;
        } else {
            i += 1;
        }
    }
    names
}

const ANIMATION_KEYWORDS: &[&[u8]] = &[
    b"none",
    b"infinite",
    b"normal",
    b"reverse",
    b"alternate",
    b"alternate-reverse",
    b"forwards",
    b"backwards",
    b"both",
    b"running",
    b"paused",
    b"ease",
    b"ease-in",
    b"ease-out",
    b"ease-in-out",
    b"linear",
    b"step-start",
    b"step-end",
    b"initial",
    b"inherit",
    b"unset",
    b"revert",
    b"revert-layer",
];

fn is_animation_keyword(s: &[u8]) -> bool {
    ANIMATION_KEYWORDS.contains(&s)
}

fn is_animation_prop(prop: &[u8]) -> bool {
    let p = trim_prefix(prop, b"-webkit-");
    let p = trim_prefix(p, b"-moz-");
    let p = trim_prefix(p, b"-o-");
    p == b"animation" || p == b"animation-name"
}

/// splitTopLevelFields splits on whitespace outside parentheses and strings.
fn split_top_level_fields(s: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut depth = 0i64;
    let mut start: Option<usize> = None;
    let mut i = 0;
    while i < s.len() {
        let c = s[i];
        if c == b'"' || c == b'\'' {
            if start.is_none() {
                start = Some(i);
            }
            i = css_skip_string(s, i) - 1;
        } else if c == b'(' {
            depth += 1;
            if start.is_none() {
                start = Some(i);
            }
        } else if c == b')' {
            if depth > 0 {
                depth -= 1;
            }
        } else if is_css_space(c) && depth == 0 {
            if let Some(st) = start.take() {
                out.push(&s[st..i]);
            }
        } else if start.is_none() {
            start = Some(i);
        }
        i += 1;
    }
    if let Some(st) = start {
        out.push(&s[st..]);
    }
    out
}

/// splitTopLevel splits s on sep outside parentheses, strings and comments.
pub fn split_top_level(s: &[u8], sep: u8) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let (mut depth, mut start) = (0i64, 0usize);
    let mut i = 0;
    while i < s.len() {
        let c = s[i];
        if c == b'/' && i + 1 < s.len() && s[i + 1] == b'*' {
            i = skip_comment(s, i) - 1;
        } else if c == b'"' || c == b'\'' {
            i = css_skip_string(s, i) - 1;
        } else if c == b'(' {
            depth += 1;
        } else if c == b')' {
            if depth > 0 {
                depth -= 1;
            }
        } else if c == sep && depth == 0 {
            out.push(&s[start..i]);
            start = i + 1;
        }
        i += 1;
    }
    out.push(&s[start..]);
    out
}

fn word_len(s: &[u8], i: usize) -> usize {
    if has_fold_at(s, i, b":global") { 7 } else { 6 }
}

/// atRuleName: the lowercased at-rule keyword of a prelude, if it is one.
fn at_rule_name(prelude: &[u8]) -> Option<Vec<u8>> {
    let mut s = trim_space(prelude);
    while s.starts_with(b"/*") {
        s = trim_space(&s[skip_comment(s, 0)..]);
    }
    if !s.starts_with(b"@") {
        return None;
    }
    let mut end = 1;
    while end < s.len() && (is_ident_char(s[end]) || s[end] == b'-') {
        end += 1;
    }
    Some(s[1..end].to_ascii_lowercase())
}

fn decl_body_at_rule(name: &[u8]) -> bool {
    matches!(
        name,
        b"keyframes"
            | b"-webkit-keyframes"
            | b"-moz-keyframes"
            | b"-o-keyframes"
            | b"font-face"
            | b"page"
            | b"counter-style"
            | b"property"
            | b"font-feature-values"
            | b"viewport"
            | b"-ms-viewport"
    )
}
