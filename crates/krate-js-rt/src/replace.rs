//! `replace` in texts of ASCII, on the text itself: no array for each match,
//! and nothing is copied when nothing matches.

use crate::builtins::named;
use crate::matcher::State;
use crate::object::{Kind, Regex};
use crate::rt::Cx;
use crate::value::{Builder, JsStr, R, V, View};
use std::ops::Range;

/// What is looked for.
#[derive(Clone, Copy)]
pub(crate) enum What<'g> {
    Text(&'g JsStr),
    Regex(&'g Regex),
}

/// A piece of a replacement with `$`.
enum Piece<'t> {
    Text(&'t str),
    Whole,
    Before,
    After,
    Group(usize),
    Name(&'t str),
}

/// `GetSubstitution` read ahead: which pieces there are depends on the
/// expression alone. `groups` counts its groups.
fn pieces(by: &str, groups: usize, named: bool) -> Vec<Piece<'_>> {
    let mut out = Vec::new();
    let mut left = by;
    while let Some(at) = left.find('$') {
        if at > 0 {
            out.push(Piece::Text(&left[..at]));
        }
        let after = &left[at + 1..];
        let digit = |i: usize| after.as_bytes().get(i).filter(|b| b.is_ascii_digit());
        let digits = [digit(0), digit(1)].map(|b| b.map(|b| usize::from(b - b'0')));
        let group = match digits {
            [Some(a), Some(b)] if (1..=groups).contains(&(a * 10 + b)) => Some((a * 10 + b, 2)),
            [Some(a), _] if (1..=groups).contains(&a) => Some((a, 1)),
            _ => None,
        };
        let name = after.strip_prefix('<').filter(|_| named);
        let (piece, used) = match (after.as_bytes().first(), group) {
            (_, Some((n, used))) => (Piece::Group(n), used),
            (Some(b'$'), _) => (Piece::Text("$"), 1),
            (Some(b'&'), _) => (Piece::Whole, 1),
            (Some(b'`'), _) => (Piece::Before, 1),
            (Some(b'\''), _) => (Piece::After, 1),
            _ => match name.and_then(|n| n.split_once('>')) {
                Some((name, _)) => (Piece::Name(name), name.len() + 2),
                None => (Piece::Text("$"), 0),
            },
        };
        out.push(piece);
        left = &after[used..];
    }
    if !left.is_empty() {
        out.push(Piece::Text(left));
    }
    out
}

/// Where the matches are: the next one from a place on, its groups in the
/// state.
struct Search<'g> {
    text: &'g str,
    what: What<'g>,
    st: State,
    at: usize,
}

impl Search<'_> {
    fn next(&mut self) -> Option<Range<usize>> {
        if self.at > self.text.len() {
            return None;
        }
        let m = match self.what {
            What::Regex(r) => r
                .find(View::Ascii(self.text), self.at, false, &mut self.st)
                .then(|| self.st.group(0))??,
            What::Text(x) => {
                // A text that is not ASCII is in none that is.
                let x = x.ascii()?;
                let at = self.at + self.text[self.at..].find(x)?;
                at..at + x.len()
            }
        };
        self.at = m.end + usize::from(m.is_empty());
        Some(m)
    }

    /// The groups besides the whole match.
    fn groups(&self) -> usize {
        self.st.groups().saturating_sub(1)
    }

    fn names(&self) -> &[(String, usize)] {
        match self.what {
            What::Regex(r) => &r.names,
            What::Text(_) => &[],
        }
    }
}

#[derive(Clone, Copy)]
enum By<'g> {
    Call(V<'g>),
    Text(&'g str),
}

/// `s.replace(what, by)`, and all of them with `all`. `None` when a text is
/// not ASCII, before anything ran that a script could see.
pub(crate) fn replace<'g>(
    cx: Cx<'g>,
    s: &'g JsStr,
    what: What<'g>,
    by: V<'g>,
    all: bool,
) -> Option<R<'g>> {
    let text = s.ascii()?;
    let by = match by {
        V::Str(b) => By::Text(b.ascii()?),
        V::Obj(o) if matches!(o.kind, Kind::Func(..)) => By::Call(by),
        _ => return None,
    };
    let mut st = cx.matching.take();
    st.slots.clear();
    let mut found = Search {
        text,
        what,
        st,
        at: 0,
    };
    let r = put(cx, s, &mut found, by, all);
    cx.matching.replace(found.st);
    Some(r)
}

fn put<'g>(
    cx: Cx<'g>,
    s: &'g JsStr,
    found: &mut Search<'g>,
    by: By<'g>,
    all: bool,
) -> R<'g> {
    let text = found.text;
    let part = |r: Option<Range<usize>>| match r {
        Some(r) => cx.ascii(&text[r]),
        None => V::Undef,
    };
    let mut out = Builder::default();
    let mut done = 0;
    let mut any = false;
    let mut plan = None;
    let mut args = Vec::new();
    while let Some(at) = found.next() {
        any = true;
        out.ascii(&text[done..at.start]);
        done = at.end;
        match by {
            By::Call(f) => {
                args.clear();
                args.push(cx.ascii(&text[at.clone()]));
                args.extend((1..=found.groups()).map(|i| part(found.st.group(i))));
                args.push(V::Num(at.start as f64));
                args.push(V::Str(s));
                if !found.names().is_empty() {
                    let groups = V::Obj(cx.alloc(None, Kind::Plain));
                    for (name, i) in found.names() {
                        named(cx, groups, name, part(found.st.group(*i)))?;
                    }
                    args.push(groups);
                }
                let r = cx.call(f, V::Undef, &args)?;
                out.js(cx.to_js(r)?);
            }
            By::Text(by) if !by.contains('$') => out.ascii(by),
            By::Text(by) => {
                let plan = plan.get_or_insert_with(|| {
                    pieces(by, found.groups(), !found.names().is_empty())
                });
                for p in plan.iter() {
                    let range = match p {
                        Piece::Text(t) => {
                            out.ascii(t);
                            continue;
                        }
                        Piece::Whole => Some(at.clone()),
                        Piece::Before => Some(0..at.start),
                        Piece::After => Some(at.end..text.len()),
                        Piece::Group(n) => found.st.group(*n),
                        Piece::Name(n) => {
                            let named = |x: &&(String, usize)| x.0 == *n;
                            let mut all = found.names().iter().filter(named);
                            all.find_map(|x| found.st.group(x.1))
                        }
                    };
                    if let Some(r) = range {
                        out.ascii(&text[r]);
                    }
                }
            }
        }
        if !all {
            break;
        }
    }
    if !any {
        return Ok(V::Str(s));
    }
    out.ascii(&text[done..]);
    Ok(cx.text(out.finish()))
}
