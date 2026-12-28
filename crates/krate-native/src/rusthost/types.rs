//! What the page sees of a Rust type: the TypeScript type of what serde writes
//! or reads. A type that cannot be told is `unknown`, and a warning says where.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;

use krate_diag::{Diagnostic, Severity};
use syn::spanned::Spanned;
use syn::{Fields, GenericArgument, Item, PathArguments, Type};

use super::UNKNOWN;
use super::serde::{Attributes, Case, Way};
use super::source::{Found, Module, Sources, at, segments};

const HINT: &str = "derive Serialize and Deserialize for a type of the project; for one of another crate, return a type of your own";
/// How deep aliases and the arguments of generic types may go.
const DEEP: usize = 24;

/// Where a type is written, with what stands for its parameters.
#[derive(Clone)]
pub struct Scope {
    pub module: Rc<Module>,
    generics: Rc<HashMap<String, (Type, Scope)>>,
    depth: usize,
}

impl Scope {
    pub fn new(module: Rc<Module>) -> Self {
        Self {
            module,
            generics: Rc::default(),
            depth: 0,
        }
    }
}

/// A type of the project with a name in TypeScript. A reference to it in a
/// text is `\u{1}<number><i or o>\u{2}`.
struct Declared {
    name: String,
    module: String,
    docs: String,
    /// What it is for each way, once something used it so.
    into: Option<String>,
    out: Option<String>,
}

impl Declared {
    fn of(&mut self, way: Way) -> &mut Option<String> {
        match way {
            Way::In => &mut self.into,
            Way::Out => &mut self.out,
        }
    }
}

pub struct Types<'s> {
    sources: &'s Sources<'s>,
    all: Vec<Declared>,
    index: HashMap<String, usize>,
    pub warnings: Vec<Diagnostic>,
    told: BTreeSet<(String, i64, i64)>,
}

/// The type arguments of the last part of a path.
pub fn arguments(path: &syn::Path) -> Vec<Type> {
    let last = path.segments.last().map(|s| &s.arguments);
    let Some(PathArguments::AngleBracketed(a)) = last else {
        return Vec::new();
    };
    let types = a.args.iter().filter_map(|a| match a {
        GenericArgument::Type(t) => Some(t.clone()),
        _ => None,
    });
    types.collect()
}

/// `///` comments as text.
pub fn docs(attrs: &[syn::Attribute]) -> String {
    let lines = attrs.iter().filter_map(|a| match &a.meta {
        syn::Meta::NameValue(m) if m.path.is_ident("doc") => match &m.value {
            syn::Expr::Lit(syn::ExprLit {
                lit: syn::Lit::Str(s),
                ..
            }) => Some(s.value().trim().replace("*/", "* /")),
            _ => None,
        },
        _ => None,
    });
    lines.collect::<Vec<_>>().join("\n").trim().to_owned()
}

/// A comment before a declaration.
pub fn comment(docs: &str) -> String {
    match docs.lines().count() {
        0 => String::new(),
        1 => format!("/** {docs} */\n"),
        _ => {
            let lines = docs
                .lines()
                .map(|l| format!(" * {l}").trim_end().to_owned() + "\n");
            format!("/**\n{} */\n", lines.collect::<String>())
        }
    }
}

fn quote(text: &str) -> String {
    serde_json::Value::from(text).to_string()
}

fn key(name: &str) -> String {
    let start = |c: char| c.is_ascii_alphabetic() || c == '_' || c == '$';
    let bare = name.starts_with(start) && name.chars().all(|c| start(c) || c.is_ascii_digit());
    if bare { name.to_owned() } else { quote(name) }
}

fn list(of: &str) -> String {
    if of.contains(['|', '&']) {
        format!("({of})[]")
    } else {
        format!("{of}[]")
    }
}

fn both(a: &str, b: &str) -> String {
    let part = |t: &str| {
        if t.contains('|') {
            format!("({t})")
        } else {
            t.to_owned()
        }
    };
    format!("{} & {}", part(a), part(b))
}

