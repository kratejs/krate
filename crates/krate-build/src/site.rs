//! Site files written next to the pages: `sitemap.xml`, `robots.txt`, RSS,
//! Atom and JSON feeds, and the route type declarations
//! (`.krate/types/routes.d.ts` and the `krate-env.d.ts` bridge).
//!
//! Their formats are what crawlers, feed readers and editors consume, so
//! they follow the established Krate output: the same URLs (canonical form,
//! base path and trailing-slash mode), the same elements and the same
//! defaults. Every generator here is a pure function of its inputs; the
//! build supplies the route list, sorted, so output never depends on the
//! order pages finished in.

use std::fmt::Write as _;

use krate_config::Config;

/// A built page, as the site files see it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SiteRoute {
    /// The URL path: "/", "/about/", "/video/[id]/" for a fallback template.
    pub path: String,
    /// The source file, relative to the project root ("src/pages/about.tsx").
    pub source: String,
    /// "ssg", "ssr", "isr" or "streaming".
    pub mode: String,
    /// A not-found or error page: served for other URLs, not a route.
    pub error_page: bool,
    /// The fallback template of a dynamic route (its path has `[param]`).
    pub template: bool,
    /// The document head, to honour `<meta name="robots" content="noindex">`.
    pub head: String,
    /// The page's last change (YYYY-MM-DD), when known.
    pub lastmod: Option<String>,
}

/// How the site is served: origin, base path and trailing slashes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UrlStyle {
    /// "https://example.com", no trailing slash; empty when unknown.
    pub origin: String,
    /// "" or "/prefix".
    pub base_path: String,
    /// "always", "never" or "ignore".
    pub trailing_slash: String,
}

impl UrlStyle {
    pub fn from_config(cfg: &Config) -> Self {
        UrlStyle {
            origin: cfg.seo.base_url.trim_end_matches('/').to_owned(),
            base_path: base_url_path(cfg),
            trailing_slash: match cfg.trailing_slash.as_str() {
                "never" | "ignore" => cfg.trailing_slash.clone(),
                _ => "always".into(),
            },
        }
    }

    /// The absolute URL of a route: the origin, the base path (unless the
    /// origin already ends with it) and the canonical path, escaped.
    pub fn canonical(&self, origin: &str, route: &str) -> String {
        let origin = origin.trim_end_matches('/');
        let mut base = self.base_path.trim().trim_end_matches('/').to_owned();
        if !base.is_empty() && !base.starts_with('/') {
            base.insert(0, '/');
        }
        if !base.is_empty() && origin.ends_with(&base) {
            base.clear();
        }
        let mut p = canonical_route_path(route);
        if self.trailing_slash == "never" && p != "/" {
            p = p.trim_end_matches('/').to_owned();
        }
        format!("{origin}{}", escape_path(&format!("{base}{p}")))
    }
}

/// The path the site is served under: `basePath`, else the path of the
/// site URL; "" or "/prefix".
pub fn base_url_path(cfg: &Config) -> String {
    let mut p = cfg.base_path.trim().to_owned();
    if p.is_empty() {
        let raw = if cfg.site.url.trim().is_empty() {
            cfg.seo.base_url.trim()
        } else {
            cfg.site.url.trim()
        };
        p = url_path(raw).unwrap_or_default();
    }
    if p.is_empty() || p == "/" {
        return String::new();
    }
    if !p.starts_with('/') {
        p.insert(0, '/');
    }
    p.trim_end_matches('/').to_owned()
}

/// The path of an absolute URL ("https://x.dev/docs" gives "/docs").
fn url_path(raw: &str) -> Option<String> {
    let rest = raw.split_once("://")?.1;
    let path = rest.find('/').map_or("", |i| &rest[i..]);
    let path = path.split(['?', '#']).next().unwrap_or("");
    Some(path.to_owned())
}

/// "/about" and "about/" give "/about/"; a last segment with a dot (a
/// file) keeps no slash; "/" and "" give "/".
pub fn canonical_route_path(route: &str) -> String {
    let route = route.trim();
    let trimmed = route.trim_matches('/');
    if trimmed.is_empty() || trimmed == "." {
        return "/".into();
    }
    let mut parts: Vec<&str> = Vec::new();
    for seg in trimmed.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    if parts.is_empty() {
        return "/".into();
    }
    let clean = format!("/{}", parts.join("/"));
    if parts.last().is_some_and(|l| l.contains('.')) {
        clean
    } else {
        clean + "/"
    }
}

