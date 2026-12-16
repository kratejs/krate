//! Go `Minify` (css.go) and `css_minify.go`.

// Mirrors the Go control flow case by case, so nested ifs stay as in Go.
#![allow(clippy::collapsible_match, clippy::collapsible_if)]
use crate::dedupe::{DeclInfo, MinCtx, child_ctx, plan_drops, prelude_at_name};
use crate::goutil::{atoi, find, find_byte, into_string, replace, trim_space};
use crate::items::{CssItem, decl_colon, decl_key, parse_decl, split_css_items};
use crate::scan::{css_skip_string, has_prefix_fold, is_ident_byte, skip_css_comment};
use crate::tighten::tighten_head;
use crate::value::minify_value;

/// cssLiteralProtector replaces string literals, `url(...)` tokens and `/*!`
/// license comments with opaque placeholders; `restore` puts them back.
#[derive(Default, Debug)]
pub struct LiteralProtector {
    items: Vec<Vec<u8>>,
}

impl LiteralProtector {
    /// The placeholder of item i.
    pub fn token(&self, i: usize) -> Vec<u8> {
        format!("\x00lit{i}\x00").into_bytes()
    }

    /// Records a literal and returns its placeholder.
    pub fn add(&mut self, lit: &[u8]) -> Vec<u8> {
        let i = self.items.len();
        self.items.push(lit.to_vec());
        self.token(i)
    }

    /// Replaces literals and drops ordinary comments.
    pub fn protect(&mut self, s: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(s.len());
        let n = s.len();
        let mut i = 0;
        while i < n {
            let c = s[i];
            if c == b'/' && s[i..].starts_with(b"/*!") {
                match find(&s[i + 2..], b"*/") {
                    None => {
                        out.extend_from_slice(&s[i..]);
                        i = n;
                    }
                    Some(j) => {
                        let end = i + 2 + j + 2;
                        let t = self.add(&s[i..end]);
                        out.extend_from_slice(&t);
                        i = end;
                    }
                }
            } else if c == b'/' && i + 1 < n && s[i + 1] == b'*' {
                i = skip_css_comment(s, i);
                out.push(b' ');
            } else if c == b'\\' {
                out.push(c);
                if i + 1 < n {
                    out.push(s[i + 1]);
                }
                i += 2;
            } else if c == b'"' || c == b'\'' {
                let j = css_skip_string(s, i);
                let t = self.add(&s[i..j]);
                out.extend_from_slice(&t);
                i = j;
            } else if (c == b'u' || c == b'U')
                && has_prefix_fold(&s[i..], b"url(")
                && (i == 0 || !is_ident_byte(s[i - 1]) && s[i - 1] != b'-')
            {
                let mut k = i + 4;
                let mut depth = 1;
                while k < n {
                    if s[k] == b'\\' {
                        k += 2;
                        continue;
                    }
                    if s[k] == b'(' {
                        depth += 1;
                    } else if s[k] == b')' {
                        depth -= 1;
                        if depth == 0 {
                            k += 1;
                            break;
                        }
                    }
                    k += 1;
                }
                // An escape at the very end can step past n; Go would slice
                // out of range there, which the loop above never produces
                // for k > n + 1, so clamp like a string would.
                let k = k.min(n);
                let t = self.add(&s[i..k]);
                out.extend_from_slice(&t);
                i = k;
            } else {
                out.push(c);
                i += 1;
            }
        }
        out
    }

    /// Puts the protected literals back.
    pub fn restore(&self, s: &[u8]) -> Vec<u8> {
        if self.items.is_empty() {
            return s.to_vec();
        }
        const PREFIX: &[u8] = b"\x00lit";
        let mut out = Vec::with_capacity(s.len());
        let mut s = s;
        while let Some(start) = find(s, PREFIX) {
            out.extend_from_slice(&s[..start]);
            s = &s[start + PREFIX.len()..];
            let Some(end) = find_byte(s, 0) else {
                out.extend_from_slice(PREFIX);
                break;
            };
            match atoi(&s[..end]) {
                Some(index) if index >= 0 && (index as usize) < self.items.len() => {
                    out.extend_from_slice(&self.items[index as usize]);
                    s = &s[end + 1..];
                }
                _ => {
                    out.extend_from_slice(PREFIX);
                    continue;
                }
            }
        }
        out.extend_from_slice(s);
        out
    }
}

/// collapseCSS collapses whitespace runs; escapes are copied whole.
pub fn collapse_css(css: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(css.len());
    let n = css.len();
    let mut was_space = false;
    let mut i = 0;
    while i < n {
        let ch = css[i];
        if ch == b'\\' {
            b.push(ch);
            if i + 1 < n {
                b.push(css[i + 1]);
            }
            i += 2;
            was_space = false;
        } else if matches!(ch, b' ' | b'\t' | b'\n' | b'\r' | 0x0c) {
            if !was_space {
                b.push(b' ');
                was_space = true;
            }
            i += 1;
        } else {
            b.push(ch);
            was_space = false;
            i += 1;
        }
    }
    trim_space(&b).to_vec()
}

struct Piece {
    text: Vec<u8>,
    block: bool,
    semi: bool,
}