const OR_NULL: &str = " | null";

fn or_null(of: &str) -> String {
    if of == "null" || of.ends_with(OR_NULL) {
        of.to_owned()
    } else {
        format!("{of}{OR_NULL}")
    }
}

/// The members of an object, and the types that are flattened into it.
#[derive(Default)]
struct Members {
    own: Vec<String>,
    flat: Vec<String>,
}

impl Members {
    fn text(&self) -> String {
        let own = format!("{{ {} }}", self.own.join("; "));
        let flat = self.flat.iter();
        match (self.own.is_empty(), self.flat.is_empty()) {
            (true, true) => "Record<string, never>".into(),
            (true, false) => {
                let mut flat = flat.cloned();
                let first = flat.next().unwrap_or_default();
                flat.fold(first, |a, b| both(&a, &b))
            }
            (false, _) => flat.fold(own, |a, b| both(&a, b)),
        }
    }
}

impl<'s> Types<'s> {
    pub fn new(sources: &'s Sources<'s>) -> Self {
        Self {
            sources,
            all: Vec::new(),
            index: HashMap::new(),
            warnings: Vec::new(),
            told: BTreeSet::new(),
        }
    }

    fn unknown(&mut self, scope: &Scope, span: proc_macro2::Span, why: &str) -> String {
        let message = format!("{why}: the page sees it as `unknown`");
        let d = at(&scope.module.file, span, UNKNOWN, message, HINT);
        if self.told.insert((d.file.clone(), d.line, d.col)) {
            self.warnings.push(d.with_severity(Severity::Warning));
        }
        "unknown".into()
    }

    /// What a path means, with the arguments of an alias put in. Gives the
    /// path of a type of another crate, with its arguments.
    fn target(&self, path: &syn::Path, scope: &Scope) -> Target {
        let names = segments(path);
        if let [one] = &names[..]
            && let Some((t, s)) = scope.generics.get(one)
        {
            return Target::Type(Box::new(t.clone()), s.clone());
        }
        match self.sources.resolve(&scope.module, &names) {
            Found::Outside(names) => Target::Outside(names, arguments(path)),
            Found::Unknown => Target::Unknown,
            Found::Item(module, n) => {
                let generics = match &module.items[n] {
                    Item::Type(t) => &t.generics,
                    Item::Struct(s) => &s.generics,
                    Item::Enum(e) => &e.generics,
                    _ => return Target::Unknown,
                };
                let mut given = arguments(path).into_iter();
                let mut own = HashMap::new();
                for p in generics.type_params() {
                    if let Some(t) = given.next().or_else(|| p.default.clone()) {
                        own.insert(p.ident.to_string(), (t, scope.clone()));
                    }
                }
                let inner = Scope {
                    module: module.clone(),
                    generics: Rc::new(own),
                    depth: scope.depth + 1,
                };
                match &module.items[n] {
                    Item::Type(t) => Target::Type(t.ty.clone(), inner),
                    _ => Target::Item(module, n, inner),
                }
            }
        }
    }

    /// The type itself behind parentheses, parameters and aliases.
    pub fn bare(&self, ty: &Type, scope: &Scope) -> (Type, Scope) {
        let (mut ty, mut scope) = (ty.clone(), scope.clone());
        for _ in 0..DEEP {
            ty = match ty {
                Type::Paren(p) => *p.elem,
                Type::Group(g) => *g.elem,
                Type::Path(ref p) if p.qself.is_none() => match self.target(&p.path, &scope) {
                    Target::Type(t, s) => {
                        scope = s;
                        *t
                    }
                    _ => break,
                },
                _ => break,
            };
        }
        (ty, scope)
    }

    /// The path of a type of another crate, with its arguments.
    pub fn outside(&self, ty: &Type, scope: &Scope) -> Option<(Vec<String>, Vec<Type>)> {
        let Type::Path(p) = ty else { return None };
        match self.target(&p.path, scope) {
            Target::Outside(names, arguments) if p.qself.is_none() => Some((names, arguments)),
            _ => None,
        }
    }