/// Percent-encodes what may not appear in a URL path, as URL serializers
/// do (`[` and `]` included).
fn escape_path(p: &str) -> String {
    let mut out = String::with_capacity(p.len());
    for b in p.bytes() {
        let keep = b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'-' | b'_'
                    | b'.'
                    | b'~'
                    | b'$'
                    | b'&'
                    | b'+'
                    | b','
                    | b'/'
                    | b':'
                    | b';'
                    | b'='
                    | b'@'
            );
        if keep {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\t'
            | '\n'
            | '\r'
            | ' '..='\u{d7ff}'
            | '\u{e000}'..='\u{fffd}'
            | '\u{10000}'..='\u{10ffff}' => out.push(c),
            _ => {}
        }
    }
    out
}

/// The options of a built-in plugin entry (`plugins: [sitemap({...})]`).
pub fn plugin_options(cfg: &Config, name: &str) -> Option<serde_json::Value> {
    let p = cfg.plugins.iter().find(|p| p.name == name)?;
    let map = p
        .options
        .0
        .as_ref()
        .map(|m| {
            m.iter()
                .map(|(k, v)| (k.clone(), any_to_json(v)))
                .collect::<serde_json::Map<_, _>>()
        })
        .unwrap_or_default();
    Some(serde_json::Value::Object(map))
}

/// A config value as JSON.
pub fn any_to_json(v: &krate_config::gotype::Any) -> serde_json::Value {
    use krate_config::gotype::Any;
    match v {
        Any::Null => serde_json::Value::Null,
        Any::Bool(b) => (*b).into(),
        Any::Number(n) => {
            serde_json::Number::from_f64(*n).map_or(serde_json::Value::Null, Into::into)
        }
        Any::String(s) => s.clone().into(),
        Any::Array(a) => a.iter().map(any_to_json).collect::<Vec<_>>().into(),
        Any::Object(o) => o
            .iter()
            .map(|(k, v)| (k.clone(), any_to_json(v)))
            .collect::<serde_json::Map<_, _>>()
            .into(),
    }
}

fn opt_str<'v>(v: &'v serde_json::Value, key: &str) -> &'v str {
    v.get(key).and_then(|x| x.as_str()).unwrap_or("")
}

/// The sitemap: one `<url>` per page, sorted by location. Error pages,
/// fallback templates, `noindex` pages and excluded routes are left out.
/// None when no base URL is known (the sitemap needs absolute URLs).
pub fn sitemap(cfg: &Config, routes: &[SiteRoute], today: &str) -> Result<Option<String>, String> {
    let opts = plugin_options(cfg, "sitemap");
    let empty = serde_json::Value::Null;
    let o = opts.as_ref().unwrap_or(&empty);
    let mut base = opt_str(o, "baseUrl").trim_end_matches('/').to_owned();
    if base.is_empty() {
        base = cfg.seo.base_url.trim_end_matches('/').to_owned();
    }
    if base.is_empty() {
        return if opts.is_some() {
            Err("the sitemap plugin needs a \"baseUrl\" option (e.g. https://example.com) or site.url in the config".into())
        } else {
            Ok(None)
        };
    }
    let change = match opt_str(o, "changeFreq") {
        "" => "weekly",
        s => s,
    };
    let priority = match o.get("priority") {
        Some(serde_json::Value::String(s)) if !s.is_empty() => s.clone(),
        Some(serde_json::Value::Number(n)) => n.to_string(),
        _ => "0.5".into(),
    };
    let exclude: Vec<String> = o
        .get("exclude")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    let style = UrlStyle::from_config(cfg);
    let mut seen_locs = std::collections::HashSet::with_capacity(routes.len());
    let mut entries: Vec<(String, String)> = Vec::with_capacity(routes.len());
    for r in routes {
        if r.error_page || r.template || r.path.contains(['[', ']']) || noindex(&r.head) {
            continue;
        }
        let route = canonical_route_path(&r.path);
        if excluded(&route, &exclude) {
            continue;
        }
        let loc = style.canonical(&base, &r.path);
        if !seen_locs.insert(loc.clone()) {
            continue;
        }
        entries.push((loc, r.lastmod.clone().unwrap_or_else(|| today.to_owned())));
    }
    entries.sort();
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">\n",
    );
    for (loc, lastmod) in entries {
        let _ = write!(
            out,
            "  <url>\n    <loc>{}</loc>\n    <lastmod>{lastmod}</lastmod>\n    <changefreq>{change}</changefreq>\n    <priority>{priority}</priority>\n  </url>\n",
            xml_escape(&loc)
        );
    }
    out.push_str("</urlset>\n");
    Ok(Some(out))
}

