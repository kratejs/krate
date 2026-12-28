//! Go `compat.go` (sentinel @supports block removal and unwrapping) and
//! `css_chunk.go` (`SplitCSSRules`).

// Mirrors the Go control flow case by case, so nested ifs stay as in Go.
#![allow(clippy::collapsible_match, clippy::collapsible_if)]
use crate::goutil::{find, into_string, rfind_byte, trim_space};
use crate::scan::{css_skip_string, skip_css_comment, skip_css_string};

struct PrefixBlock {
    start: usize,
    content_start: usize,
    close: usize,
}

fn find_prefix_block(s: &[u8], prefix: &[u8], from: usize) -> Option<PrefixBlock> {
    let idx = find(&s[from..], prefix)?;
    let start = from + idx;
    let content_start = start + prefix.len();
    let brace = rfind_byte(prefix, b'{')?;
    let mut depth = 0i64;
    let mut i = start + brace;
    while i < s.len() {
        match s[i] {
            b'\\' => {
                i += 2;
                continue;
            }
            b'"' | b'\'' => {
                i = skip_css_string(s, i);
                continue;
            }
            b'/' => {
                if i + 1 < s.len() && s[i + 1] == b'*' {
                    i = skip_css_comment(s, i);
                    continue;
                }
            }
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(PrefixBlock {
                        start,
                        content_start,
                        close: i + 1,
                    });
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// RemoveAtRuleBlock on bytes.
pub fn remove_at_rule_block_bytes(s: &[u8], prefix: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(s.len());
    let mut pos = 0;
    while let Some(blk) = find_prefix_block(s, prefix, pos) {
        b.extend_from_slice(&s[pos..blk.start]);
        pos = blk.close;
    }
    b.extend_from_slice(&s[pos..]);
    b
}

/// RemoveAtRuleBlock removes every `prefix ... }` block (prefix ends just
/// after the opening brace), brace-balanced and string/comment-aware.
pub fn remove_at_rule_block(s: &str, prefix: &str) -> String {
    into_string(remove_at_rule_block_bytes(s.as_bytes(), prefix.as_bytes()))
}

/// UnwrapAtRuleBlock on bytes.
pub fn unwrap_at_rule_block_bytes(s: &[u8], prefix: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(s.len());
    let mut pos = 0;
    while let Some(blk) = find_prefix_block(s, prefix, pos) {
        b.extend_from_slice(&s[pos..blk.start]);
        b.extend_from_slice(&s[blk.content_start..blk.close - 1]);
        pos = blk.close;
    }
    b.extend_from_slice(&s[pos..]);
    b
}

/// UnwrapAtRuleBlock replaces every `prefix ... }` block with its content.
pub fn unwrap_at_rule_block(s: &str, prefix: &str) -> String {
    into_string(unwrap_at_rule_block_bytes(s.as_bytes(), prefix.as_bytes()))
}

/// SplitCSSRules on bytes.
pub fn split_css_rules_bytes(css: &[u8]) -> Vec<Vec<u8>> {
    let mut rules = Vec::new();
    let n = css.len();
    let (mut i, mut start, mut depth) = (0usize, 0usize, 0i64);
    while i < n {
        let c = css[i];
        if c == b'\\' {
            i += 2;
        } else if c == b'/' && i + 1 < n && css[i + 1] == b'*' {
            match find(&css[i + 2..], b"*/") {
                None => i = n,
                Some(j) => i += 2 + j + 2,
            }
        } else if c == b'"' || c == b'\'' {
            i = css_skip_string(css, i);
        } else if c == b'{' {
            depth += 1;
            i += 1;
        } else if c == b'}' {
            depth -= 1;
            i += 1;
            if depth == 0 {
                let r = trim_space(&css[start..i]);
                if !r.is_empty() {
                    rules.push(r.to_vec());
                }
                start = i;
            }
        } else {
            i += 1;
        }
    }
    let r = trim_space(&css[start.min(n)..]);
    if !r.is_empty() {
        rules.push(r.to_vec());
    }
    rules
}

/// SplitCSSRules splits a stylesheet into top-level rule units; nested
/// at-rules are kept whole and strings and comments are honoured.
pub fn split_css_rules(css: &str) -> Vec<String> {
    split_css_rules_bytes(css.as_bytes())
        .into_iter()
        .map(into_string)
        .collect()
}