    /// The TypeScript type of a Rust one.
    pub fn of(&mut self, ty: &Type, scope: &Scope, way: Way) -> String {
        if scope.depth > DEEP {
            return self.unknown(scope, ty.span(), "the type goes too deep");
        }
        match ty {
            Type::Paren(p) => self.of(&p.elem, scope, way),
            Type::Group(g) => self.of(&g.elem, scope, way),
            Type::Reference(r) => self.of(&r.elem, scope, way),
            Type::Never(_) => "never".into(),
            Type::Tuple(t) if t.elems.is_empty() => "null".into(),
            Type::Tuple(t) => {
                let all: Vec<String> = t.elems.iter().map(|t| self.of(t, scope, way)).collect();
                format!("[{}]", all.join(", "))
            }
            Type::Array(a) => list(&self.of(&a.elem, scope, way)),
            Type::Slice(s) => self.sequence(&s.elem, scope, way),
            Type::Path(p) if p.qself.is_none() => match self.target(&p.path, scope) {
                Target::Type(t, s) => self.of(&t, &s, way),
                Target::Item(module, n, inner) => {
                    self.item(&module, n, &inner, scope, p.span(), way)
                }
                Target::Outside(names, arguments) => {
                    self.foreign(&names, &arguments, scope, p.span(), way)
                }
                Target::Unknown => {
                    let why = format!("`{}` was not found", segments(&p.path).join("::"));
                    self.unknown(scope, p.span(), &why)
                }
            },
            _ => self.unknown(scope, ty.span(), "this type has no form in TypeScript"),
        }
    }

    /// A list, which is binary data when it has bytes.
    fn sequence(&mut self, of: &Type, scope: &Scope, way: Way) -> String {
        let (bare, inner) = self.bare(of, scope);
        let bytes = self
            .outside(&bare, &inner)
            .is_some_and(|(names, _)| names.last().is_some_and(|n| n == "u8"));
        if bytes {
            return "Uint8Array".into();
        }
        list(&self.of(of, scope, way))
    }

