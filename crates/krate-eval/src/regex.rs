//! Regular expression compilation.
//!
//! Patterns are validated twice: oxc's spec-conformant ECMAScript pattern
//! parser decides whether the pattern is a SyntaxError, and `regress` (a
//! backtracking engine with ECMAScript semantics, including UTF-16 and
//! non-unicode matching) runs it. When the two disagree the evaluator
//! declines. A static check rejects repeated alternatives, nested variable
//! quantifiers and backreferences. Other patterns run only when estimated
//! work fits the budget. The engine has no execution step limit.

use std::sync::Arc;

use oxc_allocator::Allocator;
use oxc_regular_expression::{LiteralParser, Options, ast};

/// The parsed `flags` of a RegExp.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RegexFlags {
    pub has_indices: bool,
    pub global: bool,
    pub ignore_case: bool,
    pub multiline: bool,
    pub dot_all: bool,
    pub unicode: bool,
    pub unicode_sets: bool,
    pub sticky: bool,
}

impl RegexFlags {
    /// Parses a flags string; None is a SyntaxError.
    pub fn parse(s: &str) -> Option<Self> {
        let mut f = Self::default();
        for c in s.chars() {
            let slot = match c {
                'd' => &mut f.has_indices,
                'g' => &mut f.global,
                'i' => &mut f.ignore_case,
                'm' => &mut f.multiline,
                's' => &mut f.dot_all,
                'u' => &mut f.unicode,
                'v' => &mut f.unicode_sets,
                'y' => &mut f.sticky,
                _ => return None,
            };
            if *slot {
                return None;
            }
            *slot = true;
        }
        if f.unicode && f.unicode_sets {
            return None;
        }
        Some(f)
    }

    /// The canonical flags string, in the order RegExp.prototype.flags uses.
    pub fn as_string(self) -> String {
        let mut s = String::new();
        for (on, c) in [
            (self.has_indices, 'd'),
            (self.global, 'g'),
            (self.ignore_case, 'i'),
            (self.multiline, 'm'),
            (self.dot_all, 's'),
            (self.unicode, 'u'),
            (self.unicode_sets, 'v'),
            (self.sticky, 'y'),
        ] {
            if on {
                s.push(c);
            }
        }
        s
    }

    /// True when the pattern matches by code point rather than code unit.
    pub fn full_unicode(self) -> bool {
        self.unicode || self.unicode_sets
    }
}

/// A compiled, immutable regular expression; shared between threads.
#[derive(Debug)]
pub struct CompiledRegex {
    pub regex: regress::Regex,
    pub source: String,
    pub flags: RegexFlags,
    /// Group names by capture index (index 0 is the whole match).
    pub group_names: Vec<Option<String>>,
    /// Number of variable-count quantifiers, the exponent of the matching
    /// time bound. None when the pattern can backtrack exponentially.
    pub cost_exponent: Option<u32>,
    repeat_work: u64,
}

impl CompiledRegex {
    /// True when estimated work for `len` code units fits the budget.
    pub fn affordable(&self, len: usize, budget: f64) -> bool {
        let Some(k) = self.cost_exponent else {
            return false;
        };
        let n = (len as f64).max(1.0) + 1.0;
        n.powi(k as i32 + 1) * self.repeat_work.max(1) as f64 <= budget
    }
}

/// Why a pattern did not compile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegexError {
    /// Both parsers reject it: JavaScript throws a SyntaxError.
    Syntax,
    /// The parsers disagree or a feature is unsupported: decline.
    Unsupported,
}

/// Compiles `pattern` with `flags`.
pub fn compile(pattern: &str, flags: &str) -> Result<CompiledRegex, RegexError> {
    let Some(parsed_flags) = RegexFlags::parse(flags) else {
        return Err(RegexError::Syntax);
    };
    let regress_flags = regress::Flags {
        icase: parsed_flags.ignore_case,
        multiline: parsed_flags.multiline,
        dot_all: parsed_flags.dot_all,
        unicode: parsed_flags.unicode,
        unicode_sets: parsed_flags.unicode_sets,
        ..regress::Flags::default()
    };
    // Annex B reads `\u{..}`, `\p{..}` and `\k` as identity escapes outside
    // unicode mode; the engine reads them as unicode syntax.
    if !parsed_flags.full_unicode()
        && (pattern.contains("\\u{") || pattern.contains("\\p") || pattern.contains("\\P"))
    {
        return Err(RegexError::Unsupported);
    }
    let engine = regress::Regex::with_flags(pattern, regress_flags);
    let alloc = Allocator::default();
    let oxc_flags: String = [
        (parsed_flags.unicode, 'u'),
        (parsed_flags.unicode_sets, 'v'),
    ]
    .iter()
    .filter(|(on, _)| *on)
    .map(|(_, c)| *c)
    .collect();
    let parsed = LiteralParser::new(&alloc, pattern, Some(&oxc_flags), Options::default()).parse();
    let (regex, ast) = match (engine, parsed) {
        (Ok(r), Ok(a)) => (r, a),
        (Err(_), Err(_)) => return Err(RegexError::Syntax),
        _ => return Err(RegexError::Unsupported),
    };
    let mut info = PatternInfo::default();
    info.disjunction(&ast.body, 1);
    if info.unsupported {
        return Err(RegexError::Unsupported);
    }
    let mut seen = rustc_hash::FxHashSet::default();
    for name in info.names.iter().flatten() {
        if !seen.insert(name.as_str()) {
            return Err(RegexError::Unsupported);
        }
    }
    let mut group_names = vec![None];
    group_names.extend(info.names);
    Ok(CompiledRegex {
        regex,
        source: escape_source(pattern),
        flags: parsed_flags,
        group_names,
        repeat_work: info.repeat_work,
        cost_exponent: (!info.exponential).then_some(info.variable_quantifiers),
    })
}