/// Whether a route matches one of the `exclude` globs ("/admin/*",
/// "/private/"). A trailing `/*` covers deeper routes too.
fn excluded(route: &str, patterns: &[String]) -> bool {
    for pat in patterns {
        let pat = pat.trim();
        if pat.is_empty() {
            continue;
        }
        let pat = if pat.starts_with('/') {
            pat.to_owned()
        } else {
            format!("/{pat}")
        };
        if glob(&pat, route)
            || glob(pat.trim_end_matches('/'), route.trim_end_matches('/'))
            || pat
                .strip_suffix('*')
                .is_some_and(|p| p.ends_with('/') && route.starts_with(p))
        {
            return true;
        }
    }
    false
}

/// Shell-style matching of one path: `*` matches within a segment, `?` one
/// character.
fn glob(pat: &str, s: &str) -> bool {
    let (p, s): (Vec<char>, Vec<char>) = (pat.chars().collect(), s.chars().collect());
    fn go(p: &[char], s: &[char]) -> bool {
        match p.first() {
            None => s.is_empty(),
            Some('*') => (0..=s.len())
                .take_while(|&i| i == 0 || s[i - 1] != '/')
                .any(|i| go(&p[1..], &s[i..])),
            Some('?') => s.first().is_some_and(|&c| c != '/') && go(&p[1..], &s[1..]),
            Some(&c) => s.first() == Some(&c) && go(&p[1..], &s[1..]),
        }
    }
    go(&p, &s)
}

/// Whether a head carries `<meta name="robots">` with noindex.
pub fn noindex(head: &str) -> bool {
    let lower = head.to_ascii_lowercase();
    let mut rest = lower.as_str();
    while let Some(i) = rest.find("<meta") {
        let tag = &rest[i..];
        let end = tag.find('>').unwrap_or(tag.len());
        let tag = &tag[..end];
        if (tag.contains("name=\"robots\"") || tag.contains("name='robots'"))
            && tag.contains("noindex")
        {
            return true;
        }
        rest = &rest[i + 5..];
    }
    false
}

/// `robots.txt`, when the robots plugin, the `robots` block or a base URL
/// asks for one. Plugin options win over the block; with a base URL the
/// file names the sitemap.
pub fn robots(cfg: &Config) -> Option<String> {
    let opts = plugin_options(cfg, "robots");
    let base = cfg.seo.base_url.trim_end_matches('/');
    let top = &cfg.robots;
    let has_top = !top.allow.is_empty() || !top.disallow.is_empty() || !top.sitemap.is_empty();
    if opts.is_none() && !has_top && base.is_empty() {
        return None;
    }
    let empty = serde_json::Value::Null;
    let o = opts.as_ref().unwrap_or(&empty);
    let pick = |a: &str, b: &str| -> String {
        if a.is_empty() {
            b.to_owned()
        } else {
            a.to_owned()
        }
    };
    let allow = pick(opt_str(o, "allow"), &top.allow);
    let disallow = pick(opt_str(o, "disallow"), &top.disallow);
    let mut sitemap = pick(opt_str(o, "sitemap"), &top.sitemap);
    if sitemap.is_empty() && !base.is_empty() {
        let bp = base_url_path(cfg);
        sitemap = if !bp.is_empty() && base.ends_with(&bp) {
            format!("{base}/sitemap.xml")
        } else {
            format!("{base}{bp}/sitemap.xml")
        };
    }
    let mut out = String::new();
    let rules = o.get("rules").and_then(|r| r.as_array());
    match rules.filter(|r| !r.is_empty()) {
        Some(rules) => {
            for r in rules {
                let ua = match opt_str(r, "userAgent") {
                    "" => "*",
                    s => s,
                };
                let list = |k: &str| -> Vec<String> {
                    r.get(k)
                        .and_then(|v| v.as_array())
                        .map(|a| {
                            a.iter()
                                .filter_map(|x| x.as_str().map(str::to_owned))
                                .collect()
                        })
                        .unwrap_or_default()
                };
                let (a, d) = (list("allow"), list("disallow"));
                let _ = writeln!(out, "User-agent: {ua}");
                if a.is_empty() && d.is_empty() {
                    out.push_str("Allow: /\n");
                }
                for x in a {
                    let _ = writeln!(out, "Allow: {x}");
                }
                for x in d {
                    let _ = writeln!(out, "Disallow: {x}");
                }
                out.push('\n');
            }
        }
        None => {
            out.push_str("User-agent: *\n");
            if !disallow.is_empty() {
                let _ = writeln!(out, "Disallow: {disallow}");
            } else if !allow.is_empty() {
                let _ = writeln!(out, "Allow: {allow}");
            } else {
                out.push_str("Allow: /\n");
            }
            if !sitemap.is_empty() {
                out.push('\n');
            }
        }
    }
    if !sitemap.is_empty() {
        let _ = writeln!(out, "Sitemap: {sitemap}");
    }
    Some(out)
}

