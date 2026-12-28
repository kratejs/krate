//! search_docs: docfind's index and search (microsoft/docfind, which Go
//! runs as a WASM module), ported natively. Keywords per page are the
//! frontmatter keywords (score 100), the title words (90) and the best
//! RAKE phrases of the body (5 single words, 3 word pairs); a query word
//! matches keywords within Levenshtein distance 1 or by prefix, and a page
//! scores the saturating sum of its keyword scores.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use serde_json::{Value, json};

use super::service::Service;
use super::tools::{ToolResult, arg_bool, arg_int, arg_str, error, go_map, json_result};

const STOP_WORDS: &str = include_str!("english.stop");
const DOCS_PAGE_CHUNK: usize = 12000;
const DOCS_FULL_PER_HIT: usize = 6000;
const DOCS_FULL_BUDGET: usize = 24000;

/// A framework docs page as docfind indexes it.
pub(super) struct SearchDoc {
    pub slug: String,
    pub title: String,
    pub href: String,
    /// The page text (HTML stripped), as cleanDocBody gives it.
    pub text: String,
    pub tags: Vec<String>,
    pub categories: Vec<String>,
    /// The indexed body: the text plus tags and categories.
    body: String,
    keywords: Vec<String>,
}

pub(super) struct Index {
    pub docs: Vec<SearchDoc>,
    keywords: Vec<String>,
    postings: Vec<Vec<(usize, u8)>>,
}

fn stop_words() -> &'static HashSet<String> {
    static SW: OnceLock<HashSet<String>> = OnceLock::new();
    SW.get_or_init(|| {
        STOP_WORDS
            .lines()
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(str::to_lowercase)
            .collect()
    })
}

fn trim_word(w: &str) -> String {
    w.trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase()
}

/// RAKE over one fragment (the rake crate's run_fragments): phrases split
/// at stop words, word score = (degree + frequency) / frequency, phrase
/// score = the sum of its word scores; best first. Ties keep the order the
/// phrases first appear in (docfind's order there follows a hash map).
fn rake(text: &str, sw: &HashSet<String>) -> Vec<(String, f64)> {
    let is_number = |w: &str| w.chars().any(char::is_numeric);
    let mut phrases: Vec<Vec<&str>> = Vec::new();
    let mut phrase: Vec<&str> = Vec::new();
    for word in text.split_whitespace() {
        if sw.contains(&word.to_lowercase()) {
            if !phrase.is_empty() {
                phrases.push(std::mem::take(&mut phrase));
            }
        } else {
            phrase.push(word);
        }
    }
    if !phrase.is_empty() {
        phrases.push(phrase);
    }
    let mut freq: HashMap<&str, usize> = HashMap::new();
    let mut degree: HashMap<&str, usize> = HashMap::new();
    for p in &phrases {
        let len = p.iter().filter(|w| !is_number(w)).count();
        if len > 0 {
            for w in p.iter().filter(|w| !is_number(w)) {
                *freq.entry(w).or_default() += 1;
                *degree.entry(w).or_default() += len - 1;
            }
        }
    }
    let score = |w: &str| (degree[w] + freq[w]) as f64 / freq[w] as f64;
    let mut order: Vec<String> = Vec::new();
    let mut scores: HashMap<String, f64> = HashMap::new();
    for p in &phrases {
        let s: f64 = p.iter().filter(|w| !is_number(w)).map(|w| score(w)).sum();
        let key = p.join(" ");
        if !scores.contains_key(&key) {
            order.push(key.clone());
        }
        scores.insert(key, s);
    }
    let mut out: Vec<(String, f64)> = order
        .into_iter()
        .map(|k| {
            let s = scores[&k];
            (k, s)
        })
        .collect();
    out.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Less));
    out
}

/// Whether a and b are within one insert, delete or substitution.
fn within_one_edit(a: &str, b: &str) -> bool {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let (s, l) = if a.len() <= b.len() {
        (&a, &b)
    } else {
        (&b, &a)
    };
    if l.len() - s.len() > 1 {
        return false;
    }
    let p = s.iter().zip(l.iter()).take_while(|(x, y)| x == y).count();
    if s.len() == l.len() {
        return s[p..].len() <= 1 || s[p + 1..] == l[p + 1..];
    }
    s[p..] == l[p + 1..]
}

