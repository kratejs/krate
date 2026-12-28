//! Go `css_tighten.go`: removal of optional spaces in selectors, at-rule
//! preludes and declaration values.

// Mirrors the Go control flow case by case, so nested ifs stay as in Go.
#![allow(clippy::collapsible_match, clippy::collapsible_if)]
use crate::dedupe::{prelude_at_name, strip_vendor_prefix};
use crate::goutil::{contains, find_byte, to_lower, trim_space};
use crate::scan::is_ident_byte;

const SELECTOR_ARG_FUNCS: &[&[u8]] = &[b"is", b"where", b"not", b"has", b"matches", b"any"];

fn trim_out_from(b: &mut Vec<u8>, start: usize) {
    while b.len() > start && b.last() == Some(&b' ') {
        b.pop();
    }
}

fn trim_out(b: &mut Vec<u8>) {
    trim_out_from(b, 0);
}

fn skip_spaces(s: &[u8], mut i: usize) -> usize {
    while i < s.len() && s[i] == b' ' {
        i += 1;
    }
    i
}

/// tightenSelector removes the optional spaces of a selector list.
pub fn tighten_selector(sel: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(sel.len());
    tighten_selector_into(sel, &mut b);
    b
}

/// Appends the tightened selector list into `b`.
pub fn tighten_selector_into(sel: &[u8], b: &mut Vec<u8>) {
    let sel = trim_space(sel);
    let start = b.len();
    let n = sel.len();
    let mut stack: Vec<bool> = Vec::new();
    let mut allow = true;
    let mut bracket = 0i64;
    let mut pending: &[u8] = b"";
    let mut i = 0;
    while i < n {
        let c = sel[i];
        if c == b'\\' {
            b.push(c);
            if i + 1 < n {
                b.push(sel[i + 1]);
            }
            i += 2;
            pending = b"";
        } else if c == b'[' {
            bracket += 1;
            b.push(c);
            i += 1;
        } else if c == b']' {
            if bracket > 0 {
                bracket -= 1;
            }
            b.push(c);
            i += 1;
        } else if bracket > 0 {
            b.push(c);
            i += 1;
        } else if c == b'(' {
            stack.push(allow);
            allow = allow && SELECTOR_ARG_FUNCS.contains(&strip_vendor_prefix(&to_lower(pending)));
            b.push(c);
            i = skip_spaces(sel, i + 1);
            pending = b"";
        } else if c == b')' {
            trim_out_from(b, start);
            if let Some(a) = stack.pop() {
                allow = a;
            }
            b.push(c);
            i += 1;
            pending = b"";
        } else if c == b',' || ((c == b'>' || c == b'+' || c == b'~') && allow) {
            trim_out_from(b, start);
            b.push(c);
            i = skip_spaces(sel, i + 1);
            pending = b"";
        } else if is_ident_byte(c) || c == b'-' {
            let mut j = i;
            while j < n && (is_ident_byte(sel[j]) || sel[j] == b'-') {
                j += 1;
            }
            b.extend_from_slice(&sel[i..j]);
            pending = &sel[i..j];
            i = j;
        } else {
            b.push(c);
            i += 1;
            pending = b"";
        }
    }
}

/// tightenAtPrelude removes optional spaces from @media, @supports,
/// @container and @layer preludes.
pub fn tighten_at_prelude(head: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(head.len());
    tighten_at_prelude_into(head, &mut b);
    b
}

/// Appends the tightened at-rule prelude into `b`.
pub fn tighten_at_prelude_into(head: &[u8], b: &mut Vec<u8>) {
    let head = trim_space(head);
    match prelude_at_name(head).as_ref() {
        b"media" | b"supports" | b"container" | b"layer" => {}
        _ => {
            b.extend_from_slice(head);
            return;
        }
    }
    if contains(head, b"selector(") || contains(head, b"style(") {
        b.extend_from_slice(head);
        return;
    }
    let start = b.len();
    let n = head.len();
    let mut depth = 0i64;
    let mut i = 0;
    while i < n {
        let c = head[i];
        match c {
            b'\\' => {
                b.push(c);
                if i + 1 < n {
                    b.push(head[i + 1]);
                }
                i += 2;
            }
            b'(' => {
                depth += 1;
                b.push(c);
                i = skip_spaces(head, i + 1);
            }
            b')' => {
                if depth > 0 {
                    depth -= 1;
                }
                trim_out_from(b, start);
                b.push(c);
                i += 1;
            }
            b',' => {
                trim_out_from(b, start);
                b.push(c);
                i = skip_spaces(head, i + 1);
            }
            b':' if depth > 0 => {
                trim_out_from(b, start);
                b.push(c);
                i = skip_spaces(head, i + 1);
            }
            _ => {
                b.push(c);
                i += 1;
            }
        }
    }
}

/// tightenHead minifies an at-rule prelude or a selector list.
pub fn tighten_head(head: &[u8]) -> Vec<u8> {
    if trim_space(head).starts_with(b"@") {
        return tighten_at_prelude(head);
    }
    tighten_selector(head)
}

/// Appends the tightened at-rule prelude or selector list into `b`.
pub fn tighten_head_into(head: &[u8], b: &mut Vec<u8>) {
    if trim_space(head).starts_with(b"@") {
        tighten_at_prelude_into(head, b);
    } else {
        tighten_selector_into(head, b);
    }
}

/// tightenValueSpaces removes optional spaces from a declaration value.
pub fn tighten_value_spaces(val: &[u8]) -> Vec<u8> {
    if !val.iter().any(|c| b", ()!".contains(c)) {
        return val.to_vec();
    }
    let mut b = Vec::with_capacity(val.len());
    let n = val.len();
    let mut i = 0;
    while i < n {
        let c = val[i];
        match c {
            b'\\' => {
                b.push(c);
                if i + 1 < n {
                    b.push(val[i + 1]);
                }
                i += 2;
            }
            0 => {
                let end = match find_byte(&val[i + 1..], 0) {
                    Some(j) => i + 1 + j + 1,
                    None => n,
                };
                b.extend_from_slice(&val[i..end]);
                i = end;
            }
            b'(' => {
                b.push(c);
                i = skip_spaces(val, i + 1);
            }
            b')' => {
                trim_out(&mut b);
                b.push(c);
                i += 1;
            }
            b',' | b'!' => {
                trim_out(&mut b);
                b.push(c);
                i = skip_spaces(val, i + 1);
            }
            _ => {
                b.push(c);
                i += 1;
            }
        }
    }
    b
}