/// A feed entry.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FeedItem {
    pub title: String,
    /// Absolute URL.
    pub url: String,
    pub summary: String,
    /// RFC 3339, or empty.
    pub date: String,
    /// RFC 3339, or empty.
    pub updated: String,
}

/// A feed's channel.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Feed {
    /// The site's absolute base URL ("https://x.dev" or with its base path).
    pub site: String,
    pub title: String,
    pub description: String,
    pub language: String,
    /// Newest first.
    pub items: Vec<FeedItem>,
    /// RFC 3339 build time, used when no item has an update time.
    pub now: String,
}

impl Feed {
    /// Orders items newest first (undated last, then by URL) and keeps
    /// the first `count`.
    pub fn sort_and_limit(&mut self, count: usize) {
        self.items
            .sort_by(|a, b| b.date.cmp(&a.date).then_with(|| a.url.cmp(&b.url)));
        self.items.truncate(count);
    }

    /// RSS 2.0 (`feed.xml`).
    pub fn rss(&self) -> String {
        let mut out = String::from(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rss version=\"2.0\" xmlns:atom=\"http://www.w3.org/2005/Atom\">\n  <channel>\n",
        );
        let el = |out: &mut String, tag: &str, v: &str| {
            if !v.is_empty() {
                let _ = writeln!(out, "    <{tag}>{}</{tag}>", xml_escape(v));
            }
        };
        el(&mut out, "title", &self.title);
        el(&mut out, "link", &format!("{}/", self.site));
        el(&mut out, "description", &self.description);
        el(&mut out, "language", &self.language);
        let _ = writeln!(
            out,
            "    <atom:link href=\"{}\" rel=\"self\" type=\"application/rss+xml\"/>",
            xml_escape(&format!("{}/feed.xml", self.site))
        );
        for it in &self.items {
            let url = xml_escape(&it.url);
            let _ = write!(
                out,
                "    <item>\n      <title>{}</title>\n      <link>{url}</link>\n      <guid isPermaLink=\"true\">{url}</guid>\n",
                xml_escape(&it.title)
            );
            if !it.summary.is_empty() {
                let _ = writeln!(
                    out,
                    "      <description>{}</description>",
                    xml_escape(&it.summary)
                );
            }
            if let Some(d) = rfc1123z(&it.date) {
                let _ = writeln!(out, "      <pubDate>{d}</pubDate>");
            }
            out.push_str("    </item>\n");
        }
        out.push_str("  </channel>\n</rss>\n");
        out
    }

    /// Atom 1.0 (`atom.xml`).
    pub fn atom(&self) -> String {
        let mut out = String::from(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<feed xmlns=\"http://www.w3.org/2005/Atom\">\n",
        );
        let _ = writeln!(out, "  <title>{}</title>", xml_escape(&self.title));
        let _ = writeln!(
            out,
            "  <link href=\"{}\" rel=\"self\"/>",
            xml_escape(&format!("{}/atom.xml", self.site))
        );
        let _ = writeln!(
            out,
            "  <link href=\"{}\"/>",
            xml_escape(&format!("{}/", self.site))
        );
        let _ = writeln!(out, "  <id>{}</id>", xml_escape(&format!("{}/", self.site)));
        if !self.description.is_empty() {
            let _ = writeln!(
                out,
                "  <subtitle>{}</subtitle>",
                xml_escape(&self.description)
            );
        }
        let updated = self
            .items
            .first()
            .map(|i| i.updated.as_str())
            .filter(|u| !u.is_empty())
            .unwrap_or(&self.now);
        if !updated.is_empty() {
            let _ = writeln!(out, "  <updated>{}</updated>", xml_escape(updated));
        }
        for it in &self.items {
            let entry = [it.updated.as_str(), &it.date, updated]
                .into_iter()
                .find(|d| !d.is_empty());
            let _ = write!(
                out,
                "  <entry>\n    <title>{}</title>\n    <link href=\"{}\"/>\n    <id>{}</id>\n",
                xml_escape(&it.title),
                xml_escape(&it.url),
                xml_escape(&it.url)
            );
            if let Some(date) = entry {
                let _ = writeln!(out, "    <updated>{}</updated>", xml_escape(date));
            }
            if !it.summary.is_empty() {
                let _ = writeln!(out, "    <summary>{}</summary>", xml_escape(&it.summary));
            }
            out.push_str("  </entry>\n");
        }
        out.push_str("</feed>\n");
        out
    }

