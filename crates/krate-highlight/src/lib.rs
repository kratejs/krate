//! Syntax highlighting with chroma's lexers and token classes.
//!
//! Krate's sites style highlighted code through chroma's CSS classes
//! (`<span class="kd">`) and theme stylesheet, so the highlighter runs
//! chroma's own lexer definitions: tools/chroma-export reads them from
//! chroma (280 of its 297 lexers; the others are written as Go code that
//! cannot be exported) and writes them, with each theme's resolved token
//! styles, into `data/`. This crate runs those tables (see [`lexer`]) and
//! writes chroma's class-mode HTML, and builds the theme CSS.
//!
//! Choice: `syntect` (TextMate grammars) and `tree-sitter-highlight` emit
//! different token boundaries and scope names than chroma; mapping them
//! onto chroma's classes would change the markup sites style, and
//! tree-sitter adds a C parser per language. Running chroma's tables keeps
//! the output identical (tests/golden is chroma's HTML), costs 0.4 MB of
//! compressed data and two pure-Rust regex engines.
//!
//! [`Registry`] is `Send + Sync`: lexers are compiled on first use, once,
//! and shared by every thread.

mod data;
mod lexer;
mod theme;

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::{Arc, OnceLock};

pub use theme::{DEFAULT_DARK, DEFAULT_LIGHT, Theme};

use data::{LexerData, StyleData};
use lexer::{Lexer, Run};

/// A token: its class (an index into the class list) and text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub class: u16,
    pub text: String,
}

struct Entry {
    data: LexerData,
    compiled: OnceLock<Arc<Lexer>>,
}

/// The lexers and themes. Each is read from the embedded data on first
/// use: a build that only links the theme stylesheet never parses the
/// lexers.
#[derive(Default)]
pub struct Registry {
    index: OnceLock<Index>,
    styles: OnceLock<(Vec<String>, HashMap<String, StyleData>)>,
}

struct Index {
    classes: Vec<String>,
    class_index: HashMap<String, u16>,
    entries: Vec<Entry>,
    by_name: HashMap<String, usize>,
    by_alias: HashMap<String, usize>,
    chroma: String,
    skipped: Vec<String>,
}

impl std::fmt::Debug for Registry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Registry")
            .field("loaded", &self.index.get().is_some())
            .finish()
    }
}

impl Index {
    fn load() -> Self {
        let raw = data::gunzip(data::LEXERS_GZ);
        let file: data::LexersFile =
            serde_json::from_slice(&raw).expect("embedded lexer data is valid");
        let class_index = file
            .classes
            .iter()
            .enumerate()
            .map(|(i, c)| (c.clone(), i as u16))
            .collect();
        let mut by_name = HashMap::new();
        let mut by_alias = HashMap::new();
        for (i, l) in file.lexers.iter().enumerate() {
            by_name.insert(l.name.clone(), i);
            by_name.insert(l.name.to_lowercase(), i);
            for a in &l.aliases {
                by_alias.insert(a.clone(), i);
                by_alias.insert(a.to_lowercase(), i);
            }
        }
        Index {
            classes: file.classes,
            class_index,
            entries: file
                .lexers
                .into_iter()
                .map(|data| Entry {
                    data,
                    compiled: OnceLock::new(),
                })
                .collect(),
            by_name,
            by_alias,
            chroma: file.chroma,
            skipped: file.skipped,
        }
    }
}

impl Registry {
    /// A registry; the data is read when first needed.
    pub fn new() -> Self {
        Self::default()
    }

    fn idx(&self) -> &Index {
        self.index.get_or_init(Index::load)
    }

    /// The chroma version the data comes from.
    pub fn chroma_version(&self) -> &str {
        &self.idx().chroma
    }

    /// Lexers chroma has that the data leaves out, with the reason.
    pub fn skipped(&self) -> &[String] {
        &self.idx().skipped
    }

    /// The names of the lexers.
    pub fn lexer_names(&self) -> impl Iterator<Item = &str> {
        self.idx().entries.iter().map(|e| e.data.name.as_str())
    }

