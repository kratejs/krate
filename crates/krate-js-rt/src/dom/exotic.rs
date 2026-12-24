use super::element::tokens;
use super::*;

/// Members that are not in a shape.
impl<'g> Ctx<'g> {
    pub(crate) fn host_index(&'g self, h: &HostKind<'g>, n: f64) -> Option<V<'g>> {
        let i = n as usize;
        match h {
            HostKind::List(l) => l.get(i),
            HostKind::Select(from) => {
                let found = host(self).query(from.0, &from.1, 0).unwrap_or_default();
                found.get(i).map(|c| node(self, *c))
            }
            HostKind::Children(id, elements) => {
                let c = host(self).child_at(*id, i as u32, *elements);
                c.map(|c| node(self, c))
            }
            HostKind::ClassList(id, name) => tokens(self, *id, name.name()).get(i).map(|t| self.str(t)),
            _ => None,
        }
    }

    pub(crate) fn host_own(
        &'g self,
        _o: &'g Obj<'g>,
        h: &HostKind<'g>,
        a: Atom,
    ) -> R<'g, Option<V<'g>>> {
        if a.is_symbol() {
            return Ok(None);
        }
        Ok(match h {
            HostKind::List(_) | HostKind::Children(..) | HostKind::Select(..) => {
                if a == self.names.length {
                    let n = match h {
                        HostKind::List(l) => l.len(),
                        HostKind::Children(id, elements) => {
                            host(self).child_count(*id, *elements) as usize
                        }
                        HostKind::Select(from) => host(self).query(from.0, &from.1, 0).map_or(0, |l| l.len()),
                        _ => 0,
                    };
                    return Ok(Some(V::Num(n as f64)));
                }
                self.atom_index(a)
                    .and_then(|i| self.host_index(h, i as f64))
            }
            HostKind::ClassList(..) => self
                .atom_index(a)
                .and_then(|i| self.host_index(h, i as f64)),
            HostKind::Dataset(id) => {
                let n = data_name(&self.atom_name(a));
                host(self).attribute(*id, &n).map(|s| self.str(&s))
            }
            HostKind::Style(id) | HostKind::Computed(id) => {
                let n = self.atom_name(a);
                if self.proto(P::Host(H::Style)).shape().find(a).is_some() || n == "constructor"
                {
                    return Ok(None);
                }
                let inline = matches!(h, HostKind::Style(_));
                let text = || host(self).attribute(*id, "style").unwrap_or_default();
                if n == "cssText" {
                    return Ok(Some(self.str(&if inline { text() } else { String::new() })));
                }
                if n == "length" && inline {
                    return Ok(Some(V::Num(declarations(&text()).len() as f64)));
                }
                let n = css_name(&n);
                Some(self.str(&if inline {
                    value_of(&text(), &n)
                } else {
                    host(self).style(*id, &n)
                }))
            }
            _ => None,
        })
    }

    pub(crate) fn host_set(
        &'g self,
        _o: &'g Obj<'g>,
        h: &HostKind<'g>,
        a: Atom,
        x: V<'g>,
    ) -> R<'g, bool> {
        if a.is_symbol() {
            return Ok(false);
        }
        match h {
            HostKind::Dataset(id) => {
                let (n, v) = (data_name(&self.atom_name(a)), self.to_js(x)?);
                put_attribute(self, *id, &n, Some(&v.utf8()));
                Ok(true)
            }
            HostKind::Style(id) => {
                let (n, v) = (
                    self.atom_name(a),
                    if x.nullish() {
                        String::new()
                    } else {
                        self.to_string(x)?
                    },
                );
                if n == "cssText" {
                    put_attribute(self, *id, "style", Some(&v));
                    host(self).normalize_style(*id);
                } else {
                    put_style(self, *id, &css_name(&n), &v);
                }
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    pub(crate) fn host_delete(
        &'g self,
        _o: &'g Obj<'g>,
        h: &HostKind<'g>,
        a: Atom,
    ) -> R<'g, Option<bool>> {
        if let HostKind::Dataset(id) = h {
            let n = data_name(&self.atom_name(a));
            put_attribute(self, *id, &n, None);
            return Ok(Some(true));
        }
        Ok(None)
    }

    pub(crate) fn host_keys(&'g self, _o: &'g Obj<'g>, h: &HostKind<'g>) -> Vec<Atom> {
        match h {
            HostKind::List(l) => (0..l.len()).map(|i| self.index_atom(i)).collect(),
            _ => Vec::new(),
        }
    }
}

/// `fooBar` to `data-foo-bar`.
fn data_name(n: &str) -> String {
    format!("data-{}", css_name(n))
}
fn css_name(n: &str) -> String {
    if n.starts_with("--") {
        return n.to_string();
    }
    let mut s = String::new();
    for c in n.chars() {
        if c.is_ascii_uppercase() {
            s.push('-');
        }
        s.push(c.to_ascii_lowercase());
    }
    s
}

/// The declarations of a block as the engine serializes it: name, value, and
/// whether it is important.
pub(super) fn declarations(text: &str) -> Vec<(&str, &str, bool)> {
    let mut out = Vec::new();
    let (mut depth, mut quote, mut start) = (0i32, None, 0);
    let mut escaped = false;
    for (i, c) in text.char_indices().chain([(text.len(), ';')]) {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == q {
                quote = None;
            }
            if i < text.len() {
                continue;
            }
        }
        match c {
            '"' | '\'' => quote = Some(c),
            '(' => depth += 1,
            ')' => depth -= 1,
            ';' if depth <= 0 || i == text.len() => {
                if let Some((name, value)) = text[start..i].split_once(':') {
                    let value = value.trim();
                    let (value, important) = match value.strip_suffix("important") {
                        Some(v) if v.trim_end().ends_with('!') => {
                            (v.trim_end().trim_end_matches('!').trim_end(), true)
                        }
                        _ => (value, false),
                    };
                    out.push((name.trim(), value, important));
                }
                start = i + 1;
            }
            _ => {}
        }
    }
    out
}

pub(super) fn value_of(text: &str, name: &str) -> String {
    let all = declarations(text);
    let found = all.iter().rev().find(|d| d.0 == name);
    found.map_or(String::new(), |d| d.1.to_string())
}
