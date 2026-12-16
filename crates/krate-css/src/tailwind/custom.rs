//! Custom utilities (`@utility`), Go tailwind_custom.go.

use std::sync::LazyLock;

use regex::Regex;

use super::cssparse::{CssNode, is_css_space, match_paren, split_css_nodes};
use super::generate::Gen;
use super::gostr::{StrSet, fields};
use super::legacy::valid_css_value;
use super::theme::{TailwindTheme, theme_var_value};
use super::util::{
    infer_data_type, is_canon_int, is_canon_number, is_tw_data_type, normalize_arbitrary,
    split_top_level_commas, top_level_split,
};
use super::v4_type::DEFAULT_TRACKING;
use super::variant::resolve_variant;

/// The value or the modifier part of a class matched against a functional
/// utility.
#[derive(Clone, Debug, Default)]
pub struct UtilArg {
    pub arbitrary: bool,
    pub value: String,
    pub hint: String,
    pub fraction: String,
}

static UTIL_HINT_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z][a-z-]*$").unwrap());
static UTIL_STAR_RUN_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:-\*){2,}").unwrap());
static UTIL_RATIO_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([0-9]+)[\t\n\f\r ]*/[\t\n\f\r ]*([0-9]+)$").unwrap());

fn parse_util_arg(seg: &str, is_value: bool) -> Option<UtilArg> {
    if seg.is_empty() {
        return None;
    }
    let b = seg.as_bytes();
    let mut inner: &str;
    if b[0] == b'[' && b[b.len() - 1] == b']' && b.len() >= 2 {
        inner = &seg[1..seg.len() - 1];
    } else if b[0] == b'(' && b[b.len() - 1] == b')' && b.len() >= 2 {
        inner = &seg[1..seg.len() - 1];
        let mut hint = "";
        if let Some(i) = inner.find(':')
            && i > 0
            && is_value
        {
            hint = &inner[..i];
            inner = &inner[i + 1..];
        }
        if !inner.starts_with("--") || super::gostr::contains_any(inner, "[]()") {
            return None;
        }
        if !hint.is_empty() && !UTIL_HINT_RE.is_match(hint) {
            return None;
        }
        return Some(UtilArg {
            arbitrary: true,
            value: format!("var({inner})"),
            hint: hint.to_string(),
            fraction: String::new(),
        });
    } else {
        if super::gostr::contains_any(seg, "[]()") {
            return None;
        }
        return Some(UtilArg {
            value: seg.to_string(),
            ..Default::default()
        });
    }
    if inner.trim().is_empty() {
        return None;
    }
    let mut a = UtilArg {
        arbitrary: true,
        ..Default::default()
    };
    if let Some(i) = inner.find(':')
        && i > 0
        && is_value
        && UTIL_HINT_RE.is_match(&inner[..i])
    {
        a.hint = inner[..i].to_string();
        inner = &inner[i + 1..];
    }
    a.value = normalize_arbitrary(inner);
    Some(a)
}

fn parse_util_args(rest: &str) -> Option<(Option<UtilArg>, Option<UtilArg>)> {
    let segs = top_level_split(rest, b'/');
    if segs.len() > 2 {
        return None;
    }
    let mut value = None;
    let mut modifier = None;
    if !segs[0].is_empty() {
        value = Some(parse_util_arg(segs[0], true)?);
    }
    if segs.len() == 2 {
        let m = parse_util_arg(segs[1], false)?;
        if let Some(v) = value.as_mut()
            && !v.arbitrary
            && !m.arbitrary
        {
            v.fraction = format!("{}/{}", segs[0], segs[1]);
        }
        modifier = Some(m);
    }
    Some((value, modifier))
}

struct StackGuard<'a>(&'a TailwindTheme);

impl Drop for StackGuard<'_> {
    fn drop(&mut self) {
        self.0.util_stack.borrow_mut().pop();
    }
}

/// customUtility resolves base against the project's `@utility` blocks.
pub fn custom_utility(base: &str, important: bool, theme: &TailwindTheme) -> Option<String> {
    {
        let st = theme.util_stack.borrow();
        if st.len() > 8
            || (theme.custom_utilities.is_empty() && theme.functional_utilities.is_empty())
        {
            return None;
        }
        if st.iter().any(|o| o == base) {
            return None;
        }
    }
    theme.util_stack.borrow_mut().push(base.to_string());
    let _guard = StackGuard(theme);
    if let Some(body) = theme.custom_utilities.get(base) {
        let mut c = UtilityCtx::new(theme, important, false, None, None);
        let css = c.render(body);
        if !css.is_empty() {
            return Some(css);
        }
    }
    let mut prefixes: Vec<&String> = theme
        .functional_utilities
        .keys()
        .filter(|p| {
            base == p.as_str()
                || base.starts_with(&format!("{p}-"))
                || base.starts_with(&format!("{p}/"))
        })
        .collect();
    prefixes.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    for p in prefixes {
        let rest = &base[p.len()..];
        let rest = rest.strip_prefix('-').unwrap_or(rest);
        let Some((value, modifier)) = parse_util_args(rest) else {
            continue;
        };
        let mut c = UtilityCtx::new(theme, important, true, value, modifier);
        let css = c.render(&theme.functional_utilities[p]);
        if !css.is_empty() {
            return Some(css);
        }
    }
    None
}