    /// A type of another crate.
    fn foreign(
        &mut self,
        names: &[String],
        arguments: &[Type],
        scope: &Scope,
        span: proc_macro2::Span,
        way: Way,
    ) -> String {
        let krate = names.first().map_or("", |n| &**n);
        let last = names.last().map_or("", |n| &**n);
        let text = |t: &str| t.to_owned();
        let std = ["std", "core", "alloc"].contains(&krate);
        let known = match (krate, last) {
            _ if std => match last {
                "bool" => Some("boolean"),
                "u8" | "u16" | "u32" | "u64" | "u128" | "usize" | "i8" | "i16" | "i32" | "i64"
                | "i128" | "isize" | "f32" | "f64" => Some("number"),
                "char" | "str" | "String" | "PathBuf" | "Path" | "IpAddr" | "Ipv4Addr"
                | "Ipv6Addr" | "SocketAddr" | "SocketAddrV4" | "SocketAddrV6" => Some("string"),
                "SystemTime" => Some("Date"),
                "Duration" => Some("{ secs: number; nanos: number }"),
                "PhantomData" => Some("null"),
                "AtomicBool" => Some("boolean"),
                n if n.starts_with("NonZero") || n.starts_with("Atomic") => Some("number"),
                _ => None,
            },
            ("krate", "Date") => Some("Date"),
            ("krate" | "bytes", "Bytes" | "BytesMut") | ("serde_bytes", "ByteBuf" | "Bytes") => {
                Some("Uint8Array")
            }
            // Any JSON. That is not a type that could not be told.
            ("krate" | "serde_json", "Value") => Some("unknown"),
            ("serde_json", "Map") => Some("Record<string, unknown>"),
            ("serde_json", "Number") => Some("number"),
            ("uuid", "Uuid") | ("url", "Url") | ("semver", "Version" | "VersionReq") => {
                Some("string")
            }
            (
                "chrono",
                "DateTime" | "NaiveDate" | "NaiveDateTime" | "NaiveTime" | "Weekday" | "Month",
            )
            | ("jiff", "Timestamp" | "Zoned" | "Date" | "DateTime" | "Time" | "Span") => {
                Some("string")
            }
            _ => None,
        };
        if let Some(known) = known {
            return text(known);
        }
        let of = match arguments {
            [] => None,
            // The state of a hash map is no argument of the value.
            [a, ..] => Some(a),
        };
        match (last, of) {
            ("Option", Some(t)) if std => or_null(&self.of(t, scope, way)),
            ("Vec", Some(t)) if std => self.sequence(t, scope, way),
            ("VecDeque" | "LinkedList" | "HashSet" | "BTreeSet" | "BinaryHeap", Some(t)) if std => {
                list(&self.of(t, scope, way))
            }
            ("IndexSet", Some(t)) => list(&self.of(t, scope, way)),
            ("Box" | "Arc" | "Rc" | "Cow" | "Cell" | "RefCell" | "Mutex" | "RwLock", Some(t))
                if std =>
            {
                self.of(t, scope, way)
            }
            ("Wrapping" | "Saturating" | "Reverse", Some(t)) if std => self.of(t, scope, way),
            ("HashMap" | "BTreeMap" | "IndexMap", Some(_)) if arguments.len() > 1 => {
                // Every key is a string in an object of JavaScript.
                format!("Record<string, {}>", self.of(&arguments[1], scope, way))
            }
            ("Range" | "RangeInclusive", Some(t)) if std => {
                let t = self.of(t, scope, way);
                format!("{{ start: {t}; end: {t} }}")
            }
            ("Result", Some(t)) if std && arguments.len() == 2 => {
                let (t, e) = (self.of(t, scope, way), self.of(&arguments[1], scope, way));
                format!("{{ Ok: {t} }} | {{ Err: {e} }}")
            }
            _ => {
                let why = format!("what serde makes of `{}` is not known", names.join("::"));
                self.unknown(scope, span, &why)
            }
        }
    }

    /// A struct or an enum of the project.
    fn item(
        &mut self,
        module: &Rc<Module>,
        n: usize,
        inner: &Scope,
        outer: &Scope,
        span: proc_macro2::Span,
        way: Way,
    ) -> String {
        let (ident, attrs, generics) = match &module.items[n] {
            Item::Struct(s) => (&s.ident, &s.attrs, &s.generics),
            Item::Enum(e) => (&e.ident, &e.attrs, &e.generics),
            _ => return self.unknown(outer, span, "this is not a type"),
        };
        let own = Attributes::read(attrs);
        if let Some(proxy) = own.proxy.of(way) {
            return self.of(proxy, inner, way);
        }
        if !own.derived(way) {
            let which = match way {
                Way::In => "Deserialize",
                Way::Out => "Serialize",
            };
            let why = format!("`{ident}` does not derive {which}");
            return self.unknown(outer, span, &why);
        }
        // Each use of a generic type with other arguments is a type of its own.
        let mut id = format!("{}::{ident}", module.names.join("::"));
        let mut name = super::source::plain(ident);
        for p in generics.type_params() {
            let Some((t, s)) = inner.generics.get(&p.ident.to_string()) else {
                continue;
            };
            let text = self.of(&t.clone(), &s.clone(), way);
            for part in self
                .shown(&text, false)
                .split(|c: char| !c.is_ascii_alphanumeric())
            {
                name.push_str(&Case::Pascal.field(part));
            }
            id.push('<');
            id.push_str(&text);
        }
        if !generics.params.is_empty() {
            id.push_str(if way == Way::In { ">i" } else { ">o" });
        }
        let at = *self.index.entry(id).or_insert_with(|| {
            self.all.push(Declared {
                name,
                module: module.names.last().cloned().unwrap_or_default(),
                docs: docs(attrs),
                into: None,
                out: None,
            });
            self.all.len() - 1
        });
        if self.all[at].of(way).is_none() {
            // A type may have itself in it.
            *self.all[at].of(way) = Some(String::new());
            let body = match &module.items[n] {
                Item::Struct(s) => self.record(&s.fields, &own, inner, way),
                Item::Enum(e) => self.choice(e, &own, inner, way),
                _ => String::new(),
            };
            *self.all[at].of(way) = Some(body);
        }
        let way = if way == Way::In { 'i' } else { 'o' };
        format!("\u{1}{at}{way}\u{2}")
    }