impl Index {
    fn build(docs: Vec<SearchDoc>) -> Index {
        let sw = stop_words();
        let mut by_kw: HashMap<String, Vec<(usize, f64)>> = HashMap::new();
        for (di, d) in docs.iter().enumerate() {
            let mut set: HashSet<String> = HashSet::new();
            let mut kws: Vec<(String, f64)> = Vec::new();
            for k in &d.keywords {
                let k = trim_word(k);
                if !k.is_empty() && !sw.contains(&k) && set.insert(k.clone()) {
                    kws.push((k, 100.0));
                }
            }
            for w in d.title.split_whitespace() {
                let w = trim_word(w);
                if !w.is_empty() && !sw.contains(&w) && set.insert(w.clone()) {
                    kws.push((w, 90.0));
                }
            }
            let (mut single, mut double) = (5, 3);
            for (k, score) in rake(&d.body, sw) {
                let low = k.to_lowercase();
                if set.contains(&low) {
                    continue;
                }
                match k.matches(' ').count() {
                    0 if single > 0 => single -= 1,
                    1 if double > 0 => double -= 1,
                    _ => continue,
                }
                kws.push((low.clone(), score));
                set.insert(low);
                if single == 0 && double == 0 {
                    break;
                }
            }
            for (k, s) in kws {
                by_kw.entry(k).or_default().push((di, s));
            }
        }
        let mut keywords: Vec<String> = by_kw.keys().cloned().collect();
        keywords.sort();
        let postings = keywords
            .iter()
            .map(|k| {
                let mut ds = by_kw[k].clone();
                ds.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
                ds.into_iter().map(|(d, s)| (d, s as u8)).collect()
            })
            .collect();
        Index {
            docs,
            keywords,
            postings,
        }
    }

    /// The best pages for a query, best first.
    fn search(&self, query: &str, max: usize) -> Vec<usize> {
        let mut words: HashSet<String> = query
            .split_whitespace()
            .map(trim_word)
            .filter(|w| !w.is_empty())
            .collect();
        words.insert(query.to_lowercase());
        let mut scores: HashMap<usize, u8> = HashMap::new();
        for w in &words {
            for (ki, k) in self.keywords.iter().enumerate() {
                if k.starts_with(w.as_str()) || within_one_edit(k, w) {
                    for (d, s) in &self.postings[ki] {
                        let e = scores.entry(*d).or_insert(0);
                        *e = e.saturating_add(*s);
                    }
                }
            }
        }
        let mut docs: Vec<(usize, u8)> = scores.into_iter().collect();
        docs.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        docs.truncate(max);
        docs.into_iter().map(|(d, _)| d).collect()
    }
}

/// Drops the first line when it repeats the title (the page's H1).
fn strip_leading_title(body: &str, title: &str) -> String {
    let title = title.trim().trim_start_matches('#').trim();
    if title.is_empty() {
        return body.to_string();
    }
    let mut lines = body.split('\n');
    let first = lines
        .next()
        .unwrap_or("")
        .trim()
        .trim_start_matches('#')
        .trim();
    if !first.eq_ignore_ascii_case(title) && first.to_lowercase() != title.to_lowercase() {
        return body.to_string();
    }
    lines
        .collect::<Vec<_>>()
        .join("\n")
        .trim_start_matches('\n')
        .to_string()
}

fn list(m: &krate_markdown::Map, key: &str) -> Vec<String> {
    m.get(key).map(|v| v.to_string_list()).unwrap_or_default()
}

/// The framework docs as search documents, sorted by slug.
pub(super) fn index() -> &'static Index {
    static INDEX: OnceLock<Index> = OnceLock::new();
    INDEX.get_or_init(|| {
        let cfg = krate_markdown::Config::default();
        let docs = super::docs::docs()
            .into_iter()
            .map(|d| {
                let doc = krate_markdown::compile(d.markdown, &cfg, &krate_markdown::NoHost, false);
                let fm = doc.frontmatter.clone().unwrap_or_default();
                let title = fm
                    .get("title")
                    .map(|v| v.to_text())
                    .filter(|t| !t.is_empty())
                    .unwrap_or_else(|| super::projtools::path_to_title(&d.slug));
                let html = doc.html(&cfg, &krate_markdown::NoHost);
                let plain =
                    krate_markdown::escape::unescape_html(&krate_build::docs::strip_html(&html));
                let tags = list(&fm, "tags");
                let categories = list(&fm, "categories");
                let mut extra: Vec<String> = Vec::new();
                for t in tags.iter().chain(&categories) {
                    let t = t.trim();
                    if !t.is_empty() && !extra.iter().any(|e| e == t) {
                        extra.push(t.to_string());
                    }
                }
                let mut keywords: Vec<String> = Vec::new();
                for k in list(&fm, "keywords").iter().chain(&tags).chain(&categories) {
                    let k = k.trim();
                    if !k.is_empty() && !keywords.iter().any(|e| e == k) {
                        keywords.push(k.to_string());
                    }
                }
                let body = if extra.is_empty() {
                    plain.clone()
                } else {
                    std::iter::once(plain.clone())
                        .chain(extra)
                        .collect::<Vec<_>>()
                        .join(" ")
                };
                SearchDoc {
                    href: krate_build::docs::page_url(&d.slug),
                    text: strip_leading_title(&plain, &title),
                    slug: d.slug,
                    title,
                    tags,
                    categories,
                    body,
                    keywords,
                }
            })
            .collect();
        Index::build(docs)
    })
}

