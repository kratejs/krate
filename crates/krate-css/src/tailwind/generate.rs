//! The generator (Go TailwindGenerator in tailwind.go) and `@apply`
//! expansion (Go tailwind_apply.go).

use std::collections::{HashMap, HashSet};

use super::config::TailwindConfig;
use super::cssparse::{is_css_space, match_css_block, skip_css_comment, skip_css_string};
use super::gostr::{StrSet, fields};
use super::keyframes::TwUsage;
use super::legacy::{add_important, selector_suffix};
use super::theme::{TailwindTheme, default_tailwind_theme};
use super::util::{escape_class, nested_at_rule, split_decls, unsafe_rule_reason};
use super::variant::{class_to_rule_in, parse_variants};

/// Generation state over a borrowed theme. Go creates throwaway generators
/// that share the theme's maps; this borrows the theme instead.
pub struct Gen<'a> {
    pub(super) stack: &'a [&'a str],
    pub theme: &'a TailwindTheme,
    pub strict: bool,
    pub unknown: Vec<String>,
    pub dropped: Vec<String>,
    pub usage: TwUsage,
}

impl<'a> Gen<'a> {
    pub fn new(theme: &'a TailwindTheme) -> Self {
        Gen {
            stack: &[],
            theme,
            strict: false,
            unknown: Vec::new(),
            dropped: Vec::new(),
            usage: TwUsage::default(),
        }
    }

    /// Generate produces CSS for a set of class names.
    pub fn generate<S: AsRef<str>>(&mut self, classes: impl IntoIterator<Item = S>) -> String {
        self.usage.reset();
        let mut seen: HashSet<String> = HashSet::new();
        let mut rules: Vec<(String, String)> = Vec::new();
        let mut any = false;
        for cls in classes {
            any = true;
            for c in fields(cls.as_ref()) {
                if c.is_empty() || seen.contains(c) {
                    continue;
                }
                seen.insert(c.to_string());
                let (text, key) = class_to_rule_in(c, self.theme, self.stack);
                if text.is_empty() {
                    if self.strict {
                        self.unknown.push(c.to_string());
                    }
                    continue;
                }
                let why = unsafe_rule_reason(&text);
                if !why.is_empty() {
                    self.dropped.push(format!("{c}: {why}"));
                    continue;
                }
                self.usage.record(&text, self.theme);
                rules.push((key, text));
            }
        }
        if !any || rules.is_empty() {
            return String::new();
        }
        rules.sort();
        let total: usize = rules.iter().map(|(_, t)| t.len() + 1).sum();
        let mut b = String::with_capacity(total);
        for (_, t) in rules {
            b.push_str(&t);
            b.push('\n');
        }
        b
    }

    /// ExpandApply expands `@apply` directives in user CSS.
    pub fn expand_apply(&mut self, css_text: &str) -> (String, Vec<String>) {
        if !css_text.contains("@apply") {
            return (css_text.to_string(), Vec::new());
        }
        let s = css_text;
        let b = s.as_bytes();
        let mut out = String::with_capacity(s.len());
        let mut unresolved = Vec::new();
        let mut seen = HashSet::new();
        let mut pending: Vec<Vec<String>> = Vec::new();
        let mut i = 0;
        let mut copy_start = 0;
        while i < b.len() {
            let c = b[i];
            if c == b'/' && i + 1 < b.len() && b[i + 1] == b'*' {
                out.push_str(&s[copy_start..i]);
                let end = skip_css_comment(s, i);
                out.push_str(&s[i..end]);
                i = end;
                copy_start = i;
                continue;
            }
            if c == b'"' || c == b'\'' {
                out.push_str(&s[copy_start..i]);
                let end = skip_css_string(s, i);
                out.push_str(&s[i..end]);
                i = end;
                copy_start = i;
                continue;
            }
            if c == b'@'
                && s[i..].starts_with("@apply")
                && i + 6 < b.len()
                && is_css_space(b[i + 6])
            {
                out.push_str(&s[copy_start..i]);
                let end = apply_end(s, i);
                let body = &s[i + "@apply".len()..end];
                let utils: Vec<String> = fields(body).into_iter().map(str::to_string).collect();
                let (decls, nested, bad) = self.apply_rules(&utils);
                for u in bad {
                    if seen.insert(u.clone()) {
                        unresolved.push(u);
                    }
                }
                out.push_str(&decls);
                if !nested.is_empty() {
                    if let Some(last) = pending.last_mut() {
                        last.push(nested);
                    } else {
                        out.push(' ');
                        out.push_str(&nested);
                    }
                }
                i = end;
                if i < b.len() && b[i] == b';' {
                    i += 1;
                }
                copy_start = i;
                continue;
            }
            if c == b'{' {
                pending.push(Vec::new());
            } else if c == b'}' && !pending.is_empty() {
                let rules = pending.pop().unwrap_or_default();
                if !rules.is_empty() {
                    out.push_str(&s[copy_start..i]);
                    let t = out.trim_end_matches([' ', '\t', '\r', '\n']);
                    if let Some(&l) = t.as_bytes().last()
                        && !b";{}".contains(&l)
                    {
                        out.push(';');
                    }
                    out.push(' ');
                    out.push_str(&rules.join(" "));
                    out.push(' ');
                    copy_start = i;
                }
            }
            i += utf8_len(c);
        }
        out.push_str(&s[copy_start..]);
        (out, unresolved)
    }