    fn record(&mut self, fields: &Fields, own: &Attributes, scope: &Scope, way: Way) -> String {
        match fields {
            Fields::Unit => "null".into(),
            Fields::Named(_) => {
                let case = own.rename_all.of(way).copied();
                if own.transparent {
                    let only = fields
                        .iter()
                        .find(|f| !Attributes::read(&f.attrs).skipped(way));
                    return only.map_or("null".into(), |f| self.of(&f.ty, scope, way));
                }
                let members = self.members(fields, own.default, case, scope, way);
                match &own.tag {
                    None => members.text(),
                    Some(tag) => {
                        // Serde writes the name of the struct there, and reads
                        // nothing of it.
                        let mut all = members;
                        if way == Way::Out {
                            all.own.insert(0, format!("{}: string", key(tag)));
                        }
                        all.text()
                    }
                }
            }
            Fields::Unnamed(_) => self.tuple(fields, scope, way),
        }
    }

    /// The fields of a tuple struct or variant. One alone stands for itself.
    fn tuple(&mut self, fields: &Fields, scope: &Scope, way: Way) -> String {
        let mut all = Vec::new();
        for f in fields {
            let a = Attributes::read(&f.attrs);
            if !a.skipped(way) {
                all.push(self.field(f, &a, scope, way));
            }
        }
        match (&all[..], fields.len()) {
            ([one], 1) => one.clone(),
            _ => format!("[{}]", all.join(", ")),
        }
    }

    /// The type of a field, with what converts it.
    fn field(&mut self, f: &syn::Field, a: &Attributes, scope: &Scope, way: Way) -> String {
        match a.with.of(way).map(String::as_str) {
            None if f.attrs.iter().any(|a| a.path().is_ident("cfg")) => self.unknown(
                scope,
                f.span(),
                "a field with `cfg` is not there in every build",
            ),
            None => self.of(&f.ty, scope, way),
            Some("serde_bytes") => "Uint8Array".into(),
            Some(with) => {
                let why = format!("what `{with}` makes of the field is not known");
                self.unknown(scope, f.span(), &why)
            }
        }
    }

    fn members(
        &mut self,
        fields: &Fields,
        all_default: bool,
        case: Option<Case>,
        scope: &Scope,
        way: Way,
    ) -> Members {
        let mut out = Members::default();
        for f in fields {
            let a = Attributes::read(&f.attrs);
            let Some(ident) = f.ident.as_ref().filter(|_| !a.skipped(way)) else {
                continue;
            };
            let mut t = self.field(f, &a, scope, way);
            if a.flatten {
                if t.ends_with(OR_NULL) {
                    t = self.unknown(scope, f.span(), "a flattened Option may be there or not");
                }
                out.flat.push(t);
                continue;
            }
            let ident = super::source::plain(ident);
            let name = a.rename.of(way).cloned();
            let name = name.unwrap_or_else(|| case.map_or(ident.clone(), |c| c.field(&ident)));
            let optional = match way {
                Way::Out => a.skip_if.is_some(),
                // Serde takes a missing Option for None.
                Way::In => {
                    a.default || all_default || (a.with.of(way).is_none() && t.ends_with(OR_NULL))
                }
            };
            if way == Way::Out && a.skip_if.as_deref() == Some("Option::is_none") {
                t = t.strip_suffix(OR_NULL).unwrap_or(&t).to_owned();
            }
            let mark = if optional { "?" } else { "" };
            out.own.push(format!("{}{mark}: {t}", key(&name)));
        }
        out
    }

