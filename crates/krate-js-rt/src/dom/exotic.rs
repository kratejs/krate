use super::*;

/// Members that are not in a shape.
impl<'g> Ctx<'g> {
    pub(crate) fn host_index(&'g self, h: &HostKind<'g>, n: f64) -> Option<V<'g>> {
        let i = n as usize;
        match h {
            HostKind::List(l) => l.get(i).copied(),
            HostKind::Children(id, elements) => {
                let c = host(self).child_at(*id, i as u32, *elements);
                c.map(|c| node(self, c))
            }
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
            HostKind::List(_) | HostKind::Children(..) => {
                if a == self.names.length {
                    let n = match h {
                        HostKind::List(l) => l.len(),
                        HostKind::Children(id, elements) => {
                            host(self).child_count(*id, *elements) as usize
                        }
                        _ => 0,
                    };
                    return Ok(Some(V::Num(n as f64)));
                }
                self.atom_index(a)
                    .and_then(|i| self.host_index(h, i as f64))
            }
            HostKind::Dataset(id) => {
                let n = data_name(&self.atom_name(a));
                host(self).attribute(*id, &n).map(|s| self.str(&s))
            }
            HostKind::Style(id) => {
                let n = self.atom_name(a);
                if self.proto(P::Host(H::Style)).shape.get().find(a).is_some() || n == "constructor"
                {
                    return Ok(None);
                }
                if n == "cssText" {
                    return Ok(Some(
                        self.str(&host(self).attribute(*id, "style").unwrap_or_default()),
                    ));
                }
                Some(self.str(&host(self).style(*id, &css_name(&n))))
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
                    host(self).set_style(*id, &css_name(&n), &v);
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
