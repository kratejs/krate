//! Theme CSS: one stylesheet for a light and a dark chroma theme.
//!
//! The token markup does not depend on the theme (it carries classes), so
//! the colours live here: token rules read custom properties where the two
//! themes differ, and `:root` blocks set them for the system preference
//! and for an explicit `data-theme`. The output is the stylesheet sites
//! already style against (`.chroma`, `--chroma-*`, `--krate-code-bg`).

use std::collections::BTreeMap;
use std::fmt::Write as _;

use crate::data::StyleData;

/// The default light theme.
pub const DEFAULT_LIGHT: &str = "github";
/// The default dark theme: github-dark on Krate's card surface.
pub const DEFAULT_DARK: &str = "krate-dark";

/// The chroma theme of each colour mode.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Theme {
    pub light: String,
    pub dark: String,
}

impl Default for Theme {
    fn default() -> Self {
        Theme {
            light: DEFAULT_LIGHT.into(),
            dark: DEFAULT_DARK.into(),
        }
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
struct Entry {
    color: String,
    bg: String,
    bold: bool,
    italic: bool,
    underline: bool,
}

/// A declaration that may differ between the modes ("" = unset).
#[derive(Clone, PartialEq, Eq)]
struct Decl {
    prop: &'static str,
    light: String,
    dark: String,
}

fn unset_fallback(prop: &str) -> Option<&'static str> {
    Some(match prop {
        "color" => "inherit",
        "background-color" => "transparent",
        "font-weight" => "inherit",
        "font-style" => "inherit",
        "text-decoration" => "none",
        _ => return None,
    })
}

#[derive(Default)]
struct Vars {
    order: Vec<(Decl, String)>,
}

impl Vars {
    fn var_for(&mut self, d: &Decl, hint: &str) -> String {
        if let Some((_, name)) = self.order.iter().find(|(e, _)| e == d) {
            return name.clone();
        }
        let mut name = format!("--chroma-{hint}");
        if self.order.iter().any(|(_, n)| *n == name) {
            name = format!("{name}-{}", self.order.len());
        }
        self.order.push((d.clone(), name.clone()));
        name
    }

    fn value(&mut self, d: &Decl, hint: &str) -> String {
        if d.light == d.dark {
            return d.light.clone();
        }
        let name = self.var_for(d, hint);
        match unset_fallback(d.prop) {
            Some(fb) if d.light.is_empty() || d.dark.is_empty() => format!("var({name},{fb})"),
            _ => format!("var({name})"),
        }
    }

    fn has_mode_vars(&self) -> bool {
        self.order.iter().any(|(d, _)| d.light != d.dark)
    }

    fn block(&self, dark: bool) -> String {
        let mut parts = Vec::new();
        for (d, name) in &self.order {
            let v = if dark {
                if d.light == d.dark {
                    continue;
                }
                &d.dark
            } else {
                &d.light
            };
            let v = if v.is_empty() { "initial" } else { v.as_str() };
            parts.push(format!("{name}:{v}"));
        }
        parts.join(";")
    }
}

fn entries(s: &StyleData) -> BTreeMap<&str, Entry> {
    s.classes
        .iter()
        .map(|(c, (color, bg, bold, italic, underline))| {
            (
                c.as_str(),
                Entry {
                    color: color.clone(),
                    bg: bg.clone(),
                    bold: *bold,
                    italic: *italic,
                    underline: *underline,
                },
            )
        })
        .collect()
}

fn flag(on: bool, v: &str) -> String {
    if on { v.to_owned() } else { String::new() }
}

/// The stylesheet for a light and a dark style, with classes ranked in
/// chroma's token order.
pub(crate) fn css(light: &StyleData, dark: &StyleData, rank: &[String]) -> String {
    let (le, de) = (entries(light), entries(dark));
    let mut vars = Vars::default();
    let mut classes: Vec<&str> = rank
        .iter()
        .map(String::as_str)
        .filter(|c| le.contains_key(c) || de.contains_key(c))
        .collect();
    classes.dedup();
    let bgv = format!(
        "var({})",
        vars.var_for(
            &Decl {
                prop: "background-color",
                light: light.bg.clone(),
                dark: dark.bg.clone(),
            },
            "bg"
        )
    );
    let fgv = format!(
        "var({})",
        vars.var_for(
            &Decl {
                prop: "color",
                light: light.fg.clone(),
                dark: dark.fg.clone(),
            },
            "fg"
        )
    );
    let empty = Entry::default();
    let mut rules: Vec<(String, Vec<&str>)> = Vec::new();
    for c in classes {
        let l = le.get(c).unwrap_or(&empty);
        let d = de.get(c).unwrap_or(&empty);
        let mut parts = Vec::new();
        let mut add = |prop: &'static str, lv: String, dv: String| {
            if lv.is_empty() && dv.is_empty() {
                return;
            }
            let v = vars.value(
                &Decl {
                    prop,
                    light: lv,
                    dark: dv,
                },
                c,
            );
            parts.push(format!("{prop}:{v}"));
        };
        add("color", l.color.clone(), d.color.clone());
        add("background-color", l.bg.clone(), d.bg.clone());
        add("font-weight", flag(l.bold, "bold"), flag(d.bold, "bold"));
        add(
            "font-style",
            flag(l.italic, "italic"),
            flag(d.italic, "italic"),
        );
        add(
            "text-decoration",
            flag(l.underline, "underline"),
            flag(d.underline, "underline"),
        );
        let sig = parts.join(";");
        if sig.is_empty() {
            continue;
        }
        match rules.iter_mut().find(|(s, _)| *s == sig) {
            Some((_, cs)) => cs.push(c),
            None => rules.push((sig, vec![c])),
        }
    }
    let mut out = String::new();
    let _ = writeln!(
        out,
        ".chroma{{background-color:var(--krate-code-bg,{bgv});color:var(--krate-code-text,{fgv});-webkit-text-size-adjust:none}}"
    );
    out.push_str(".chroma .line{display:flex}\n");
    for (sig, cs) in &rules {
        if cs.len() == 1 {
            let _ = writeln!(out, ".chroma .{}{{{sig}}}", cs[0]);
        } else {
            let _ = writeln!(out, ".chroma :is(.{}){{{sig}}}", cs.join(",."));
        }
    }
    if !vars.order.is_empty() {
        let _ = writeln!(out, ":where(:root){{{}}}", vars.block(false));
        if vars.has_mode_vars() {
            let dark_block = vars.block(true);
            let _ = writeln!(
                out,
                "@media (prefers-color-scheme:dark){{:where(:root){{{dark_block}}}}}"
            );
            let _ = writeln!(out, ":where(:root[data-theme='dark']){{{dark_block}}}");
            let _ = writeln!(
                out,
                ":where(:root[data-theme='light']){{{}}}",
                vars.block(false)
            );
        }
    }
    out
}
