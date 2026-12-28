//! Config redirects, rewrites and header rules: Next.js-style sources
//! (`/blog/:slug`, `/docs/:path*`, `/:id(\\d+)`) with `has`/`missing`
//! conditions on headers, cookies, the query and the host. A rule's
//! parameters are substituted into its destination or header values.

use std::collections::BTreeMap;

use hyper::HeaderMap;
use krate_config::model::{HeaderRule, Redirect, Rewrite, RouteCondition};
use regex::Regex;

/// A compiled source pattern.
#[derive(Debug)]
pub struct Pattern {
    re: Regex,
    excluded: Option<Regex>,
    /// Group name in the regex, parameter name, whether it repeats.
    params: Vec<(String, String, bool)>,
}

const DEFAULT_PARAM: &str = "[^/#?]+?";

impl Pattern {
    /// Compiles a source; `None` for forms config validation rejects.
    pub fn compile(src: &str) -> Option<Pattern> {
        // Rust regex has no lookahead. Next middleware commonly excludes
        // a set of prefixes before matching the rest of the path.
        if let Some(inner) = src
            .strip_prefix("/((?!")
            .and_then(|s| s.strip_suffix(").*)"))
        {
            return Some(Pattern {
                re: Regex::new("^/.*$").ok()?,
                excluded: Some(Regex::new(&format!("(?i)^/(?:{inner})")).ok()?),
                params: Vec::new(),
            });
        }
        let chars: Vec<char> = src.chars().collect();
        let mut re = String::from("(?i)^");
        let mut params = Vec::new();
        let mut i = 0;
        let mut unnamed = 0;
        let is_ident = |c: Option<&char>| c.is_some_and(|c| c.is_alphanumeric() || *c == '_');
        while i < chars.len() {
            let c = chars[i];
            let starts_param = |at: usize| match chars.get(at) {
                Some(':') => is_ident(chars.get(at + 1)),
                Some('(') => true,
                _ => false,
            };
            // A '/' directly before a parameter is its prefix.
            if c == '/' && starts_param(i + 1) {
                let (part, next) = param(&chars, i + 1, &mut unnamed, &mut params, true)?;
                re.push_str(&part);
                i = next;
                continue;
            }
            if starts_param(i) {
                let (part, next) = param(&chars, i, &mut unnamed, &mut params, false)?;
                re.push_str(&part);
                i = next;
                continue;
            }
            if c == '{' || c == '}' {
                return None;
            }
            re.push_str(&regex::escape(&c.to_string()));
            i += 1;
        }
        re.push_str("/?$");
        Some(Pattern {
            re: Regex::new(&re).ok()?,
            excluded: None,
            params,
        })
    }

    /// The parameters of a matching path.
    pub fn matches(&self, path: &str) -> Option<BTreeMap<String, String>> {
        if self.excluded.as_ref().is_some_and(|re| re.is_match(path)) {
            return None;
        }
        let caps = self.re.captures(path)?;
        let mut out = BTreeMap::new();
        for (group, name, _) in &self.params {
            if let Some(m) = caps.name(group) {
                out.insert(name.clone(), m.as_str().to_owned());
            }
        }
        Some(out)
    }
}

/// Compiles one parameter at `i` (`:name`, `:name(re)` or `(re)`) with its
/// modifier, returning its regex and the next index.
fn param(
    chars: &[char],
    mut i: usize,
    unnamed: &mut usize,
    params: &mut Vec<(String, String, bool)>,
    prefixed: bool,
) -> Option<(String, usize)> {
    let name = if chars[i] == ':' {
        let mut j = i + 1;
        while j < chars.len() && (chars[j].is_alphanumeric() || chars[j] == '_') {
            j += 1;
        }
        let n: String = chars[i + 1..j].iter().collect();
        i = j;
        n
    } else {
        let n = unnamed.to_string();
        *unnamed += 1;
        n
    };
    let mut pat = DEFAULT_PARAM.to_owned();
    if i < chars.len() && chars[i] == '(' {
        let mut depth = 0;
        let mut j = i;
        let mut s = String::new();
        while j < chars.len() {
            let c = chars[j];
            if c == '\\' && j + 1 < chars.len() {
                s.push(c);
                s.push(chars[j + 1]);
                j += 2;
                continue;
            }
            if c == '(' {
                depth += 1;
                if depth == 1 {
                    j += 1;
                    continue;
                }
            } else if c == ')' {
                depth -= 1;
                if depth == 0 {
                    j += 1;
                    break;
                }
            }
            s.push(c);
            j += 1;
        }
        if depth != 0 || s.starts_with('?') {
            return None;
        }
        pat = s;
        i = j;
    }
    let modifier = chars
        .get(i)
        .copied()
        .filter(|c| matches!(c, '?' | '*' | '+'));
    if modifier.is_some() {
        i += 1;
    }
    let group = format!("p{}", params.len());
    let repeats = matches!(modifier, Some('*' | '+'));
    params.push((group.clone(), name, repeats));
    let prefix = if prefixed { "/" } else { "" };
    let body = if repeats {
        format!("(?P<{group}>(?:{pat})(?:/(?:{pat}))*)")
    } else {
        format!("(?P<{group}>{pat})")
    };
    let part = match modifier {
        Some('?' | '*') => format!("(?:{prefix}{body})?"),
        _ => format!("{prefix}{body}"),
    };
    Some((part, i))
}