    /// JSON Feed 1.1 (`feed.json`).
    pub fn json(&self) -> String {
        let items: Vec<serde_json::Value> = self
            .items
            .iter()
            .map(|it| {
                let mut m = serde_json::Map::new();
                m.insert("id".into(), it.url.clone().into());
                m.insert("url".into(), it.url.clone().into());
                m.insert("title".into(), it.title.clone().into());
                if !it.summary.is_empty() {
                    m.insert("summary".into(), it.summary.clone().into());
                }
                if !it.date.is_empty() {
                    m.insert("date_published".into(), it.date.clone().into());
                }
                if !it.updated.is_empty() {
                    m.insert("date_modified".into(), it.updated.clone().into());
                }
                serde_json::Value::Object(m)
            })
            .collect();
        let mut feed = serde_json::Map::new();
        feed.insert("version".into(), "https://jsonfeed.org/version/1.1".into());
        feed.insert("title".into(), self.title.clone().into());
        feed.insert("home_page_url".into(), format!("{}/", self.site).into());
        feed.insert("feed_url".into(), format!("{}/feed.json", self.site).into());
        if !self.description.is_empty() {
            feed.insert("description".into(), self.description.clone().into());
        }
        feed.insert("items".into(), items.into());
        let mut s =
            serde_json::to_string_pretty(&serde_json::Value::Object(feed)).unwrap_or_default();
        s.push('\n');
        s
    }
}

/// An RFC 3339 time as RFC 1123 with a numeric zone (RSS pubDate).
fn rfc1123z(rfc3339: &str) -> Option<String> {
    let (date, time) = rfc3339.split_once('T')?;
    let mut d = date.split('-');
    let (y, m, day): (i64, u32, u32) = (
        d.next()?.parse().ok()?,
        d.next()?.parse().ok()?,
        d.next()?.parse().ok()?,
    );
    let clock = time.get(..8)?;
    let zone = &time[8..];
    let zone = match zone.trim_start_matches(|c: char| c == '.' || c.is_ascii_digit()) {
        "Z" | "" => "+0000".to_owned(),
        z => z.replace(':', ""),
    };
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    let dow = days_from_civil(y, m, day).rem_euclid(7) as usize;
    // 1970-01-01 was a Thursday.
    let dow = DAYS[(dow + 4) % 7];
    Some(format!(
        "{dow}, {day:02} {} {y:04} {clock} {zone}",
        MONTHS.get(m.checked_sub(1)? as usize)?
    ))
}

/// Days since 1970-01-01 of a proleptic Gregorian date.
pub(crate) fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = m as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// The civil date of a day count since 1970-01-01.
pub(crate) fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// A Unix time as YYYY-MM-DD (UTC).
pub fn ymd(unix: i64) -> String {
    let (y, m, d) = civil_from_days(unix.div_euclid(86400));
    format!("{y:04}-{m:02}-{d:02}")
}

/// A route for the type declarations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypedRoute {
    /// "/about", "/video/[id]".
    pub pattern: String,
    pub source: String,
    pub mode: String,
}