    /// The class of a token (`""` for plain text).
    pub fn class(&self, token: &Token) -> &str {
        self.idx()
            .classes
            .get(token.class as usize)
            .map_or("", String::as_str)
    }

    fn class_of(&self, name: &str) -> u16 {
        self.idx().class_index.get(name).copied().unwrap_or(0)
    }

    /// The lexer chroma's `lexers.Get` finds for a name: by name, alias,
    /// then file extension and file name.
    fn find(&self, name: &str) -> Option<usize> {
        let ix = self.idx();
        let lower = name.to_lowercase();
        if let Some(&i) = ix
            .by_name
            .get(name)
            .or_else(|| ix.by_alias.get(name))
            .or_else(|| ix.by_name.get(&lower))
            .or_else(|| ix.by_alias.get(&lower))
        {
            return Some(i);
        }
        let by_file = |file: &str| -> Option<usize> {
            let mut best: Option<(usize, f32)> = None;
            for (i, e) in ix.entries.iter().enumerate() {
                if e.data.filenames.iter().any(|g| glob_match(g, file)) {
                    let p = e.data.priority;
                    match best {
                        Some((_, bp)) if bp >= p => {}
                        _ => best = Some((i, p)),
                    }
                }
            }
            best.map(|b| b.0)
        };
        let mut candidates: Vec<usize> = [by_file(&format!("filename.{name}")), by_file(name)]
            .into_iter()
            .flatten()
            .collect();
        candidates.sort_by(|a, b| {
            let (pa, pb) = (ix.entries[*a].data.priority, ix.entries[*b].data.priority);
            pb.partial_cmp(&pa)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| ix.entries[*a].data.name.cmp(&ix.entries[*b].data.name))
        });
        candidates.first().copied()
    }

    /// The compiled lexer for a name, if chroma has one.
    pub fn lexer(&self, name: &str) -> Option<Arc<Lexer>> {
        let i = self.find(name)?;
        let ix = self.idx();
        let e = &ix.entries[i];
        Some(
            e.compiled
                .get_or_init(|| {
                    let rules: Vec<Vec<data::RuleData>> =
                        serde_json::from_str(e.data.rules.get()).expect("embedded rules are valid");
                    Arc::new(Lexer::compile(
                        &e.data.name,
                        e.data.ensure_nl,
                        e.data.frontmatter,
                        rules,
                        &|c| ix.class_index.get(c).copied(),
                    ))
                })
                .clone(),
        )
    }

    /// The tokens of `code` in a language (plain text when chroma has no
    /// lexer for it).
    pub fn tokenise(&self, code: &str, lang: &str) -> Vec<Token> {
        let code = ensure_lf(code);
        let mut out = Vec::new();
        let run = Run {
            registry: self,
            error_class: self.class_of("err"),
            text_class: self.class_of(""),
        };
        match self.lexer(lang) {
            Some(l) => run.tokenise(&l, &code, 0, false, &mut out),
            None if !code.is_empty() => out.push(Token {
                class: self.class_of(""),
                text: code.into_owned(),
            }),
            None => {}
        }
        out
    }

    /// Highlighted markup for a code block, without the `<pre><code>`
    /// wrapper: token spans, and with `wrap_lines` (or a `lines` spec
    /// marking any line) one `<span class="line">` per line, marked lines
    /// `line hl`. `lang` is normalized ([`normalize_language`]).
    pub fn highlight(&self, code: &str, lang: &str, lines: &str, wrap_lines: bool) -> String {
        let lang = normalize_language(lang);
        let tokens = self.tokenise(code, &lang);
        let ranges = parse_line_ranges(lines);
        let wrap = wrap_lines || !ranges.is_empty();
        let mut out = String::with_capacity(code.len() * 3);
        // A token that spans lines is written once per line, as chroma's
        // formatter does.
        if !wrap {
            for line in split_lines(&tokens) {
                for t in &line {
                    self.write_token(&mut out, t);
                }
            }
            return out;
        }
        for (i, line) in split_lines(&tokens).iter().enumerate() {
            let n = i as u32 + 1;
            if ranges.iter().any(|(a, b)| n >= *a && n <= *b) {
                out.push_str("<span class=\"line hl\"><span class=\"cl\">");
            } else {
                out.push_str("<span class=\"line\"><span class=\"cl\">");
            }
            for t in line {
                self.write_token(&mut out, t);
            }
            out.push_str("</span></span>");
        }
        out.trim().to_owned()
    }

    fn write_token(&self, out: &mut String, t: &Token) {
        let class = self.class(t);
        if class.is_empty() {
            push_escaped(out, &t.text);
        } else {
            let _ = write!(out, "<span class=\"{class}\">");
            push_escaped(out, &t.text);
            out.push_str("</span>");
        }
    }

    fn styles(&self) -> &(Vec<String>, HashMap<String, StyleData>) {
        self.styles.get_or_init(|| {
            let raw = data::gunzip(data::STYLES_GZ);
            let file: data::StylesFile =
                serde_json::from_slice(&raw).expect("embedded style data is valid");
            (file.rank, file.styles.into_iter().collect())
        })
    }

    /// The theme for configured names (empty takes the default), and the
    /// names chroma does not know (replaced by the default of their side).
    pub fn resolve_theme(&self, light: &str, dark: &str) -> (Theme, Vec<String>) {
        let styles = &self.styles().1;
        let mut unknown = Vec::new();
        let mut pick = |name: &str, default: &str| {
            let name = name.trim();
            if name.is_empty() {
                return default.to_owned();
            }
            if styles.contains_key(name) {
                name.to_owned()
            } else {
                if !unknown.iter().any(|u| u == name) {
                    unknown.push(name.to_owned());
                }
                default.to_owned()
            }
        };
        let theme = Theme {
            light: pick(light, DEFAULT_LIGHT),
            dark: pick(dark, DEFAULT_DARK),
        };
        (theme, unknown)
    }

    /// The names of the themes.
    pub fn theme_names(&self) -> Vec<&str> {
        let mut names: Vec<&str> = self.styles().1.keys().map(String::as_str).collect();
        names.sort_unstable();
        names
    }

    /// The stylesheet for a theme.
    pub fn theme_css(&self, theme: &Theme) -> String {
        let (rank, styles) = self.styles();
        let get = |n: &str| styles.get(n).or_else(|| styles.get(DEFAULT_LIGHT));
        match (get(&theme.light), get(&theme.dark)) {
            (Some(l), Some(d)) => theme::css(l, d, rank),
            _ => String::new(),
        }
    }
}