/// What a request looks like to a condition.
pub struct RequestView<'a> {
    pub headers: &'a HeaderMap,
    pub query: &'a str,
    pub host: &'a str,
}

struct Cond {
    kind: String,
    key: String,
    value: Option<Regex>,
}

fn compile_conds(cs: &[RouteCondition]) -> Option<Vec<Cond>> {
    cs.iter()
        .map(|c| {
            Some(Cond {
                kind: c.type_.to_ascii_lowercase(),
                key: c.key.clone(),
                value: if c.value.is_empty() {
                    None
                } else {
                    Some(Regex::new(&format!("^(?:{})$", c.value)).ok()?)
                },
            })
        })
        .collect()
}

fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(hyper::header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|kv| {
            let (k, v) = kv.trim().split_once('=')?;
            (k == name).then_some(v)
        })
}

pub fn query_param(query: &str, name: &str) -> Option<String> {
    query.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
        (crate::url::decode(k) == name).then(|| crate::url::decode(v))
    })
}

impl Cond {
    fn holds(&self, req: &RequestView<'_>) -> bool {
        let actual: Option<String> = match self.kind.as_str() {
            "header" => req
                .headers
                .get(self.key.as_str())
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned),
            "cookie" => cookie(req.headers, &self.key).map(str::to_owned),
            "query" => query_param(req.query, &self.key),
            "host" => Some(req.host.split(':').next().unwrap_or("").to_owned()),
            _ => None,
        };
        // A host condition may give the host in `key` (older form).
        match (actual, self.value.as_ref()) {
            (Some(a), Some(re)) => re.is_match(&a),
            (Some(a), None) if self.kind == "host" => a.eq_ignore_ascii_case(&self.key),
            (Some(_), None) => true,
            (None, _) => false,
        }
    }
}

struct Rule {
    pattern: Pattern,
    has: Vec<Cond>,
    missing: Vec<Cond>,
}

impl Rule {
    fn new(source: &str, has: &[RouteCondition], missing: &[RouteCondition]) -> Option<Rule> {
        Some(Rule {
            pattern: Pattern::compile(source)?,
            has: compile_conds(has)?,
            missing: compile_conds(missing)?,
        })
    }

    fn matches(&self, path: &str, req: &RequestView<'_>) -> Option<BTreeMap<String, String>> {
        let params = self.pattern.matches(path)?;
        if self.has.iter().all(|c| c.holds(req)) && !self.missing.iter().any(|c| c.holds(req)) {
            Some(params)
        } else {
            None
        }
    }
}

