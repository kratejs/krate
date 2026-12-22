//! Chroma's regex lexer, run on its own rule tables.
//!
//! A lexer is a set of states, each an ordered list of rules. At every
//! position the rules of the state on top of the stack are tried in order,
//! anchored there; the first that matches emits its tokens (a token class,
//! one class per capture group, or the tokens of another lexer over a
//! group), changes the stack and advances. Where nothing matches, one
//! character is an error token, except that a newline outside the root
//! state resets the stack to it. These are chroma's (Pygments') rules, so
//! the tokens, and the classes the HTML carries, are the ones chroma
//! produces.
//!
//! Patterns were translated from regexp2 (.NET) syntax by the exporter.
//! Most compile to regex-automata and run anchored without backtracking;
//! those with lookaround or backreferences use fancy-regex with `\G`. A
//! pattern that exceeds fancy-regex's backtracking limit does not match,
//! as chroma's 250 ms match timeout does.

use std::sync::{Arc, OnceLock};

use regex_automata::util::captures::Captures;
use regex_automata::{Anchored, Input, meta};

use crate::data::{EmitData, RuleData};
use crate::{Registry, Token};

/// A compiled rule pattern.
pub(crate) enum Matcher {
    /// The empty pattern: matches the empty string.
    Empty,
    Fast(meta::Regex),
    Fancy(fancy_regex::Regex),
    /// A pattern neither engine accepts: never matches.
    Never,
}

impl Matcher {
    pub(crate) fn new(pattern: &str) -> Self {
        if pattern.is_empty() {
            return Matcher::Empty;
        }
        if let Ok(re) = meta::Regex::new(pattern) {
            return Matcher::Fast(re);
        }
        match fancy_regex::Regex::new(&format!(r"\G(?:{pattern})")) {
            Ok(re) => Matcher::Fancy(re),
            Err(_) => Matcher::Never,
        }
    }

    pub(crate) fn compiles(&self) -> bool {
        !matches!(self, Matcher::Never)
    }

    /// The groups of a match at `pos` (group 0 first; a group that did not
    /// participate is empty, as in regexp2).
    fn match_at<'t>(&self, text: &'t str, pos: usize) -> Option<Vec<&'t str>> {
        match self {
            Matcher::Empty => Some(vec![""]),
            Matcher::Never => None,
            Matcher::Fast(re) => {
                let input = Input::new(text)
                    .span(pos..text.len())
                    .anchored(Anchored::Yes);
                let mut caps: Captures = re.create_captures();
                re.search_captures(&input, &mut caps);
                if !caps.is_match() {
                    return None;
                }
                Some(
                    (0..caps.group_len())
                        .map(|i| caps.get_group(i).map_or("", |s| &text[s.range()]))
                        .collect(),
                )
            }
            Matcher::Fancy(re) => {
                let caps = re.captures_from_pos(text, pos).ok()??;
                let m = caps.get(0)?;
                if m.start() != pos {
                    return None;
                }
                Some(
                    (0..caps.len())
                        .map(|i| caps.get(i).map_or("", |m| m.as_str()))
                        .collect(),
                )
            }
        }
    }
}

/// What a rule emits.
pub(crate) enum Emit {
    Nothing,
    /// A token class (an index into the class list), or Ignore.
    Token(Option<u16>),
    ByGroups(Vec<Emit>),
    UsingSelf(usize),
    Using(String),
    UsingByGroup {
        name_group: usize,
        code_group: usize,
        emits: Vec<Emit>,
    },
    /// Another lexer, with one token class renamed.
    UsingMap {
        lexer: String,
        from: u16,
        to: u16,
    },
}

pub(crate) struct Rule {
    pattern: String,
    /// Compiled when the rule is first tried: building the patterns of a
    /// whole language takes longer than lexing with the few states a page
    /// reaches.
    matcher: OnceLock<Matcher>,
    emit: Emit,
    /// Stack steps: a state index pushes it, -1 pops, -2 pushes the current
    /// state again.
    steps: Vec<i32>,
}

impl Rule {
    fn matcher(&self) -> &Matcher {
        self.matcher.get_or_init(|| Matcher::new(&self.pattern))
    }
}

