//! The attributes of serde, which decide what a type is on the wire.

use syn::{Attribute, LitStr, Token, Type};

/// Which way a value goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Way {
    /// From the page into the host.
    In,
    Out,
}

/// How names are written, by `rename_all`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Case {
    Lower,
    Upper,
    Pascal,
    Camel,
    Snake,
    ScreamingSnake,
    Kebab,
    ScreamingKebab,
}

fn first(text: &str, to: fn(&char) -> char) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map_or_else(String::new, |c| to(&c).to_string() + chars.as_str())
}

impl Case {
    fn read(text: &str) -> Option<Self> {
        Some(match text {
            "lowercase" => Self::Lower,
            "UPPERCASE" => Self::Upper,
            "PascalCase" => Self::Pascal,
            "camelCase" => Self::Camel,
            "snake_case" => Self::Snake,
            "SCREAMING_SNAKE_CASE" => Self::ScreamingSnake,
            "kebab-case" => Self::Kebab,
            "SCREAMING-KEBAB-CASE" => Self::ScreamingKebab,
            _ => return None,
        })
    }

    /// The name of a field, which is written in snake case.
    pub fn field(self, name: &str) -> String {
        let pascal = || -> String {
            let parts = name.split('_');
            parts.map(|p| first(p, char::to_ascii_uppercase)).collect()
        };
        match self {
            Self::Lower | Self::Snake => name.to_owned(),
            Self::Upper | Self::ScreamingSnake => name.to_ascii_uppercase(),
            Self::Pascal => pascal(),
            Self::Camel => first(&pascal(), char::to_ascii_lowercase),
            Self::Kebab => name.replace('_', "-"),
            Self::ScreamingKebab => name.to_ascii_uppercase().replace('_', "-"),
        }
    }

    /// The name of a variant, which is written in Pascal case.
    pub fn variant(self, name: &str) -> String {
        let snake = || {
            let mut out = String::new();
            for (n, c) in name.char_indices() {
                if n > 0 && c.is_uppercase() {
                    out.push('_');
                }
                out.push(c.to_ascii_lowercase());
            }
            out
        };
        match self {
            Self::Pascal => name.to_owned(),
            Self::Lower => name.to_ascii_lowercase(),
            Self::Upper => name.to_ascii_uppercase(),
            Self::Camel => first(name, char::to_ascii_lowercase),
            Self::Snake => snake(),
            Self::ScreamingSnake => snake().to_ascii_uppercase(),
            Self::Kebab => snake().replace('_', "-"),
            Self::ScreamingKebab => snake().to_ascii_uppercase().replace('_', "-"),
        }
    }
}

/// A setting for each way.
#[derive(Debug, Clone)]
pub struct Ways<T> {
    into: Option<T>,
    out: Option<T>,
}

// Not derived: that would ask for a default of `T`.
impl<T> Default for Ways<T> {
    fn default() -> Self {
        Self {
            into: None,
            out: None,
        }
    }
}

impl<T: Clone> Ways<T> {
    pub fn of(&self, way: Way) -> Option<&T> {
        match way {
            Way::In => self.into.as_ref(),
            Way::Out => self.out.as_ref(),
        }
    }

    fn both(&mut self, value: T) {
        (self.into, self.out) = (Some(value.clone()), Some(value));
    }
}

/// The attributes of a type, a variant or a field.
#[derive(Clone, Default)]
pub struct Attributes {
    pub rename: Ways<String>,
    pub rename_all: Ways<Case>,
    /// For the fields of the variants of an enum.
    pub rename_all_fields: Ways<Case>,
    pub tag: Option<String>,
    pub content: Option<String>,
    pub untagged: bool,
    pub transparent: bool,
    pub default: bool,
    pub skip: Ways<()>,
    /// The function of `skip_serializing_if`.
    pub skip_if: Option<String>,
    pub flatten: bool,
    /// The module or function that converts the value.
    pub with: Ways<String>,
    /// Another type stands for it on the wire.
    pub proxy: Ways<Type>,
    pub other: bool,
    /// Whether serde's own derives make it.
    derives: Ways<()>,
}

/// `name = "x"`, or `name(serialize = "x", deserialize = "y")`.
fn ways(
    meta: &syn::meta::ParseNestedMeta<'_>,
    mut set: impl FnMut(Option<Way>, String),
) -> syn::Result<()> {
    if meta.input.peek(Token![=]) {
        set(None, meta.value()?.parse::<LitStr>()?.value());
        return Ok(());
    }
    meta.parse_nested_meta(|m| {
        let value = m.value()?.parse::<LitStr>()?.value();
        if m.path.is_ident("serialize") {
            set(Some(Way::Out), value);
        } else if m.path.is_ident("deserialize") {
            set(Some(Way::In), value);
        }
        Ok(())
    })
}