    /// applyRules resolves utilities through the generator.
    pub fn apply_rules(&mut self, utils: &[String]) -> (String, String, Vec<String>) {
        let mut important = false;
        let mut plain: Vec<&String> = Vec::new();
        for u in utils {
            if u == "!important" {
                important = true;
                continue;
            }
            plain.push(u);
        }
        let mut unresolved = Vec::new();
        let mut want: HashMap<String, &String> = HashMap::new();
        let mut set: StrSet = StrSet::new();
        let mut nested = Vec::new();
        for u in &plain {
            let (variants, base) = parse_variants(u);
            if !variants.is_empty()
                || !selector_suffix(base.strip_prefix('!').unwrap_or(base)).is_empty()
            {
                match self.nested_apply_rules(u, important) {
                    Some(r) => nested.push(r),
                    None => unresolved.push((*u).clone()),
                }
                continue;
            }
            set.insert((*u).clone());
            want.insert(format!(".{}", escape_class(u)), u);
        }
        if set.is_empty() {
            return (String::new(), nested.join(" "), unresolved);
        }
        let text = self.generate(set.iter());
        let mut got: StrSet = StrSet::new();
        let mut decls = Vec::new();
        for (selector, body) in top_level_rules(&text) {
            let Some(util) = want.get(selector) else {
                continue;
            };
            let body = body.trim();
            if body.is_empty() || !declarations_only(body) {
                continue;
            }
            got.insert((*util).clone());
            if important {
                decls.push(add_important(body));
            } else {
                decls.push(body.to_string());
            }
        }
        for u in &plain {
            if set.contains(*u) && !got.contains(*u) {
                match self.nested_apply_rules(u, important) {
                    Some(r) => nested.push(r),
                    None => unresolved.push((*u).clone()),
                }
            }
        }
        (decls.join(" "), nested.join(" "), unresolved)
    }

    fn nested_apply_rules(&mut self, util: &str, important: bool) -> Option<String> {
        let text = self.generate([util]);
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        let (out, ok) = nest_generated_rules(text, &format!(".{}", escape_class(util)), important);
        if !ok || out.is_empty() {
            return None;
        }
        Some(out)
    }
}

fn utf8_len(c: u8) -> usize {
    match c {
        0xf0..=0xff => 4,
        0xe0..=0xef => 3,
        0xc0..=0xdf => 2,
        _ => 1,
    }
}

fn apply_end(s: &str, start: usize) -> usize {
    let b = s.as_bytes();
    let mut depth = 0;
    let mut i = start;
    while i < b.len() {
        match b[i] {
            b'(' | b'[' => depth += 1,
            b')' | b']' => {
                if depth > 0 {
                    depth -= 1;
                }
            }
            b';' | b'}' => {
                if depth == 0 {
                    return i;
                }
            }
            b'"' | b'\'' => {
                i = super::cssparse::skip_css_string_raw(s, i) - 1;
            }
            _ => {}
        }
        i += 1;
    }
    b.len()
}