/// `routes.d.ts`: the static and dynamic route types, the params of each
/// dynamic route and the route manifest's type, for typed `<Link href>`.
pub fn route_types(routes: &[TypedRoute]) -> String {
    let mut uniq: Vec<TypedRoute> = Vec::new();
    let mut seen = std::collections::HashSet::with_capacity(routes.len());
    for r in routes {
        if r.pattern.trim().is_empty() {
            continue;
        }
        let p = normalize_route(&r.pattern);
        if !seen.insert(p.clone()) {
            continue;
        }
        uniq.push(TypedRoute {
            pattern: p,
            ..r.clone()
        });
    }
    drop(seen);
    uniq.sort_unstable_by(|a, b| a.pattern.cmp(&b.pattern));
    let (mut stat, mut dynm, mut params, mut manifest) = (vec![], vec![], vec![], vec![]);
    for r in &uniq {
        let ps = route_params(&r.pattern);
        let quoted: Vec<String> = ps.iter().map(|p| ts_string(p)).collect();
        let mut fields = vec![
            format!("readonly route: {}", ts_string(&r.pattern)),
            format!("readonly source: {}", ts_string(&r.source)),
            format!("readonly params: readonly [{}]", quoted.join(", ")),
        ];
        if !r.mode.is_empty() {
            fields.push(format!("readonly mode: {}", ts_string(&r.mode)));
        }
        manifest.push(format!("{{ {} }}", fields.join("; ")));
        if ps.is_empty() {
            stat.push(ts_string(&r.pattern));
        } else {
            dynm.push(template_literal(&r.pattern));
            let f: Vec<String> = ps.iter().map(|p| format!("{p}: string")).collect();
            params.push(format!(
                "{}: {{ {} }};",
                ts_string(&r.pattern),
                f.join("; ")
            ));
        }
    }
    let mut b = String::from(
        "// AUTO-GENERATED by Krate - do not edit.\n// Regenerate with `krate build` (or `krate types`).\n\n",
    );
    let union = |b: &mut String, name: &str, items: &[String]| {
        let _ = writeln!(b, "export type {name} =");
        if items.is_empty() {
            b.push_str("  never;\n");
        } else {
            for s in items {
                let _ = writeln!(b, "  | {s}");
            }
            b.push_str("  ;\n");
        }
    };
    union(&mut b, "StaticRoute", &stat);
    b.push('\n');
    union(&mut b, "DynamicRoute", &dynm);
    b.push_str(
        "\nexport type Route = StaticRoute | DynamicRoute;\n\nexport interface RouteParams {\n",
    );
    if params.is_empty() {
        b.push_str("  // no dynamic routes\n");
    }
    for p in &params {
        let _ = writeln!(b, "  {p}");
    }
    b.push_str("}\n\nexport interface RouteManifestEntry {\n  readonly route: Route;\n  readonly source: string;\n  readonly params: readonly string[];\n  readonly mode?: string;\n}\n\n");
    // A declaration file cannot hold initializers: the manifest is a type.
    b.push_str("export declare const routes: readonly [\n");
    for m in &manifest {
        let _ = writeln!(b, "  {m},");
    }
    b.push_str("];\n");
    b
}

/// The `krate-env.d.ts` bridge: imports the route (and content) types and
/// augments the runtime's global `Krate.TypedRoutes`.
pub fn env_bridge(routes_spec: &str, content_spec: Option<&str>) -> String {
    let mut b = String::from(
        "// AUTO-GENERATED by Krate - do not edit.\n// Provides typed routes/content to @krate/runtime. Include this file in\n// your tsconfig (the default `include: [\"src\"]` picks it up when placed\n// beside your source).\n\n",
    );
    if content_spec.is_some() {
        b.push_str("/// <reference path=\"./krate-content.d.ts\" />\n");
    }
    let _ = writeln!(
        b,
        "import type {{ Route, RouteParams }} from {};",
        ts_string(routes_spec)
    );
    if let Some(c) = content_spec {
        let _ = writeln!(b, "import type {{ ContentTypes }} from {};", ts_string(c));
    }
    b.push_str("\ndeclare global {\n  namespace Krate {\n    interface TypedRoutes {\n      href: Route;\n      params: RouteParams;\n");
    if content_spec.is_some() {
        b.push_str("      content: ContentTypes;\n");
    }
    b.push_str("    }\n  }\n}\n\nexport {};\n");
    b
}

/// "/about/" and "about" give "/about"; "" and "index" give "/".
pub fn normalize_route(p: &str) -> String {
    if p.is_empty() || p == "." || p == "index" {
        return "/".into();
    }
    let p = if p.starts_with('/') {
        p.to_owned()
    } else {
        format!("/{p}")
    };
    let t = p.trim_end_matches('/');
    if t.is_empty() {
        "/".into()
    } else {
        t.to_owned()
    }
}