/// A lexer with its rules.
pub struct Lexer {
    pub(crate) name: String,
    pub(crate) ensure_nl: bool,
    pub(crate) frontmatter: bool,
    pub(crate) states: Vec<Vec<Rule>>,
}

const MUT_POP: i32 = -1;
const MUT_SELF: i32 = -2;

impl Lexer {
    pub(crate) fn compile(
        name: &str,
        ensure_nl: bool,
        frontmatter: bool,
        rules: Vec<Vec<RuleData>>,
        class_index: &dyn Fn(&str) -> Option<u16>,
    ) -> Self {
        let states = rules
            .into_iter()
            .map(|rs| {
                rs.into_iter()
                    .map(|r| Rule {
                        pattern: r.0,
                        matcher: OnceLock::new(),
                        emit: Emit::from_data(&r.1, class_index),
                        steps: r.2.unwrap_or_default(),
                    })
                    .collect()
            })
            .collect();
        Lexer {
            name: name.to_owned(),
            ensure_nl,
            frontmatter,
            states,
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Rule patterns neither regex engine accepts (those rules never
    /// match).
    pub fn broken_patterns(&self) -> usize {
        self.states
            .iter()
            .flatten()
            .filter(|r| !r.matcher().compiles())
            .count()
    }
}

impl Emit {
    fn from_data(d: &EmitData, class_index: &dyn Fn(&str) -> Option<u16>) -> Emit {
        match d {
            EmitData::Null => Emit::Nothing,
            EmitData::Class(c) => Emit::Token(u16::try_from(*c).ok()),
            EmitData::Composite(items) => {
                let kind = items
                    .first()
                    .and_then(serde_json::Value::as_i64)
                    .unwrap_or(-1);
                let sub = |v: &serde_json::Value| -> Emit {
                    serde_json::from_value::<EmitData>(v.clone())
                        .map(|d| Emit::from_data(&d, class_index))
                        .unwrap_or(Emit::Nothing)
                };
                let int = |i: usize| {
                    items
                        .get(i)
                        .and_then(serde_json::Value::as_i64)
                        .unwrap_or(0)
                };
                let string = |i: usize| {
                    items
                        .get(i)
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("")
                        .to_owned()
                };
                match kind {
                    0 => Emit::ByGroups(items[1..].iter().map(sub).collect()),
                    1 => Emit::UsingSelf(int(1) as usize),
                    2 => Emit::Using(string(1)),
                    3 => Emit::UsingByGroup {
                        name_group: int(1) as usize,
                        code_group: int(2) as usize,
                        emits: items[3..].iter().map(sub).collect(),
                    },
                    4 => Emit::UsingMap {
                        lexer: string(1),
                        from: class_index(&string(2)).unwrap_or(0),
                        to: class_index(&string(3)).unwrap_or(0),
                    },
                    _ => Emit::Nothing,
                }
            }
        }
    }
}

/// One run of a lexer over a text.
pub(crate) struct Run<'r> {
    pub(crate) registry: &'r Registry,
    pub(crate) error_class: u16,
    pub(crate) text_class: u16,
}

impl Run<'_> {
    /// Tokenises `text` from `state` (an index). Nested runs (another
    /// lexer over a group) do not add the final newline some lexers need.
    pub(crate) fn tokenise(
        &self,
        lexer: &Arc<Lexer>,
        text: &str,
        state: usize,
        nested: bool,
        out: &mut Vec<Token>,
    ) {
        if lexer.frontmatter
            && !nested
            && let Some((fm, rest)) = split_frontmatter(text)
            && let Some(yaml) = self.registry.lexer("YAML")
        {
            self.tokenise(&yaml, fm, 0, nested, out);
            self.tokenise(lexer, rest, state, nested, out);
            return;
        }
        let owned;
        // The newline added for lexers that need one is seen by the
        // patterns but not lexed.
        let end = text.len();
        let text = if !nested && lexer.ensure_nl && !text.ends_with('\n') {
            owned = format!("{text}\n");
            owned.as_str()
        } else {
            text
        };
        let mut stack = vec![state];
        let mut pos = 0;
        let mut empty_runs = 0;
        while pos < end && !stack.is_empty() {
            let cur = *stack.last().unwrap_or(&state);
            let rules = lexer.states.get(cur).map_or(&[][..], Vec::as_slice);
            let found = rules
                .iter()
                .find_map(|r| r.matcher().match_at(text, pos).map(|g| (r, g)));
            let Some((rule, groups)) = found.filter(|(_, g)| !g[0].is_empty() || empty_runs < 64)
            else {
                // Nothing matched: an error character, or a newline that
                // resets the stack.
                let ch = text[pos..].chars().next().unwrap_or('\n');
                if ch == '\n' && cur != state {
                    stack = vec![state];
                    empty_runs = 0;
                    continue;
                }
                out.push(Token {
                    class: self.error_class,
                    text: ch.to_string(),
                });
                pos += ch.len_utf8();
                empty_runs = 0;
                continue;
            };
            if groups[0].is_empty() {
                empty_runs += 1;
            } else {
                empty_runs = 0;
            }
            pos += groups[0].len();
            for &step in &rule.steps {
                match step {
                    MUT_POP => {
                        stack.pop();
                    }
                    MUT_SELF => stack.push(cur),
                    s => stack.push(s as usize),
                }
            }
            self.emit(lexer, &rule.emit, &groups, out);
        }
        if pos < text.len() && stack.is_empty() {
            out.push(Token {
                class: self.error_class,
                text: text[pos..].to_owned(),
            });
        }
    }

    fn emit(&self, lexer: &Arc<Lexer>, emit: &Emit, groups: &[&str], out: &mut Vec<Token>) {
        match emit {
            Emit::Nothing | Emit::Token(None) => {}
            Emit::Token(Some(c)) => out.push(Token {
                class: *c,
                text: groups[0].to_owned(),
            }),
            Emit::ByGroups(emits) => {
                if emits.len() + 1 != groups.len() {
                    out.push(Token {
                        class: self.error_class,
                        text: groups[0].to_owned(),
                    });
                    return;
                }
                for (e, g) in emits.iter().zip(&groups[1..]) {
                    self.emit(lexer, e, &[g], out);
                }
            }
            Emit::UsingSelf(state) => self.tokenise(lexer, groups[0], *state, true, out),
            Emit::Using(name) => match self.registry.lexer(name) {
                Some(l) => self.tokenise(&l, groups[0], 0, true, out),
                None => out.push(Token {
                    class: self.text_class,
                    text: groups[0].to_owned(),
                }),
            },
            Emit::UsingByGroup {
                name_group,
                code_group,
                emits,
            } => {
                let sub = groups.get(*name_group).and_then(|n| self.registry.lexer(n));
                for (i, g) in groups[1..].iter().enumerate() {
                    if i + 1 == *code_group
                        && let Some(l) = &sub
                    {
                        let code = groups[*code_group];
                        self.tokenise(l, code, 0, false, out);
                    } else if let Some(e) = emits.get(i) {
                        self.emit(lexer, e, &[g], out);
                    }
                }
            }
            Emit::UsingMap {
                lexer: name,
                from,
                to,
            } => match self.registry.lexer(name) {
                Some(l) => {
                    let start = out.len();
                    self.tokenise(&l, groups[0], 0, true, out);
                    for t in &mut out[start..] {
                        if t.class == *from {
                            t.class = *to;
                        }
                    }
                }
                None => out.push(Token {
                    class: *to,
                    text: groups[0].to_owned(),
                }),
            },
        }
    }
}

/// A leading YAML frontmatter block (`---` lines) and the rest.
fn split_frontmatter(text: &str) -> Option<(&str, &str)> {
    if !(text.starts_with("---\n") || text.starts_with("---\r\n")) {
        return None;
    }
    let mut pos = text.find('\n')? + 1;
    while pos < text.len() {
        let next = text[pos..].find('\n')?;
        let line_end = pos + next;
        if text[pos..line_end].trim_end_matches('\r') == "---" {
            return Some((&text[..line_end + 1], &text[line_end + 1..]));
        }
        pos = line_end + 1;
    }
    None
}