fn put<T: Clone>(to: &mut Ways<T>, way: Option<Way>, value: T) {
    match way {
        None => to.both(value),
        Some(Way::In) => to.into = Some(value),
        Some(Way::Out) => to.out = Some(value),
    }
}

impl Attributes {
    pub fn read(attrs: &[Attribute]) -> Self {
        let mut out = Self::default();
        for a in attrs {
            if a.path().is_ident("derive") {
                let _ = a.parse_nested_meta(|m| {
                    let name = m.path.segments.last().map(|s| s.ident.to_string());
                    match name.as_deref() {
                        Some("Serialize") => out.derives.out = Some(()),
                        Some("Deserialize") => out.derives.into = Some(()),
                        _ => {}
                    }
                    Ok(())
                });
            }
            if a.path().is_ident("serde") {
                // What is wrong in it is an error of the derive.
                let _ = a.parse_nested_meta(|m| out.setting(&m));
            }
        }
        out
    }

    /// Whether the derive for this way is there.
    pub fn derived(&self, way: Way) -> bool {
        self.derives.of(way).is_some()
    }

    pub fn skipped(&self, way: Way) -> bool {
        self.skip.of(way).is_some()
    }

    fn setting(&mut self, m: &syn::meta::ParseNestedMeta<'_>) -> syn::Result<()> {
        let name = m.path.get_ident().map(ToString::to_string);
        let text = || -> syn::Result<String> { Ok(m.value()?.parse::<LitStr>()?.value()) };
        let kind = || -> syn::Result<Type> { m.value()?.parse::<LitStr>()?.parse() };
        match name.as_deref().unwrap_or_default() {
            "rename" => ways(m, |way, v| put(&mut self.rename, way, v))?,
            "rename_all" => ways(m, |way, v| {
                if let Some(case) = Case::read(&v) {
                    put(&mut self.rename_all, way, case);
                }
            })?,
            "rename_all_fields" => ways(m, |way, v| {
                if let Some(case) = Case::read(&v) {
                    put(&mut self.rename_all_fields, way, case);
                }
            })?,
            "tag" => self.tag = Some(text()?),
            "content" => self.content = Some(text()?),
            "untagged" => self.untagged = true,
            "transparent" => self.transparent = true,
            "flatten" => self.flatten = true,
            "other" => self.other = true,
            "default" => {
                self.default = true;
                if m.input.peek(Token![=]) {
                    text()?;
                }
            }
            "skip" => self.skip.both(()),
            "skip_serializing" => self.skip.out = Some(()),
            "skip_deserializing" => self.skip.into = Some(()),
            "skip_serializing_if" => self.skip_if = Some(text()?),
            "with" => self.with.both(text()?),
            "serialize_with" => self.with.out = Some(text()?),
            "deserialize_with" => self.with.into = Some(text()?),
            "into" => self.proxy.out = Some(kind()?),
            "from" | "try_from" => self.proxy.into = Some(kind()?),
            // `alias`, `bound`, `crate` and others change nothing here, but
            // their values have to be read.
            _ if m.input.peek(Token![=]) => {
                m.value()?.parse::<syn::Expr>()?;
            }
            _ if m.input.peek(syn::token::Paren) => {
                let inner;
                syn::parenthesized!(inner in m.input);
                inner.parse::<proc_macro2::TokenStream>()?;
            }
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_as_serde_writes_them() {
        let all = [
            (Case::Lower, "very_tasty", "verytasty"),
            (Case::Upper, "VERY_TASTY", "VERYTASTY"),
            (Case::Pascal, "VeryTasty", "VeryTasty"),
            (Case::Camel, "veryTasty", "veryTasty"),
            (Case::Snake, "very_tasty", "very_tasty"),
            (Case::ScreamingSnake, "VERY_TASTY", "VERY_TASTY"),
            (Case::Kebab, "very-tasty", "very-tasty"),
            (Case::ScreamingKebab, "VERY-TASTY", "VERY-TASTY"),
        ];
        for (case, field, variant) in all {
            assert_eq!(case.field("very_tasty"), field, "{case:?}");
            assert_eq!(case.variant("VeryTasty"), variant, "{case:?}");
        }
    }

    #[test]
    fn settings_for_each_way() {
        let item: syn::ItemStruct = syn::parse_quote! {
            #[derive(Debug, serde::Serialize)]
            #[serde(rename_all(serialize = "camelCase"), deny_unknown_fields, bound = "T: Copy")]
            #[serde(alias = "x", from = "Vec<u8>", tag = "kind")]
            struct A;
        };
        let a = Attributes::read(&item.attrs);
        assert!(a.derived(Way::Out) && !a.derived(Way::In));
        assert_eq!(a.rename_all.of(Way::Out), Some(&Case::Camel));
        assert_eq!(a.rename_all.of(Way::In), None);
        assert!(a.proxy.of(Way::In).is_some() && a.proxy.of(Way::Out).is_none());
        assert_eq!(a.tag.as_deref(), Some("kind"));
    }
}