/// The names of a pattern's dynamic segments, in order (`[id]`, `[...slug]`
/// and `[[...slug]]` give `id`, `slug`).
pub fn route_params(pattern: &str) -> Vec<String> {
    pattern
        .trim_matches('/')
        .split('/')
        .filter_map(segment_param)
        .map(|(n, _)| n.to_owned())
        .collect()
}

/// The kind of a dynamic segment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SegmentKind {
    /// `[id]`
    One,
    /// `[...slug]`
    CatchAll,
    /// `[[...slug]]`
    OptionalCatchAll,
}

/// The parameter of a `[name]` segment.
pub fn segment_param(seg: &str) -> Option<(&str, SegmentKind)> {
    let inner = seg.strip_prefix('[')?.strip_suffix(']')?;
    let (name, kind) = match inner.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        Some(n) => (n.strip_prefix("...")?, SegmentKind::OptionalCatchAll),
        None => match inner.strip_prefix("...") {
            Some(n) => (n, SegmentKind::CatchAll),
            None => (inner, SegmentKind::One),
        },
    };
    (!name.is_empty()).then_some((name, kind))
}

fn template_literal(pattern: &str) -> String {
    let segs: Vec<&str> = pattern.trim_matches('/').split('/').collect();
    if let Some(last) = segs.last()
        && matches!(
            segment_param(last),
            Some((_, SegmentKind::OptionalCatchAll))
        )
    {
        let base = format!("/{}", segs[..segs.len() - 1].join("/"));
        let without = if segs.len() > 1 {
            template_literal(&base)
        } else {
            format!("`{base}`")
        };
        let mut with = segs.clone();
        *with.last_mut().expect("segment") = "[...rest]";
        return format!(
            "{without} | {}",
            template_literal(&format!("/{}", with.join("/")))
        );
    }
    let parts: Vec<&str> = segs
        .iter()
        .map(|s| {
            if segment_param(s).is_some() {
                "${string}"
            } else {
                s
            }
        })
        .collect();
    format!("`/{}`", parts.join("/"))
}

fn ts_string(s: &str) -> String {
    let mut b = String::with_capacity(s.len() + 2);
    b.push('"');
    for c in s.chars() {
        match c {
            '\\' => b.push_str("\\\\"),
            '"' => b.push_str("\\\""),
            '\n' => b.push_str("\\n"),
            '\r' => b.push_str("\\r"),
            '\t' => b.push_str("\\t"),
            c => b.push(c),
        }
    }
    b.push('"');
    b
}

/// An import specifier from the directory of `from` to `to`, with `.js`
/// in place of `.d.ts` (TypeScript resolves it to the declarations).
pub fn rel_import_spec(from: &std::path::Path, to: &std::path::Path) -> String {
    let base = from.parent().unwrap_or(from);
    let rel = relative(base, to);
    let rel = rel.strip_suffix(".d.ts").unwrap_or(&rel).to_owned() + ".js";
    if rel.starts_with('.') {
        rel
    } else {
        format!("./{rel}")
    }
}