/// customUtilityRoots lists the hyphen-free names of the project's own
/// utilities.
pub fn custom_utility_roots(theme: &TailwindTheme) -> StrSet {
    let mut out = StrSet::new();
    for m in [&theme.custom_utilities, &theme.functional_utilities] {
        for name in m.keys() {
            if !name.contains('-') {
                out.insert(name.clone());
            }
        }
    }
    out
}

struct UtilityCtx<'a> {
    theme: &'a TailwindTheme,
    important: bool,
    functional: bool,
    value: Option<UtilArg>,
    modifier: Option<UtilArg>,
    used_value: bool,
    got_value: bool,
    got_modifier: bool,
    ratio: bool,
}

#[derive(Clone, Debug, Default)]
struct OutNode {
    decl: String,
    prelude: String,
    kids: Vec<OutNode>,
    non_ratio: bool,
}

impl<'a> UtilityCtx<'a> {
    fn new(
        theme: &'a TailwindTheme,
        important: bool,
        functional: bool,
        value: Option<UtilArg>,
        modifier: Option<UtilArg>,
    ) -> Self {
        UtilityCtx {
            theme,
            important,
            functional,
            value,
            modifier,
            used_value: false,
            got_value: false,
            got_modifier: false,
            ratio: false,
        }
    }

    fn render(&mut self, body: &str) -> String {
        let mut nodes = self.build(&split_css_nodes(body));
        if self.functional {
            let has_mod = self.modifier.is_some();
            if !self.used_value || !self.got_value {
                return String::new();
            }
            if self.ratio && self.got_modifier {
                return String::new();
            }
            if has_mod && !self.ratio && !self.got_modifier {
                return String::new();
            }
        }
        if self.ratio {
            nodes = prune_non_ratio(nodes);
        }
        serialize_out(&nodes)
    }

    fn build(&mut self, nodes: &[CssNode]) -> Vec<OutNode> {
        let mut out = Vec::new();
        for n in nodes {
            if !n.block && n.text.starts_with('@') {
                out.extend(self.statement(&n.text));
            } else if !n.block {
                let Some((name, val)) = n.text.split_once(':') else {
                    continue;
                };
                let (name, val) = (name.trim(), val.trim());
                if name.is_empty() || val.is_empty() {
                    continue;
                }
                if let Some(d) = self.declaration(name, val) {
                    out.push(d);
                }
            } else if n.prelude.starts_with("@variant")
                && (n.prelude.len() == "@variant".len()
                    || n.prelude.as_bytes()["@variant".len()] == b' ')
            {
                let names = n.prelude["@variant".len()..].trim().to_string();
                out.extend(self.variant_block(&names, &n.body));
            } else if n.prelude == "&" {
                out.extend(self.build(&split_css_nodes(&n.body)));
            } else {
                let kids = self.build(&split_css_nodes(&n.body));
                if !kids.is_empty() {
                    out.push(OutNode {
                        prelude: fields(&n.prelude).join(" "),
                        kids,
                        ..Default::default()
                    });
                }
            }
        }
        out
    }

    fn declaration(&mut self, name: &str, val: &str) -> Option<OutNode> {
        let mut non_ratio = false;
        let mut val = val.to_string();
        if val.contains("--value(") || val.contains("--modifier(") || val.contains("--spacing(") {
            let (v, nr) = self.resolve_calls(&val)?;
            val = v;
            non_ratio = nr;
        }
        if !valid_utility_decl(name, &val) {
            return None;
        }
        let mut decl = format!("{name}: {val}");
        if self.important && !val.ends_with("!important") {
            decl.push_str(" !important");
        }
        Some(OutNode {
            decl,
            non_ratio,
            ..Default::default()
        })
    }

    fn statement(&mut self, text: &str) -> Vec<OutNode> {
        let Some(rest) = text.strip_prefix("@apply") else {
            return Vec::new();
        };
        if !rest.is_empty() && !is_css_space(rest.as_bytes()[0]) {
            return Vec::new();
        }
        let mut g = Gen::new(self.theme);
        let utils: Vec<String> = fields(rest).into_iter().map(str::to_string).collect();
        let (decls, nested, _) = g.apply_rules(&utils);
        self.build(&split_css_nodes(&format!("{decls} {nested}")))
    }

