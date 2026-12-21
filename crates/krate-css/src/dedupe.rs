//! Go `css_dedupe.go`: duplicate declaration folding and the at-rule context
//! shared with the minifier.

// Mirrors the Go control flow case by case, so nested ifs stay as in Go.
#![allow(clippy::collapsible_match, clippy::collapsible_if)]
use std::borrow::Cow;
use std::collections::HashMap;

use crate::goutil::{contains, find_byte, to_lower, trim_left_set, trim_set, trim_space};
use crate::items::{
    CssItem, decl_key, parse_decl, split_css_items, split_important, split_leading_trivia,
    strip_css_comments,
};
use crate::scan::{css_skip_string, is_ident_byte};

/// minCtx: the enclosing at-rule context of a declaration.
#[derive(Clone, Copy, Default, Debug)]
pub struct MinCtx {
    /// Inside @keyframes: !important declarations are ignored.
    pub keyframes: bool,
    /// Inside @property: values are descriptors, kept as written.
    pub property: bool,
}

/// childCtx.
pub fn child_ctx(mut ctx: MinCtx, head: &[u8]) -> MinCtx {
    match prelude_at_name(head).as_ref() {
        b"keyframes" => ctx.keyframes = true,
        b"property" => ctx.property = true,
        _ => {}
    }
    ctx
}

/// preludeAtName: the lowercase, vendor-unprefixed at-rule name of head, or
/// empty when head is not an at-rule prelude.
pub fn prelude_at_name(head: &[u8]) -> Cow<'_, [u8]> {
    let h = trim_space(head);
    if !h.starts_with(b"@") {
        return Cow::Borrowed(b"");
    }
    let h = &h[1..];
    let mut end = 0;
    while end < h.len() && (is_ident_byte(h[end]) || h[end] == b'-') {
        end += 1;
    }
    match to_lower(&h[..end]) {
        Cow::Borrowed(b) => Cow::Borrowed(strip_vendor_prefix(b)),
        Cow::Owned(v) => {
            let stripped = strip_vendor_prefix(&v);
            if stripped.len() == v.len() {
                Cow::Owned(v)
            } else {
                Cow::Owned(stripped.to_vec())
            }
        }
    }
}

/// stripVendorPrefix.
pub fn strip_vendor_prefix(s: &[u8]) -> &[u8] {
    for p in [&b"-webkit-"[..], b"-moz-", b"-ms-", b"-o-"] {
        if let Some(r) = s.strip_prefix(p) {
            return r;
        }
    }
    s
}

/// declInfo: one declaration for the dedupe planner.
#[derive(Clone, Debug)]
pub struct DeclInfo<'a> {
    pub key: Cow<'a, [u8]>,
    pub val: Cow<'a, [u8]>,
}