    fn choice(&mut self, e: &syn::ItemEnum, own: &Attributes, scope: &Scope, way: Way) -> String {
        let mut all: Vec<String> = Vec::new();
        for v in &e.variants {
            let a = Attributes::read(&v.attrs);
            // `other` takes every name that is not known; none is sent for it.
            if a.skipped(way) || (a.other && way == Way::In) {
                continue;
            }
            let ident = super::source::plain(&v.ident);
            let case = own.rename_all.of(way);
            let name = a.rename.of(way).cloned();
            let name =
                quote(&name.unwrap_or_else(|| case.map_or(ident.clone(), |c| c.variant(&ident))));
            let fields = a.rename_all.of(way).or(own.rename_all_fields.of(way));
            let fields = fields.copied();
            let with = a.with.of(way).cloned();
            let value = |types: &mut Self| -> Option<String> {
                if let Some(with) = &with {
                    let why = format!("what `{with}` makes of the variant is not known");
                    return Some(types.unknown(scope, v.span(), &why));
                }
                match &v.fields {
                    Fields::Unit => None,
                    Fields::Named(_) => {
                        let m = types.members(&v.fields, false, fields, scope, way);
                        Some(m.text())
                    }
                    Fields::Unnamed(_) => Some(types.tuple(&v.fields, scope, way)),
                }
            };
            let untagged = own.untagged || a.untagged;
            all.push(match (&own.tag, &own.content) {
                _ if untagged => value(self).unwrap_or_else(|| "null".into()),
                (Some(tag), Some(content)) => match value(self) {
                    None => format!("{{ {}: {name} }}", key(tag)),
                    Some(t) => format!("{{ {}: {name}; {}: {t} }}", key(tag), key(content)),
                },
                (Some(tag), None) => {
                    let tag = format!("{}: {name}", key(tag));
                    match &v.fields {
                        Fields::Named(_) if with.is_none() => {
                            let mut m = self.members(&v.fields, false, fields, scope, way);
                            m.own.insert(0, tag);
                            m.text()
                        }
                        _ => match value(self) {
                            None => format!("{{ {tag} }}"),
                            Some(t) if t == "null" => format!("{{ {tag} }}"),
                            Some(t) => both(&format!("{{ {tag} }}"), &t),
                        },
                    }
                }
                (None, _) => match value(self) {
                    None => name,
                    Some(t) => {
                        let bare = serde_json::from_str::<String>(&name).unwrap_or_default();
                        format!("{{ {}: {t} }}", key(&bare))
                    }
                },
            });
        }
        // Null comes last, where the other types look for it.
        all.sort_by_key(|t| t == "null");
        all.dedup();
        if all.is_empty() {
            "never".into()
        } else {
            all.join(" | ")
        }
    }

    /// A text with names in the place of its references.
    fn shown(&self, text: &str, final_names: bool) -> String {
        let names = final_names.then(|| self.names());
        self.replaced(text, |n, way| match &names {
            Some(names) => names[&(n, way)].clone(),
            None => self.all[n].name.clone(),
        })
    }

    fn replaced(&self, text: &str, mut name: impl FnMut(usize, Way) -> String) -> String {
        let mut parts = text.split('\u{1}');
        let mut out = parts.next().unwrap_or_default().to_owned();
        for part in parts {
            let Some((id, rest)) = part.split_once('\u{2}') else {
                continue;
            };
            let (n, way) = id.split_at(id.len() - 1);
            let way = if way == "i" { Way::In } else { Way::Out };
            out.push_str(&name(n.parse().unwrap_or(0), way));
            out.push_str(rest);
        }
        out
    }