/// `\r\n` and lone `\r` as `\n`, as chroma reads input.
fn ensure_lf(code: &str) -> std::borrow::Cow<'_, str> {
    if !code.contains('\r') {
        return std::borrow::Cow::Borrowed(code);
    }
    std::borrow::Cow::Owned(code.replace("\r\n", "\n").replace('\r', "\n"))
}

/// Tokens split at newlines into lines (a newline ends its line).
fn split_lines(tokens: &[Token]) -> Vec<Vec<Token>> {
    let mut out = Vec::new();
    let mut line = Vec::new();
    for t in tokens {
        let mut rest = t.text.as_str();
        while let Some(i) = rest.find('\n') {
            line.push(Token {
                class: t.class,
                text: rest[..=i].to_owned(),
            });
            out.push(std::mem::take(&mut line));
            rest = &rest[i + 1..];
            if rest.is_empty() {
                break;
            }
        }
        if !rest.is_empty() || (!t.text.contains('\n') && rest.is_empty()) {
            line.push(Token {
                class: t.class,
                text: rest.to_owned(),
            });
        }
    }
    if !line.is_empty() {
        out.push(line);
    }
    out
}

/// HTML escaping as Go's html.EscapeString.
fn push_escaped(out: &mut String, s: &str) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '\'' => out.push_str("&#39;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&#34;"),
            c => out.push(c),
        }
    }
}