#[derive(Default)]
struct PatternInfo {
    names: Vec<Option<String>>,
    repeat_work: u64,
    variable_quantifiers: u32,
    exponential: bool,
    unsupported: bool,
}

impl PatternInfo {
    fn disjunction(&mut self, d: &ast::Disjunction<'_>, copies: u64) {
        if copies > 1 && d.body.len() > 1 {
            self.exponential = true;
        }
        for alt in &d.body {
            for term in &alt.body {
                self.term(term, copies);
            }
        }
    }

    fn term(&mut self, t: &ast::Term<'_>, copies: u64) {
        match t {
            ast::Term::BoundaryAssertion(b) => {
                if matches!(
                    b.kind,
                    ast::BoundaryAssertionKind::StartBuffer
                        | ast::BoundaryAssertionKind::EndBuffer
                        | ast::BoundaryAssertionKind::EndBufferOptionalNewline
                ) {
                    self.unsupported = true;
                }
            }
            ast::Term::LookAroundAssertion(l) => self.disjunction(&l.body, copies),
            ast::Term::Quantifier(q) => {
                let variable = q.max != Some(q.min);
                if variable {
                    if copies > 1 {
                        self.exponential = true;
                    }
                    self.variable_quantifiers += 1;
                }
                // Even exact counts multiply the choices inside a group.
                let count = q.max.unwrap_or(q.min.max(2));
                let repeated = copies.saturating_mul(count);
                self.repeat_work = self.repeat_work.saturating_add(repeated);
                self.term(&q.body, repeated);
            }
            ast::Term::CapturingGroup(g) => {
                self.names.push(g.name.map(|n| n.as_str().to_owned()));
                self.disjunction(&g.body, copies);
            }
            ast::Term::IgnoreGroup(g) => {
                if g.modifiers.is_some() {
                    self.unsupported = true;
                }
                self.disjunction(&g.body, copies);
            }
            ast::Term::IndexedReference(_) | ast::Term::NamedReference(_) => {
                self.exponential = true;
            }
            ast::Term::CharacterClass(c) => {
                if c.strings {
                    // Class strings make a class match several lengths.
                    self.exponential = true;
                }
            }
            ast::Term::UnicodePropertyEscape(u) => {
                if u.strings {
                    self.exponential = true;
                }
            }
            ast::Term::Character(_) | ast::Term::Dot(_) | ast::Term::CharacterClassEscape(_) => {}
        }
    }
}

/// EscapeRegExpPattern: the `source` text for a pattern string.
pub fn escape_source(pattern: &str) -> String {
    if pattern.is_empty() {
        return "(?:)".into();
    }
    let mut out = String::with_capacity(pattern.len());
    let mut in_class = false;
    let mut escaped = false;
    for c in pattern.chars() {
        if escaped {
            escaped = false;
            match c {
                '\n' => out.push('n'),
                '\r' => out.push('r'),
                '\u{2028}' => out.push_str("u2028"),
                '\u{2029}' => out.push_str("u2029"),
                _ => out.push(c),
            }
            continue;
        }
        match c {
            '\\' => {
                escaped = true;
                out.push(c);
            }
            '[' => {
                in_class = true;
                out.push(c);
            }
            ']' => {
                in_class = false;
                out.push(c);
            }
            '/' if !in_class => out.push_str("\\/"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            _ => out.push(c),
        }
    }
    out
}

/// A thread-safe cache of compiled patterns, keyed by (pattern, flags).
type RegexKey = (Box<str>, Box<str>);
type RegexEntry = Result<Arc<CompiledRegex>, RegexError>;

#[derive(Default)]
pub struct RegexCache {
    map: std::sync::RwLock<rustc_hash::FxHashMap<RegexKey, RegexEntry>>,
}

impl std::fmt::Debug for RegexCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RegexCache").finish_non_exhaustive()
    }
}

impl RegexCache {
    /// Returns the compiled pattern, compiling it on first use.
    pub fn get(&self, pattern: &str, flags: &str) -> Result<Arc<CompiledRegex>, RegexError> {
        if let Ok(map) = self.map.read()
            && let Some(hit) = map.get(&(Box::from(pattern), Box::from(flags)))
        {
            return hit.clone();
        }
        let compiled = compile(pattern, flags).map(Arc::new);
        if let Ok(mut map) = self.map.write() {
            map.entry((pattern.into(), flags.into()))
                .or_insert_with(|| compiled.clone());
        }
        compiled
    }
}

#[test]
fn repeated_ambiguity_is_rejected_before_matching() {
    for pattern in [
        "^(a|aa){30}b$",
        "^(a|aa){20,30}b$",
        "^((a?){3}){10}b$",
        "^(?:a{1000}){10000}$",
    ] {
        assert!(
            !compile(pattern, "").unwrap().affordable(45, 5e7),
            "{pattern}"
        );
    }
    assert!(compile("^a{30}b$", "").unwrap().affordable(45, 5e7));
}