fn clip_chars(s: &str, n: usize) -> (String, bool) {
    match s.char_indices().nth(n) {
        Some((i, _)) => (s[..i].to_string(), true),
        None => (s.to_string(), false),
    }
}

impl Service {
    pub(super) fn search_docs(&self, a: &Value) -> ToolResult {
        let slug = arg_str(a, "slug").trim().to_string();
        let idx = index();
        if !slug.is_empty() {
            let slug = slug.trim_start_matches("krate://docs/").trim_matches('/');
            let Some(d) = idx.docs.iter().find(|d| d.slug == slug) else {
                return error(format!(
                    "no docs page with slug {}; search with query to find one",
                    super::policy::quote(slug)
                ));
            };
            let body: Vec<char> = d.text.chars().collect();
            let mut offset = arg_int(a, "offset", 0);
            if offset < 0 || offset as usize > body.len() {
                offset = 0;
            }
            let offset = offset as usize;
            let end = (offset + DOCS_PAGE_CHUNK).min(body.len());
            let mut out = vec![
                ("slug", json!(d.slug)),
                ("title", json!(d.title)),
                ("offset", json!(offset)),
                ("totalChars", json!(body.len())),
                (
                    "content",
                    json!(body[offset..end].iter().collect::<String>()),
                ),
            ];
            if end < body.len() {
                out.push(("nextOffset", json!(end)));
            }
            return json_result(go_map(out));
        }
        let query = arg_str(a, "query").trim().to_string();
        if query.is_empty() {
            return error(
                "provide query (words to search for) or slug (a page from an earlier result)",
            );
        }
        let limit = a
            .get("limit")
            .and_then(Value::as_f64)
            .filter(|v| *v > 0.0)
            .map_or(8, |v| v as usize)
            .min(50);
        let max_chars = a
            .get("maxChars")
            .and_then(Value::as_f64)
            .filter(|v| *v > 0.0)
            .map_or(240, |v| v as usize)
            .clamp(80, 4000);
        let full = arg_bool(a, "full", false);
        let mut budget = DOCS_FULL_BUDGET as i64;
        let mut truncated = false;
        let mut hits = Vec::new();
        for di in idx.search(&query, limit) {
            let d = &idx.docs[di];
            let mut h = serde_json::Map::new();
            h.insert("title".into(), json!(d.title));
            h.insert("slug".into(), json!(d.slug));
            h.insert("path".into(), json!(d.href));
            h.insert("resource".into(), json!(format!("krate://docs/{}", d.slug)));
            h.insert(
                "excerpt".into(),
                json!(super::projtools::excerpt(&d.text, &query, max_chars)),
            );
            if full && budget > 0 {
                let (c, cut) = clip_chars(&d.text, DOCS_FULL_PER_HIT.min(budget as usize));
                budget -= c.chars().count() as i64;
                truncated |= cut;
                h.insert("content".into(), json!(c));
                if cut {
                    h.insert("contentTruncated".into(), json!(true));
                }
            } else if full {
                h.insert("contentTruncated".into(), json!(true));
                truncated = true;
            }
            if !d.tags.is_empty() {
                h.insert("tags".into(), json!(d.tags));
            }
            if !d.categories.is_empty() {
                h.insert("categories".into(), json!(d.categories));
            }
            hits.push(Value::Object(h));
        }
        let mut out = vec![("query", json!(query)), ("results", json!(hits))];
        if truncated {
            out.push((
                "hint",
                json!("Long pages are cut; read one whole page with search_docs {slug, offset}."),
            ));
        }
        json_result(go_map(out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_edit() {
        assert!(within_one_edit("route", "routes"));
        assert!(within_one_edit("route", "rote"));
        assert!(within_one_edit("route", "ruute"));
        assert!(!within_one_edit("route", "rout3s"));
        assert!(within_one_edit("", "a"));
    }

    #[test]
    fn rake_scores_phrases() {
        let sw: HashSet<String> = ["the", "of", "and"].iter().map(|s| s.to_string()).collect();
        let k = rake("the speed of light and the speed of sound", &sw);
        assert_eq!(k[0].0, "speed");
    }
}