/// minifyItems rewrites one body.
fn minify_items(s: &[u8], ctx: MinCtx, top: bool) -> Vec<u8> {
    let items = split_css_items(s);
    let has_block = items.iter().any(|it| it.block);
    if !has_block && !top {
        return minify_leaf(&items, ctx);
    }
    let mut pieces: Vec<Piece> = Vec::new();
    for it in &items {
        if it.block {
            let body = minify_items(it.body, child_ctx(ctx, it.head), false);
            if it.closed && trim_space(&body).is_empty() && can_drop_empty(it.head) {
                continue;
            }
            let mut text = tighten_head(it.head);
            text.push(b'{');
            text.extend_from_slice(&body);
            if it.closed {
                text.push(b'}');
            }
            pieces.push(Piece {
                text,
                block: true,
                semi: false,
            });
            continue;
        }
        let text = if !top {
            rewrite_decl(it.head, ctx)
        } else {
            tighten_head(it.head)
        };
        if trim_space(&text).is_empty() {
            continue;
        }
        pieces.push(Piece {
            text,
            block: false,
            semi: it.closed,
        });
    }
    if !top {
        let mut last = pieces.len() as isize - 1;
        while last >= 0
            && !pieces[last as usize].block
            && trim_space(&pieces[last as usize].text).is_empty()
        {
            last -= 1;
        }
        if last >= 0 && !pieces[last as usize].block {
            pieces[last as usize].semi = false;
            pieces.truncate(last as usize + 1);
        }
    }
    let mut b = Vec::with_capacity(s.len());
    for p in &pieces {
        b.extend_from_slice(&p.text);
        if p.semi {
            b.push(b';');
        }
    }
    b
}

/// rewriteDecl applies value transforms to a declaration beside nested rules.
fn rewrite_decl(head: &[u8], ctx: MinCtx) -> Vec<u8> {
    let t = trim_space(head);
    if t.is_empty() || t.starts_with(b"@") {
        return head.to_vec();
    }
    let Some(colon) = decl_colon(head) else {
        return head.to_vec();
    };
    let prop = trim_space(&head[..colon]);
    if prop.is_empty() {
        return head.to_vec();
    }
    let val = trim_space(&head[colon + 1..]);
    let mut out = prop.to_vec();
    out.push(b':');
    out.extend_from_slice(&minify_value(prop, val, ctx));
    out
}

fn minify_leaf(items: &[CssItem<'_>], ctx: MinCtx) -> Vec<u8> {
    enum Seg<'a> {
        Text(&'a [u8]),
        Decl(usize),
    }
    let mut segs = Vec::new();
    let mut decls: Vec<DeclInfo> = Vec::new();
    for it in items {
        let t = trim_space(it.head);
        if t.is_empty() {
            continue;
        }
        if !t.starts_with(b"@") {
            let (prop, val, ok) = parse_decl(t);
            if ok && !prop.is_empty() {
                let key = decl_key(prop);
                let val = minify_value(prop, val, ctx);
                segs.push(Seg::Decl(decls.len()));
                decls.push(DeclInfo { key, val });
                continue;
            }
        }
        segs.push(Seg::Text(t));
    }
    let drop = plan_drops(&decls, ctx);
    let mut b = Vec::new();
    let mut first = true;
    for sg in &segs {
        if let Seg::Decl(k) = sg
            && drop[*k]
        {
            continue;
        }
        if !first {
            b.push(b';');
        }
        first = false;
        match sg {
            Seg::Decl(k) => {
                b.extend_from_slice(&decls[*k].key);
                b.push(b':');
                b.extend_from_slice(&decls[*k].val);
            }
            Seg::Text(t) => b.extend_from_slice(t),
        }
    }
    b
}

/// canDropEmpty: whether an empty block can be removed.
fn can_drop_empty(head: &[u8]) -> bool {
    if !trim_space(head).starts_with(b"@") {
        return true;
    }
    matches!(
        prelude_at_name(head).as_slice(),
        b"media"
            | b"supports"
            | b"container"
            | b"scope"
            | b"starting-style"
            | b"font-face"
            | b"page"
            | b"document"
    )
}

/// Minify on bytes.
pub fn minify_bytes(css: &[u8]) -> Vec<u8> {
    let mut p = LiteralProtector::default();
    let cleaned = replace(css, b"\x00", "\u{FFFD}".as_bytes(), None);
    let mut cur = collapse_css(&p.protect(&cleaned));
    for _ in 0..4 {
        let next = minify_items(&cur, MinCtx::default(), true);
        if next == cur {
            break;
        }
        cur = next;
    }
    trim_space(&p.restore(&cur)).to_vec()
}

/// Minify compacts a stylesheet. Value-level transforms run only on
/// declaration values; selectors, at-rule preludes, names and custom property
/// values are never rewritten.
pub fn minify(css: &str) -> String {
    into_string(minify_bytes(css.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Go TestRestoreCSSMarkers.
    #[test]
    fn restore_css_markers() {
        let mut p = LiteralProtector::default();
        for i in 0..1200 {
            p.add(format!("'keep {i}  spaces'").as_bytes());
        }
        let mut s = p.token(1199);
        s.extend(p.token(20));
        s.extend_from_slice(b"URL");
        s.extend(p.token(20));
        s.extend(p.token(0));
        assert_eq!(
            p.restore(&s),
            b"'keep 1199  spaces''keep 20  spaces'URL'keep 20  spaces''keep 0  spaces'"
        );
    }
}