/// Substitutes `:name` (and `:name*`) in a destination.
pub fn substitute(dest: &str, params: &BTreeMap<String, String>) -> String {
    let mut out = String::with_capacity(dest.len());
    let b = dest.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b':' && i + 1 < b.len() && (b[i + 1].is_ascii_alphanumeric() || b[i + 1] == b'_')
        {
            // Skip a scheme ("https://").
            if dest[i + 1..].starts_with("//") {
                out.push(':');
                i += 1;
                continue;
            }
            let mut j = i + 1;
            while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_') {
                j += 1;
            }
            let name = &dest[i + 1..j];
            if let Some(v) = params.get(name) {
                out.push_str(v);
                if j < b.len() && matches!(b[j], b'*' | b'+' | b'?') {
                    j += 1;
                }
                i = j;
                continue;
            }
        }
        let ch = dest[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// The compiled rule sets of a config.
#[derive(Default)]
pub struct Rules {
    redirects: Vec<(Rule, String, u16)>,
    rewrites: Vec<(Rule, String)>,
    headers: Vec<(Rule, Vec<(String, String)>)>,
}

/// A redirect to answer with.
pub struct RedirectTo {
    pub status: u16,
    pub location: String,
}

impl Rules {
    pub fn new(
        redirects: &[Redirect],
        rewrites: &[Rewrite],
        headers: &[HeaderRule],
        base_path: &str,
    ) -> Rules {
        let base = base_path.trim_end_matches('/');
        let mut out = Rules::default();
        for r in redirects {
            let src = if r.in_base_path() && !base.is_empty() {
                format!("{base}{}", r.source)
            } else {
                r.source.clone()
            };
            if let Some(rule) = Rule::new(&src, &r.has, &r.missing) {
                let dest = if r.in_base_path() && !base.is_empty() && r.destination.starts_with('/')
                {
                    format!("{base}{}", r.destination)
                } else {
                    r.destination.clone()
                };
                out.redirects.push((rule, dest, r.status() as u16));
            }
        }
        for r in rewrites {
            if let Some(rule) = Rule::new(&r.source, &r.has, &r.missing) {
                out.rewrites.push((rule, r.destination.clone()));
            }
        }
        for h in headers {
            if let Some(rule) = Rule::new(&h.source, &h.has, &h.missing) {
                let hs = h
                    .headers
                    .0
                    .iter()
                    .flatten()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                out.headers.push((rule, hs));
            }
        }
        out
    }

    pub fn redirect(&self, path: &str, req: &RequestView<'_>) -> Option<RedirectTo> {
        self.redirects.iter().find_map(|(rule, dest, status)| {
            let params = rule.matches(path, req)?;
            let mut location = substitute(dest, &params);
            if !req.query.is_empty() && !location.contains('?') {
                location.push('?');
                location.push_str(req.query);
            }
            Some(RedirectTo {
                status: *status,
                location,
            })
        })
    }

    /// The path (and query) a rewrite sends this request to.
    pub fn rewrite(&self, path: &str, req: &RequestView<'_>) -> Option<String> {
        self.rewrites
            .iter()
            .find_map(|(rule, dest)| Some(substitute(dest, &rule.matches(path, req)?)))
    }

    /// Headers of every matching rule, in order (later rules win).
    pub fn headers(&self, path: &str, req: &RequestView<'_>) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for (rule, hs) in &self.headers {
            if let Some(params) = rule.matches(path, req) {
                for (k, v) in hs {
                    out.push((k.clone(), substitute(v, &params)));
                }
            }
        }
        out
    }

    pub fn has_rewrites(&self) -> bool {
        !self.rewrites.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(src: &str, path: &str) -> Option<BTreeMap<String, String>> {
        Pattern::compile(src).unwrap().matches(path)
    }

    #[test]
    fn patterns() {
        assert_eq!(m("/blog/:slug", "/blog/hello").unwrap()["slug"], "hello");
        assert!(m("/blog/:slug", "/blog/a/b").is_none());
        assert_eq!(m("/docs/:path*", "/docs/a/b/c").unwrap()["path"], "a/b/c");
        assert!(m("/docs/:path*", "/docs").unwrap().is_empty());
        assert!(m("/docs/:path+", "/docs").is_none());
        assert_eq!(m("/u/:id(\\d+)", "/u/42").unwrap()["id"], "42");
        assert!(m("/u/:id(\\d+)", "/u/x").is_none());
        assert!(m("/old", "/old/").is_some());
        assert!(m("/old", "/OLD").is_some());
        assert_eq!(m("/:path(.*)", "/x/y").unwrap()["path"], "x/y");
        assert!(m("/a/:b?", "/a").is_some());
    }

    #[test]
    fn substitutes() {
        let mut p = BTreeMap::new();
        p.insert("slug".to_owned(), "hi".to_owned());
        assert_eq!(substitute("/news/:slug", &p), "/news/hi");
        assert_eq!(substitute("https://x.dev/:slug*", &p), "https://x.dev/hi");
        assert_eq!(substitute("/keep/:other", &p), "/keep/:other");
    }
}

#[test]
fn w5a_middleware_exclusions() {
    let pattern = Pattern::compile(r"/((?!api|_next/static|.*\.png$).*)").unwrap();
    for path in ["/", "/dashboard", "/dashboard/invoices/create"] {
        assert!(pattern.matches(path).is_some());
    }
    for path in ["/api/user", "/_next/static/script.js", "/img/logo.png"] {
        assert!(pattern.matches(path).is_none());
    }
}