    /// The names of the declarations. A type that is another one for each way
    /// has two: the one the host takes is `<name>Input`.
    fn names(&self) -> BTreeMap<(usize, Way), String> {
        // Texts without the way of their references.
        let plain = |t: &Option<String>| {
            let text = t.as_deref()?;
            Some(self.replaced(text, |n, _| format!("\u{1}{n}\u{2}")))
        };
        let two = |d: &Declared| d.into.is_some() && d.out.is_some();
        let mut differ: BTreeSet<usize> = (0..self.all.len())
            .filter(|n| {
                let d = &self.all[*n];
                two(d) && plain(&d.into) != plain(&d.out)
            })
            .collect();
        loop {
            let more: Vec<usize> = (0..self.all.len())
                .filter(|n| !differ.contains(n) && two(&self.all[*n]))
                .filter(|n| {
                    let mut has = false;
                    self.replaced(self.all[*n].out.as_deref().unwrap_or_default(), |m, _| {
                        has |= differ.contains(&m);
                        String::new()
                    });
                    has
                })
                .collect();
            if more.is_empty() {
                break;
            }
            differ.extend(more);
        }
        let mut taken: BTreeSet<String> = ["Date", "Promise", "Record", "Uint8Array"]
            .into_iter()
            .chain(["CallOptions", "ReadonlyHostSignal", "AsyncIterable"])
            .map(str::to_owned)
            .collect();
        let mut free = |name: String, module: &str| {
            let with = format!("{}{name}", Case::Pascal.field(module));
            let numbered = (2..).map(|n| format!("{name}{n}"));
            let mut all = [name.clone(), with].into_iter().chain(numbered);
            let found = all.find(|n| !taken.contains(n)).unwrap_or(name.clone());
            taken.insert(found.clone());
            found
        };
        let mut out = BTreeMap::new();
        for (n, d) in self.all.iter().enumerate() {
            let name = free(d.name.clone(), &d.module);
            let input = if differ.contains(&n) {
                free(format!("{name}Input"), &d.module)
            } else {
                name.clone()
            };
            out.insert((n, Way::Out), name);
            out.insert((n, Way::In), input);
        }
        out
    }

    /// The declarations of all types that were used, and `texts` with their
    /// names in them.
    pub fn finish(&self, texts: &[String]) -> (String, Vec<String>) {
        let names = self.names();
        let named = |t: &str| self.replaced(t, |n, way| names[&(n, way)].clone());
        let mut all = BTreeMap::new();
        for (n, d) in self.all.iter().enumerate() {
            for (way, body) in [(Way::Out, &d.out), (Way::In, &d.into)] {
                if let Some(body) = body {
                    let name = &names[&(n, way)];
                    all.entry(name.clone())
                        .or_insert_with(|| comment(&d.docs) + &declaration(name, &named(body)));
                }
            }
        }
        let texts = texts.iter().map(|t| named(t)).collect();
        (all.into_values().map(|d| d + "\n").collect(), texts)
    }
}

enum Target {
    /// Another type stands for the path.
    Type(Box<Type>, Scope),
    /// A struct or an enum of the project.
    Item(Rc<Module>, usize, Scope),
    Outside(Vec<String>, Vec<Type>),
    Unknown,
}

/// The members of an object at the top of a text, when it is only that.
fn split_members(body: &str) -> Option<Vec<&str>> {
    let inner = body.strip_prefix("{ ")?.strip_suffix(" }")?;
    let (mut depth, mut text, mut start) = (0i32, false, 0);
    let mut out = Vec::new();
    let bytes = inner.as_bytes();
    let mut n = 0;
    while n < bytes.len() {
        match bytes[n] {
            b'\\' if text => n += 1,
            b'"' => text = !text,
            _ if text => {}
            b'{' | b'[' | b'(' | b'<' => depth += 1,
            b'}' | b']' | b')' | b'>' => depth -= 1,
            b';' if depth == 0 => {
                out.push(inner[start..n].trim());
                start = n + 1;
            }
            _ => {}
        }
        if depth < 0 {
            return None;
        }
        n += 1;
    }
    out.push(inner[start..].trim());
    Some(out)
}

fn declaration(name: &str, body: &str) -> String {
    match split_members(body) {
        Some(members) => {
            let lines = members.iter().map(|m| format!("  {m};\n"));
            format!(
                "export interface {name} {{\n{}}}\n",
                lines.collect::<String>()
            )
        }
        None => format!("export type {name} = {body};\n"),
    }
}