    fn variant_block(&mut self, names: &str, body: &str) -> Vec<OutNode> {
        let inner = self.build(&split_css_nodes(body));
        if inner.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for name in top_level_split(names, b',') {
            let Some(v) = resolve_variant(name.trim(), self.theme) else {
                continue;
            };
            let arms = if v.alts.is_empty() { vec![v] } else { v.alts };
            for a in arms {
                let mut kids = inner.clone();
                for at in a.ats.iter().rev() {
                    kids = vec![OutNode {
                        prelude: at.clone(),
                        kids,
                        ..Default::default()
                    }];
                }
                if !a.sel.is_empty() && a.sel != "&" {
                    kids = vec![OutNode {
                        prelude: a.sel.clone(),
                        kids,
                        ..Default::default()
                    }];
                }
                out.extend(kids);
            }
        }
        out
    }

    fn resolve_calls(&mut self, text: &str) -> Option<(String, bool)> {
        let mut text = text.to_string();
        let mut non_ratio = false;
        loop {
            let Some((start, name)) = next_utility_call(&text) else {
                return Some((text, non_ratio));
            };
            let open = start + name.len();
            let end = match_paren(&text, open)?;
            let inner = text[open + 1..end].to_string();
            let repl = match name {
                "--spacing" => {
                    let (arg, nr) = self.resolve_calls(&inner)?;
                    non_ratio = non_ratio || nr;
                    let arg = arg.trim();
                    match super::util::spacing_multiple(arg, self.theme) {
                        Some(v) => v,
                        None => format!("calc(var(--spacing, 0.25rem) * {arg})"),
                    }
                }
                "--value" => {
                    self.used_value = true;
                    let e = self.value.clone();
                    let (v, ratio) = self.pick(&inner, e.as_ref(), true)?;
                    self.got_value = true;
                    if ratio {
                        self.ratio = true;
                    } else {
                        non_ratio = true;
                    }
                    v
                }
                _ => {
                    let e = self.modifier.clone();
                    let (v, _) = self.pick(&inner, e.as_ref(), false)?;
                    self.got_modifier = true;
                    v
                }
            };
            text = format!("{}{repl}{}", &text[..start], &text[end + 1..]);
        }
    }

    fn pick(&self, args: &str, e: Option<&UtilArg>, _is_value: bool) -> Option<(String, bool)> {
        let list = split_top_level_commas(args);
        let Some(e) = e else {
            for a in &list {
                if let Some(def) = a.strip_prefix("--default(")
                    && def.ends_with(')')
                {
                    return Some((def[..def.len() - 1].trim().to_string(), false));
                }
            }
            return None;
        };
        for a in &list {
            if a.starts_with("--default(") {
                continue;
            }
            let ab = a.as_bytes();
            let quoted =
                ab.len() >= 2 && (ab[0] == b'"' || ab[0] == b'\'') && ab[ab.len() - 1] == ab[0];
            let mut a = a.clone();
            if !quoted {
                a = fields(&a.replace("\\*", "*")).join("");
                a = UTIL_STAR_RUN_RE.replace_all(&a, "-*").into_owned();
                if a.starts_with("--") && !a.contains('(') && !a.contains("-*") {
                    a.push_str("-*");
                }
            }
            if quoted {
                if !e.arbitrary && e.value == a[1..a.len() - 1] {
                    return Some((e.value.clone(), false));
                }
            } else if a.starts_with("--") {
                if let Some(ns) = a.strip_suffix('*')
                    && !e.arbitrary
                    && let Some(v) = utility_theme_var(
                        self.theme,
                        &format!("{}{}", ns.strip_prefix("--").unwrap_or(ns), e.value),
                    )
                {
                    return Some((v, false));
                }
            } else if a == "[*]" && e.arbitrary {
                return Some((e.value.clone(), false));
            } else if a.len() > 2 && a.starts_with('[') && a.ends_with(']') && e.arbitrary {
                let typ = &a[1..a.len() - 1];
                if !e.hint.is_empty() {
                    if e.hint == typ {
                        return Some((e.value.clone(), false));
                    }
                    continue;
                }
                if infer_data_type(&e.value, typ) {
                    return Some((e.value.clone(), false));
                }
            } else if !e.arbitrary
                && let Some((v, is_ratio)) = bare_utility_value(&a, e)
            {
                return Some((v, is_ratio));
            }
        }
        None
    }
}

fn prune_non_ratio(nodes: Vec<OutNode>) -> Vec<OutNode> {
    let mut out = Vec::new();
    for mut n in nodes {
        if !n.decl.is_empty() {
            if !n.non_ratio {
                out.push(n);
            }
            continue;
        }
        n.kids = prune_non_ratio(std::mem::take(&mut n.kids));
        if !n.kids.is_empty() {
            out.push(n);
        }
    }
    out
}