/// "1,3-5" as 1-based inclusive ranges; malformed parts are skipped.
pub fn parse_line_ranges(spec: &str) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    for part in spec.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let (lo, hi) = match part.split_once('-') {
            Some((a, b)) => (a.trim(), Some(b.trim())),
            None => (part, None),
        };
        let Ok(a) = lo.parse::<u32>() else { continue };
        if a < 1 {
            continue;
        }
        let b = match hi {
            Some(h) => match h.parse::<u32>() {
                Ok(b) if b >= a => b,
                _ => continue,
            },
            None => a,
        };
        out.push((a, b));
    }
    out
}

/// Common language names as chroma's lexer names (`js` is javascript,
/// `sh` bash, `mdx` markdown ...), lowercased.
pub fn normalize_language(lang: &str) -> String {
    let lang = lang.trim().to_lowercase();
    let mapped = match lang.as_str() {
        "js" => "javascript",
        "ts" => "typescript",
        "py" => "python",
        "rb" => "ruby",
        "sh" | "shell" | "zsh" => "bash",
        "yml" => "yaml",
        "md" | "mdx" => "markdown",
        "rs" => "rust",
        "golang" => "go",
        "cs" | "c#" => "csharp",
        "c++" => "cpp",
        "objc" => "objectivec",
        "tex" => "latex",
        "vim" => "viml",
        "dockerfile" | "docker" => "docker",
        "astro" => "html",
        "prisma" => "graphql",
        "dotenv" => "env",
        "shellsession" => "console",
        _ => return lang,
    };
    mapped.to_owned()
}

/// Glob matching for lexer file patterns: `*`, `?` and `[...]` classes.
fn glob_match(pattern: &str, name: &str) -> bool {
    fn go(p: &[char], n: &[char]) -> bool {
        match p.first() {
            None => n.is_empty(),
            Some('*') => (0..=n.len()).any(|i| go(&p[1..], &n[i..])),
            Some('?') => !n.is_empty() && go(&p[1..], &n[1..]),
            Some('[') => {
                let Some(close) = p.iter().position(|c| *c == ']') else {
                    return !n.is_empty() && n[0] == '[' && go(&p[1..], &n[1..]);
                };
                let Some(&c) = n.first() else { return false };
                let class = &p[1..close];
                let (neg, class) = match class.first() {
                    Some('!') | Some('^') => (true, &class[1..]),
                    _ => (false, class),
                };
                let mut hit = false;
                let mut i = 0;
                while i < class.len() {
                    if i + 2 < class.len() && class[i + 1] == '-' {
                        hit |= class[i] <= c && c <= class[i + 2];
                        i += 3;
                    } else {
                        hit |= class[i] == c;
                        i += 1;
                    }
                }
                hit != neg && go(&p[close + 1..], &n[1..])
            }
            Some(&c) => !n.is_empty() && n[0] == c && go(&p[1..], &n[1..]),
        }
    }
    let p: Vec<char> = pattern.chars().collect();
    let n: Vec<char> = name.chars().collect();
    go(&p, &n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_ranges() {
        assert_eq!(parse_line_ranges("1, 3-5,x,7-6,0"), vec![(1, 1), (3, 5)]);
    }

    #[test]
    fn lexer_index_loads_on_first_use() {
        let reg = Registry::new();
        let (theme, unknown) = reg.resolve_theme("", "");
        assert!(unknown.is_empty());
        assert!(!reg.theme_css(&theme).is_empty());
        assert!(reg.index.get().is_none(), "themes alone leave the lexers");
        assert!(!reg.highlight("let x = 1;", "rust", "", false).is_empty());
        assert!(reg.index.get().is_some());
    }

    #[test]
    fn globs() {
        assert!(glob_match("*.ts", "filename.ts"));
        assert!(glob_match("*.[ch]", "a.h"));
        assert!(!glob_match("*.[ch]", "a.x"));
        assert!(glob_match("Makefile*", "Makefile.am"));
    }
}