fn nest_generated_rules(text: &str, class_sel: &str, important: bool) -> (String, bool) {
    let mut b = String::new();
    let mut found = false;
    let mut i = 0;
    while i < text.len() {
        let Some(open) = text[i..].find('{') else {
            break;
        };
        let open = open + i;
        let Some(end) = match_css_block(text, open) else {
            return (String::new(), false);
        };
        let head = text[i..open].trim();
        let mut body = &text[open + 1..end];
        i = end + 1;
        if head.starts_with('@') {
            let (inner, ok) = nest_generated_rules(body, class_sel, important);
            if !ok {
                return (String::new(), false);
            }
            if !inner.is_empty() {
                b.push_str(&format!("{head}{{{inner}}}"));
                found = true;
            }
            continue;
        }
        if !head.contains(class_sel) {
            return (String::new(), false);
        }
        let sel = head.replace(class_sel, "&");
        body = body.trim();
        let body = if important && !body.contains('{') {
            add_important(body)
        } else {
            body.to_string()
        };
        b.push_str(&format!("{sel}{{{body}}}"));
        found = true;
    }
    (b, found)
}

fn declarations_only(body: &str) -> bool {
    for d in split_decls(body) {
        let d = d.trim();
        if !d.contains('{') {
            continue;
        }
        match nested_at_rule(d) {
            Some((_, inner)) if !inner.contains('{') => {}
            _ => return false,
        }
    }
    true
}

/// topLevelRules splits generator output into its top-level rules.
pub fn top_level_rules(text: &str) -> Vec<(&str, &str)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < text.len() {
        let Some(open) = text[i..].find('{') else {
            break;
        };
        let open = open + i;
        let Some(end) = match_css_block(text, open) else {
            break;
        };
        out.push((text[i..open].trim(), &text[open + 1..end]));
        i = end + 1;
    }
    out
}

/// TailwindGenerator converts class names to CSS rules.
#[derive(Clone, Debug)]
pub struct TailwindGenerator {
    pub theme: TailwindTheme,
    /// Collect classes that produced no rule.
    pub strict: bool,
    pub unknown: Vec<String>,
    /// Classes whose rule was rejected as unsafe, as "class: reason".
    pub dropped: Vec<String>,
    usage: TwUsage,
}

impl Default for TailwindGenerator {
    fn default() -> Self {
        Self::new()
    }
}

impl TailwindGenerator {
    /// NewTailwindGenerator creates a generator with the default theme.
    pub fn new() -> Self {
        TailwindGenerator {
            theme: default_tailwind_theme(),
            strict: false,
            unknown: Vec::new(),
            dropped: Vec::new(),
            usage: TwUsage::default(),
        }
    }

    fn run<R>(&mut self, f: impl FnOnce(&mut Gen<'_>) -> R) -> R {
        let mut g = Gen {
            stack: &[],
            theme: &self.theme,
            strict: self.strict,
            unknown: std::mem::take(&mut self.unknown),
            dropped: std::mem::take(&mut self.dropped),
            usage: std::mem::take(&mut self.usage),
        };
        let r = f(&mut g);
        self.unknown = g.unknown;
        self.dropped = g.dropped;
        self.usage = g.usage;
        r
    }

    /// Generate produces CSS for the given set of class names.
    pub fn generate<S: AsRef<str>>(&mut self, classes: impl IntoIterator<Item = S>) -> String {
        self.run(|g| g.generate(classes))
    }

    /// ExpandApply expands `@apply` through this generator.
    pub fn expand_apply(&mut self, css_text: &str) -> (String, Vec<String>) {
        self.run(|g| g.expand_apply(css_text))
    }

    /// KeyframesCSS returns the @keyframes and @property blocks the last
    /// Generate output needs.
    pub fn keyframes_css(&self) -> String {
        self.usage.keyframes_css(&self.theme)
    }

    /// MergeConfig merges a TailwindConfig into the generator's theme.
    pub fn merge_config(&mut self, cfg: Option<&TailwindConfig>) {
        let Some(cfg) = cfg else { return };
        let mut merged = TailwindConfig {
            theme: std::mem::take(&mut self.theme),
            ..Default::default()
        };
        super::config::merge_tailwind_config(&mut merged, Some(cfg));
        self.theme = merged.theme;
    }
}

/// The package-level ExpandApply.
pub fn expand_apply(css_text: &str, theme: TailwindTheme) -> (String, Vec<String>) {
    let mut g = TailwindGenerator::new();
    g.theme = theme;
    g.expand_apply(css_text)
}