fn serialize_out(nodes: &[OutNode]) -> String {
    let mut b = String::new();
    for (i, n) in nodes.iter().enumerate() {
        if i > 0 {
            b.push(' ');
        }
        if !n.decl.is_empty() {
            b.push_str(&n.decl);
            b.push(';');
            continue;
        }
        b.push_str(&n.prelude);
        b.push('{');
        b.push_str(&serialize_out(&n.kids));
        b.push('}');
    }
    b
}

fn valid_utility_decl(name: &str, val: &str) -> bool {
    if name.is_empty() || val.is_empty() || super::gostr::contains_any(name, "{};:()[]") {
        return false;
    }
    let b = val.as_bytes();
    let mut depth = 0i64;
    let mut quote = 0u8;
    let mut i = 0;
    while i < b.len() {
        let ch = b[i];
        if quote != 0 {
            if ch == b'\\' {
                i += 1;
            } else if ch == quote {
                quote = 0;
            }
        } else if ch == b'"' || ch == b'\'' {
            quote = ch;
        } else if ch == b'(' || ch == b'[' {
            depth += 1;
        } else if ch == b')' || ch == b']' {
            depth -= 1;
        } else if ch == b';' && depth <= 0 {
            return false;
        } else if ch == b'{' || ch == b'}' {
            return false;
        }
        i += 1;
    }
    quote == 0 && depth == 0 && valid_css_value(val)
}

fn next_utility_call(text: &str) -> Option<(usize, &'static str)> {
    let mut best: Option<(usize, &'static str)> = None;
    for name in ["--value", "--spacing", "--modifier"] {
        if let Some(i) = text.find(&format!("{name}("))
            && best.is_none_or(|(b, _)| i < b)
        {
            best = Some((i, name));
        }
    }
    best
}

/// utilityThemeVar looks a theme variable up for --value(--namespace-*).
pub fn utility_theme_var(theme: &TailwindTheme, name: &str) -> Option<String> {
    if theme.live_vars.contains(name) {
        return Some(theme.theme_ref(name, ""));
    }
    if matches!(name, "radius-full" | "radius-none" | "radius-DEFAULT") {
        return theme.theme_vars.get(name).cloned();
    }
    if name.starts_with("spacing-") {
        return theme.theme_vars.get(name).cloned();
    }
    if let Some(v) = theme_var_value(theme, name) {
        return Some(v);
    }
    if let Some(key) = name.strip_prefix("tracking-") {
        return DEFAULT_TRACKING
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| (*v).to_string());
    }
    None
}

fn bare_utility_value(typ: &str, e: &UtilArg) -> Option<(String, bool)> {
    let mut n = e.value.as_str();
    if typ == "ratio" && !e.fraction.is_empty() {
        n = &e.fraction;
    }
    if n.is_empty() {
        return None;
    }
    match typ {
        "integer" => is_canon_int(n).then(|| (n.to_string(), false)),
        "number" => is_canon_number(n).then(|| (n.to_string(), false)),
        "percentage" => {
            (n.ends_with('%') && is_canon_int(&n[..n.len() - 1])).then(|| (n.to_string(), false))
        }
        "ratio" => {
            let m = UTIL_RATIO_RE.captures(n)?;
            Some((format!("{} / {}", &m[1], &m[2]), true))
        }
        _ => None,
    }
}

/// utilityWarnings reports the parts of an `@utility` body that cannot work.
pub fn utility_warnings(name: &str, body: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = body.to_string();
    loop {
        let Some((start, call)) = next_utility_call(&rest) else {
            return out;
        };
        let open = start + call.len();
        let Some(end) = match_paren(&rest, open) else {
            return out;
        };
        let inner = rest[open + 1..end].to_string();
        rest = rest[end + 1..].to_string();
        if call == "--spacing" {
            rest = format!("{inner} {rest}");
            continue;
        }
        for a in split_top_level_commas(&inner) {
            if matches!(a.as_str(), "number" | "integer" | "ratio" | "percentage")
                || a.starts_with("--")
                || a.starts_with('"')
                || a.starts_with('\'')
            {
            } else if a.starts_with('[') && a.ends_with(']') {
                let t = &a[1..a.len() - 1];
                if t != "*" && !is_tw_data_type(t) {
                    out.push(format!(
                        "@utility {name}: {call}({a}) names an unknown type; use one of color, length, percentage, ratio, number, integer, url, position, bg-size, line-width, image, family-name, generic-name, absolute-size, relative-size, angle, vector, duration"
                    ));
                }
            } else {
                out.push(format!(
                    "@utility {name}: {call}({a}) is not a supported argument; use number, integer, ratio, percentage, [type], \"literal\" or --theme-namespace-*"
                ));
            }
        }
    }
}