/// `to` relative to the directory `base`, with `/` separators.
pub fn relative(base: &std::path::Path, to: &std::path::Path) -> String {
    let b: Vec<_> = base.components().collect();
    let t: Vec<_> = to.components().collect();
    let common = b.iter().zip(&t).take_while(|(x, y)| x == y).count();
    let mut parts: Vec<String> = vec!["..".into(); b.len() - common];
    parts.extend(
        t[common..]
            .iter()
            .map(|c| c.as_os_str().to_string_lossy().into_owned()),
    );
    parts.join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_paths() {
        assert_eq!(canonical_route_path(""), "/");
        assert_eq!(canonical_route_path("about"), "/about/");
        assert_eq!(canonical_route_path("/a/b/"), "/a/b/");
        assert_eq!(canonical_route_path("/feed.xml"), "/feed.xml");
        let style = UrlStyle {
            origin: "https://x.dev".into(),
            base_path: "/docs".into(),
            trailing_slash: "always".into(),
        };
        assert_eq!(
            style.canonical("https://x.dev", "/video/[id]"),
            "https://x.dev/docs/video/%5Bid%5D/"
        );
        assert_eq!(
            style.canonical("https://x.dev/docs", "/a"),
            "https://x.dev/docs/a/"
        );
        let never = UrlStyle {
            trailing_slash: "never".into(),
            ..UrlStyle::default()
        };
        assert_eq!(never.canonical("https://x.dev", "/a/"), "https://x.dev/a");
        assert_eq!(never.canonical("https://x.dev", "/"), "https://x.dev/");
    }

    #[test]
    fn globs_and_noindex() {
        assert!(excluded("/admin/x/", &["/admin/*".into()]));
        assert!(excluded("/admin/x/y/", &["/admin/*".into()]));
        assert!(excluded("/private/", &["private".into()]));
        assert!(!excluded("/public/", &["/private/".into()]));
        assert!(noindex(r#"<meta name="robots" content="noindex, follow">"#));
        assert!(!noindex(r#"<meta name="description" content="noindex">"#));
    }

    #[test]
    fn dates() {
        assert_eq!(ymd(0), "1970-01-01");
        assert_eq!(ymd(1_766_000_000), "2025-12-17");
        assert_eq!(
            rfc1123z("2024-02-29T10:20:30Z").as_deref(),
            Some("Thu, 29 Feb 2024 10:20:30 +0000")
        );
        assert_eq!(
            rfc1123z("2024-01-01T00:00:00+02:00").as_deref(),
            Some("Mon, 01 Jan 2024 00:00:00 +0200")
        );
    }

    #[test]
    fn route_type_declarations() {
        let routes = vec![
            TypedRoute {
                pattern: "/video/[id]".into(),
                source: "src/pages/video/[id].tsx".into(),
                mode: "ssg".into(),
            },
            TypedRoute {
                pattern: "/".into(),
                source: "src/pages/index.tsx".into(),
                mode: "ssg".into(),
            },
            TypedRoute {
                pattern: "/docs/[[...slug]]".into(),
                source: "src/pages/docs/[[...slug]].tsx".into(),
                mode: String::new(),
            },
        ];
        let out = route_types(&routes);
        assert!(out.contains("export type StaticRoute =\n  | \"/\"\n  ;\n"));
        assert!(out.contains("  | `/video/${string}`\n"));
        assert!(out.contains("  | `/docs` | `/docs/${string}`\n"));
        assert!(out.contains("  \"/video/[id]\": { id: string };\n"));
        assert!(out.contains(
            "{ readonly route: \"/video/[id]\"; readonly source: \"src/pages/video/[id].tsx\"; readonly params: readonly [\"id\"]; readonly mode: \"ssg\" },"
        ));
    }

    #[test]
    fn feeds_filter_invalid_xml_and_date_undated_entries() {
        let feed = Feed {
            title: "News\x0c & notes".into(),
            now: "2026-01-01T00:00:00Z".into(),
            items: vec![FeedItem {
                title: "One\u{ffff}".into(),
                url: "https://example.com/\x02".into(),
                summary: "a\tline\nnext\0".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        for xml in [feed.rss(), feed.atom()] {
            roxmltree::Document::parse(&xml).unwrap();
            assert!(xml.contains("News &amp; notes"));
            assert!(xml.contains("a\tline\nnext"));
        }
        assert_eq!(
            feed.atom()
                .matches("<updated>2026-01-01T00:00:00Z</updated>")
                .count(),
            2
        );
        assert!(!Feed::default().atom().contains("<updated></updated>"));
    }

    #[test]
    fn feeds() {
        let mut f = Feed {
            site: "https://x.dev".into(),
            title: "X & Y".into(),
            description: "d".into(),
            language: "en".into(),
            now: "2026-01-01T00:00:00Z".into(),
            items: vec![
                FeedItem {
                    title: "Old".into(),
                    url: "https://x.dev/old/".into(),
                    date: "2020-01-01T00:00:00Z".into(),
                    ..Default::default()
                },
                FeedItem {
                    title: "New".into(),
                    url: "https://x.dev/new/".into(),
                    date: "2024-01-01T00:00:00Z".into(),
                    updated: "2024-02-01T00:00:00Z".into(),
                    ..Default::default()
                },
            ],
        };
        f.sort_and_limit(20);
        assert_eq!(f.items[0].title, "New");
        let rss = f.rss();
        assert!(rss.contains("<title>X &amp; Y</title>"));
        assert!(rss.contains("<pubDate>Mon, 01 Jan 2024 00:00:00 +0000</pubDate>"));
        let atom = f.atom();
        assert!(atom.contains("  <updated>2024-02-01T00:00:00Z</updated>\n"));
        let json: serde_json::Value = serde_json::from_str(&f.json()).unwrap();
        assert_eq!(json["items"][1]["url"], "https://x.dev/old/");
    }
}