/// Fast check for whether any two declarations share a key.
pub fn has_duplicate_keys(decls: &[DeclInfo<'_>]) -> bool {
    let n = decls.len();
    if n <= 1 {
        return false;
    }
    if n <= 8 {
        for i in 0..n {
            let ki = decls[i].key.as_ref();
            for j in i + 1..n {
                if ki == decls[j].key.as_ref() {
                    return true;
                }
            }
        }
        return false;
    }
    true
}

/// planDrops decides which declarations of one rule body are redundant.
pub fn plan_drops(decls: &[DeclInfo<'_>], ctx: MinCtx) -> Vec<bool> {
    let mut drop = vec![false; decls.len()];
    if !has_duplicate_keys(decls) {
        return drop;
    }
    let mut last: HashMap<&[u8], usize> = HashMap::with_capacity(decls.len());
    for (j, d) in decls.iter().enumerate() {
        let Some(&i) = last.get(d.key.as_ref()) else {
            last.insert(d.key.as_ref(), j);
            continue;
        };
        let (prev_core, mut prev_imp) = split_important(&decls[i].val);
        let (core, mut imp) = split_important(&d.val);
        if ctx.keyframes {
            prev_imp = false;
            imp = false;
        }
        if prev_imp && !imp {
            drop[j] = true;
            continue;
        }
        if !values_foldable(&d.key, prev_core, core) || related_between(decls, &drop, i, j) {
            last.insert(d.key.as_ref(), j);
            continue;
        }
        drop[i] = true;
        last.insert(d.key.as_ref(), j);
    }
    drop
}

fn related_between(decls: &[DeclInfo<'_>], drop: &[bool], i: usize, j: usize) -> bool {
    (i + 1..j).any(|k| !drop[k] && props_related(&decls[k].key, &decls[j].key))
}

/// propFamily: the family of properties that can overwrite each other.
pub fn prop_family(prop: &[u8]) -> &[u8] {
    if prop.starts_with(b"--") {
        return b"";
    }
    let p = strip_vendor_prefix(prop);
    let fixed: &[u8] = match p {
        b"top" | b"right" | b"bottom" | b"left" => b"inset",
        b"gap" | b"row-gap" | b"column-gap" | b"grid-gap" | b"grid-row-gap"
        | b"grid-column-gap" => b"gap",
        b"place-content" | b"align-content" | b"justify-content" => b"content",
        b"place-items" | b"align-items" | b"justify-items" => b"items",
        b"place-self" | b"align-self" | b"justify-self" => b"self",
        b"white-space"
        | b"text-wrap"
        | b"text-wrap-mode"
        | b"text-wrap-style"
        | b"white-space-collapse" => b"wrap",
        b"word-wrap" | b"overflow-wrap" => b"overflow-wrap",
        b"line-height" => b"font",
        b"columns" => b"column",
        b"width" | b"inline-size" => b"size-inline",
        b"height" | b"block-size" => b"size-block",
        _ => {
            if let Some(i) = find_byte(p, b'-')
                && i > 0
            {
                return &p[..i];
            }
            return p;
        }
    };
    fixed
}

fn props_related(a: &[u8], b: &[u8]) -> bool {
    if a.starts_with(b"--") || b.starts_with(b"--") {
        return false;
    }
    if strip_vendor_prefix(a) == b"all" || strip_vendor_prefix(b) == b"all" {
        return true;
    }
    prop_family(a) == prop_family(b)
}

fn values_foldable(key: &[u8], prev: &[u8], next: &[u8]) -> bool {
    if prev == next {
        return true;
    }
    let (sp, pfx_p, kw_p) = value_shape(prev);
    let (sn, pfx_n, kw_n) = value_shape(next);
    if pfx_p || pfx_n || sp.len() != sn.len() {
        return false;
    }
    if sp.iter().zip(&sn).any(|(a, b)| !shapes_compatible(a, b)) {
        return false;
    }
    if kw_p || kw_n {
        return foldable_keywords(key, prev) && foldable_keywords(key, next);
    }
    true
}

const LEGACY_LENGTH_UNITS: &[&[u8]] = &[
    b"px", b"em", b"rem", b"ex", b"ch", b"pt", b"pc", b"in", b"cm", b"mm", b"q", b"vw", b"vh",
    b"vmin", b"vmax", b"%",
];

fn is_val_sep(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | b'\r' | b',' | b'/')
}

#[derive(PartialEq, Eq)]
enum TokenShape<'a> {
    Empty,
    Lit,
    Hex,
    Pfx,
    ColorLegacy,
    Zero,
    Num,
    Len,
    Kw,
    Fn(Cow<'a, [u8]>),
    Dim(Cow<'a, [u8]>),
}

/// valueShape reduces a value to a signature of its top-level tokens.
fn value_shape(val: &[u8]) -> (Vec<TokenShape<'_>>, bool, bool) {
    let mut sig = Vec::new();
    let (mut prefixed, mut has_keyword) = (false, false);
    let n = val.len();
    let mut i = 0;
    while i < n {
        if is_val_sep(val[i]) {
            i += 1;
            continue;
        }
        let start = i;
        let mut paren = 0i64;
        while i < n {
            let c = val[i];
            if c == b'\\' {
                i += 2;
                continue;
            }
            if c == b'"' || c == b'\'' {
                i = css_skip_string(val, i);
                continue;
            }
            if c == 0 {
                match find_byte(&val[i + 1..], 0) {
                    None => i = n,
                    Some(j) => i += j + 2,
                }
                continue;
            }
            if c == b'(' {
                paren += 1;
            } else if c == b')' {
                if paren > 0 {
                    paren -= 1;
                }
            } else if paren == 0 && is_val_sep(c) {
                break;
            }
            i += 1;
        }
        if i > n {
            i = n;
        }
        let (kind, pfx) = token_shape(&val[start..i]);
        if pfx {
            prefixed = true;
        }
        if kind == TokenShape::Kw {
            has_keyword = true;
        }
        sig.push(kind);
    }
    (sig, prefixed, has_keyword)
}

fn shapes_compatible(a: &TokenShape<'_>, b: &TokenShape<'_>) -> bool {
    if a == b {
        return true;
    }
    if *a == TokenShape::Zero {
        return *b == TokenShape::Len || *b == TokenShape::Num;
    }
    if *b == TokenShape::Zero {
        return *a == TokenShape::Len || *a == TokenShape::Num;
    }
    false
}

fn token_shape(tok: &[u8]) -> (TokenShape<'_>, bool) {
    if tok.is_empty() {
        return (TokenShape::Empty, false);
    }
    if tok[0] == 0 || tok[0] == b'"' || tok[0] == b'\'' {
        return (TokenShape::Lit, false);
    }
    if tok[0] == b'#' {
        return (TokenShape::Hex, false);
    }
    let lower = to_lower(tok);
    if lower.starts_with(b"url(") {
        return (TokenShape::Lit, false);
    }
    if tok.len() > 2 && tok[0] == b'-' && tok[1] != b'-' && strip_vendor_prefix(&lower) != &*lower {
        return (TokenShape::Pfx, true);
    }
    if let Some(open) = find_byte(tok, b'(')
        && open > 0
    {
        let name = to_lower(&tok[..open]);
        if matches!(&*name, b"rgb" | b"rgba" | b"hsl" | b"hsla") {
            return (TokenShape::ColorLegacy, false);
        }
        return (TokenShape::Fn(name), false);
    }
    let mut k = 0;
    if k < tok.len() && (tok[k] == b'+' || tok[k] == b'-') {
        k += 1;
    }
    let mut digits = 0;
    while k < tok.len() && (tok[k].is_ascii_digit() || tok[k] == b'.') {
        k += 1;
        digits += 1;
    }
    if digits > 0 {
        let unit = to_lower(&tok[k..]);
        if unit.is_empty() {
            if trim_set(&lower, b"+-0.").is_empty() {
                return (TokenShape::Zero, false);
            }
            return (TokenShape::Num, false);
        }
        if LEGACY_LENGTH_UNITS.contains(&&*unit) {
            return (TokenShape::Len, false);
        }
        return (TokenShape::Dim(unit), false);
    }
    (TokenShape::Kw, false)
}

const OLD_KEYWORDS: &[&[u8]] = &[
    b"auto",
    b"none",
    b"normal",
    b"inherit",
    b"initial",
    b"solid",
    b"dashed",
    b"dotted",
    b"double",
    b"hidden",
    b"visible",
    b"bold",
    b"italic",
    b"center",
    b"left",
    b"right",
    b"top",
    b"bottom",
    b"block",
    b"inline",
    b"inline-block",
    b"nowrap",
    b"pre",
    b"absolute",
    b"relative",
    b"fixed",
    b"static",
    b"transparent",
    b"currentcolor",
    b"uppercase",
    b"lowercase",
    b"capitalize",
    b"underline",
    b"pointer",
    b"default",
    b"text",
];

fn is_color_prop(key: &[u8]) -> bool {
    key.ends_with(b"color") || key == b"fill" || key == b"stroke"
}

fn foldable_keywords(key: &[u8], val: &[u8]) -> bool {
    if is_color_prop(key) {
        return true;
    }
    let (core, _) = split_important(val);
    let lower = to_lower(core);
    for f in lower.split(|&c| matches!(c, b' ' | b',' | b'/' | b'\t' | b'\n')) {
        if f.is_empty() {
            continue;
        }
        let c = f[0];
        if c == 0
            || c == b'"'
            || c == b'\''
            || c == b'#'
            || c == b'-'
            || c == b'+'
            || c == b'.'
            || c.is_ascii_digit()
            || f.contains(&b'(')
        {
            continue;
        }
        if !OLD_KEYWORDS.contains(&f) {
            return false;
        }
    }
    true
}

/// dedupeWalk folds duplicate declarations in every leaf rule body while
/// preserving all other text exactly.
pub fn dedupe_walk(s: &[u8], ctx: MinCtx, top: bool, out: &mut Vec<u8>) {
    let items = split_css_items(s);
    let has_block = items.iter().any(|it| it.block);
    if !has_block && !top {
        dedupe_leaf_preserving(&items, ctx, out);
        return;
    }
    for it in &items {
        out.extend_from_slice(it.head);
        if it.block {
            out.push(b'{');
            dedupe_walk(it.body, child_ctx(ctx, it.head), false, out);
            if it.closed {
                out.push(b'}');
            }
        } else if it.closed {
            out.push(b';');
        }
    }
}

fn dedupe_leaf_preserving(items: &[CssItem<'_>], ctx: MinCtx, out: &mut Vec<u8>) {
    struct Seg<'a> {
        prefix: &'a [u8],
        core: &'a [u8],
        closed: bool,
    }
    let mut segs = Vec::with_capacity(items.len());
    let mut decls: Vec<DeclInfo<'_>> = Vec::new();
    let mut decl_at = Vec::new();
    for (i, it) in items.iter().enumerate() {
        let (prefix, core) = split_leading_trivia(it.head);
        segs.push(Seg {
            prefix,
            core,
            closed: it.closed,
        });
        if core.starts_with(b"@") {
            continue;
        }
        match strip_css_comments(core) {
            Cow::Borrowed(s) => {
                let (prop, val, ok) = parse_decl(s);
                if !ok || prop.is_empty() {
                    continue;
                }
                decls.push(DeclInfo {
                    key: decl_key(prop),
                    val: Cow::Borrowed(val),
                });
                decl_at.push(i);
            }
            Cow::Owned(s) => {
                let (prop, val, ok) = parse_decl(&s);
                if !ok || prop.is_empty() {
                    continue;
                }
                decls.push(DeclInfo {
                    key: Cow::Owned(decl_key(prop).into_owned()),
                    val: Cow::Owned(val.to_vec()),
                });
                decl_at.push(i);
            }
        }
    }
    if !has_duplicate_keys(&decls) {
        for sg in &segs {
            out.extend_from_slice(sg.prefix);
            out.extend_from_slice(sg.core);
            if sg.closed {
                out.push(b';');
            }
        }
        return;
    }
    let drop = plan_drops(&decls, ctx);
    let mut dropped = vec![false; segs.len()];
    for (k, d) in drop.iter().enumerate() {
        if *d {
            dropped[decl_at[k]] = true;
        }
    }
    let mut carry: Vec<u8> = Vec::new();
    for (i, sg) in segs.iter().enumerate() {
        if dropped[i] {
            if contains(sg.prefix, b"/*") {
                carry.extend_from_slice(sg.prefix);
            }
            continue;
        }
        if !carry.is_empty() {
            out.extend_from_slice(&carry);
            out.extend_from_slice(trim_left_set(sg.prefix, b" \t\r\n\x0c"));
            carry.clear();
        } else {
            out.extend_from_slice(sg.prefix);
        }
        out.extend_from_slice(sg.core);
        if sg.closed {
            out.push(b';');
        }
    }
    out.extend_from_slice(&carry);
}

/// RemoveDuplicateDeclarations on bytes.
pub fn remove_duplicate_declarations_bytes(css: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(css.len());
    dedupe_walk(css, MinCtx::default(), true, &mut out);
    out
}

/// RemoveDuplicateDeclarations folds duplicate declarations within each rule,
/// keeping the last value, while preserving the original formatting.
pub fn remove_duplicate_declarations(css: &str) -> String {
    crate::goutil::into_string(remove_duplicate_declarations_bytes(css.as_bytes()))
}
