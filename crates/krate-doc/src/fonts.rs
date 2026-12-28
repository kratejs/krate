//! Font setup: which installed families the generic families and well-known
//! names resolve to.

#[cfg(target_os = "macos")]
pub(crate) mod han;

use blitz_dom::FontContext;
use parley::fontique::{
    Blob, Collection, CollectionOptions, FontInfoOverride, GenericFamily, Script, SourceCache,
    SourceKind,
};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use style::values::computed::font::{FontFamilyList, GenericFontFamily, SingleFontFamily};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Generic {
    Serif,
    SansSerif,
    Monospace,
    Cursive,
    Fantasy,
    SystemUi,
}

impl Generic {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "serif" => Self::Serif,
            "sans-serif" => Self::SansSerif,
            "monospace" => Self::Monospace,
            "cursive" => Self::Cursive,
            "fantasy" => Self::Fantasy,
            "system-ui" => Self::SystemUi,
            _ => return None,
        })
    }

    fn fontique(self) -> GenericFamily {
        match self {
            Self::Serif => GenericFamily::Serif,
            Self::SansSerif => GenericFamily::SansSerif,
            Self::Monospace => GenericFamily::Monospace,
            Self::Cursive => GenericFamily::Cursive,
            Self::Fantasy => GenericFamily::Fantasy,
            Self::SystemUi => GenericFamily::SystemUi,
        }
    }
}

#[derive(Clone, Debug)]
pub struct FontConfig {
    /// Use the fonts installed on the system.
    pub system: bool,
    /// Extra font files or directories to load.
    pub paths: Vec<PathBuf>,
    /// The family each generic family resolves to. A generic family not
    /// listed keeps the platform's choice.
    pub generics: Vec<(Generic, String)>,
    /// Names that resolve to another installed family, as a browser does for
    /// metric-compatible substitutes: (`Arial`, `Liberation Sans`).
    pub aliases: Vec<(String, String)>,
}

impl Default for FontConfig {
    fn default() -> Self {
        Self {
            system: true,
            paths: Vec::new(),
            generics: Vec::new(),
            aliases: Vec::new(),
        }
    }
}

impl FontConfig {
    /// Extra files and directories use `path = /path/to/fonts`.
    /// One mapping per line: `generic sans-serif = Noto Sans` or
    /// `alias Arial = Liberation Sans`. `#` starts a comment.
    pub fn parse_map(text: &str) -> Result<FontConfig, String> {
        let mut config = FontConfig::default();
        for (n, line) in text.lines().enumerate() {
            let line = line.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let bad = || {
                format!(
                    "line {}: want `generic NAME = FAMILY` or `alias NAME = FAMILY`",
                    n + 1
                )
            };
            if let Some(path) = line.strip_prefix("path = ").map(str::trim).filter(|s| !s.is_empty()) {
                config.paths.push(PathBuf::from(path));
                continue;
            }
            let (kind, rest) = line.split_once(' ').ok_or_else(bad)?;
            let (name, family) = rest.split_once('=').ok_or_else(bad)?;
            let (name, family) = (name.trim(), family.trim().to_string());
            match kind {
                "generic" => {
                    let generic = Generic::parse(name)
                        .ok_or(format!("line {}: unknown generic family {name}", n + 1))?;
                    config.generics.push((generic, family));
                }
                "alias" => config.aliases.push((name.to_string(), family)),
                _ => return Err(bad()),
            }
        }
        Ok(config)
    }
}

/// Answers which family a `font-family` list resolves to.
pub struct Resolver {
    ctx: FontContext,
    /// Lower-cased alias to the family it stands for.
    aliases: HashMap<String, String>,
}

/// The fonts of macOS for the families `ui-*`, which CoreText does not tell by
/// these names, the best first. Those with a dot are hidden from lists of fonts.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const MAC_UI: [(GenericFamily, &[&str]); 4] = [
    (
        GenericFamily::UiSansSerif,
        &["System Font", ".SF NS", "Helvetica Neue"],
    ),
    (GenericFamily::UiSerif, &[".New York", "New York", "Times"]),
    (
        GenericFamily::UiMonospace,
        &[".SF NS Mono", "SF Mono", "Menlo"],
    ),
    (
        GenericFamily::UiRounded,
        &[".SF NS Rounded", "System Font", ".SF NS"],
    ),
];

/// Sets generic families to the first font of each list that is there.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn name_generics(c: &mut Collection, all: &[(GenericFamily, &[&str])]) {
    for (generic, names) in all {
        let found = names.iter().find_map(|name| c.family_id(name));
        if let Some(id) = found {
            c.set_generic_families(*generic, std::iter::once(id));
        }
    }
}

/// The fonts of the system, which are looked up once: asking fontconfig takes
/// milliseconds, and every document would do it.
pub(crate) fn installed() -> &'static Collection {
    static FONTS: OnceLock<Collection> = OnceLock::new();
    FONTS.get_or_init(|| {
        #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
        let mut fonts = Collection::new(CollectionOptions {
            shared: false,
            system_fonts: true,
        });
        #[cfg(target_os = "macos")]
        {
            name_generics(&mut fonts, &MAC_UI);
            han::install(&mut fonts);
        }
        fonts
    })
}

pub fn build(config: &FontConfig) -> (FontContext, Resolver) {
    let mut collection = if config.system {
        installed().clone()
    } else {
        Collection::new(CollectionOptions {
            shared: false,
            system_fonts: false,
        })
    };
    // Shared between the clones of this document: its own fonts are not those of
    // another.
    collection.make_shared();
    let mut ctx = FontContext {
        source_cache: SourceCache::new_shared(),
        collection: collection.into(),
    };
    let c = &mut ctx.collection;
    #[cfg(target_os = "macos")]
    if config.system {
        c.system_fallback = Some(han::fallback);
    }
    // List markers are drawn with this font.
    c.register_fonts(Blob::new(Arc::new(blitz_dom::BULLET_FONT) as _), None);
    if !config.paths.is_empty() {
        c.load_fonts_from_paths(&config.paths);
    }

    let mut aliases = HashMap::new();
    for (alias, target) in &config.aliases {
        let Some(family) = c.family_by_name(target) else {
            continue;
        };
        for font in family.fonts() {
            let blob = match &font.source().kind {
                SourceKind::Memory(blob) => blob.clone(),
                SourceKind::Path(path) => match std::fs::read(path) {
                    Ok(bytes) => Blob::new(Arc::new(bytes) as _),
                    Err(_) => continue,
                },
            };
            c.register_fonts(
                blob,
                Some(FontInfoOverride {
                    family_name: Some(alias),
                    width: Some(font.width()),
                    style: Some(font.style()),
                    weight: Some(font.weight()),
                    ..Default::default()
                }),
            );
        }
        aliases.insert(alias.to_lowercase(), family.name().to_string());
    }

    for (generic, name) in &config.generics {
        if let Some(id) = c.family_id(name) {
            c.set_generic_families(generic.fontique(), std::iter::once(id));
        }
    }

    if config.system && cfg!(windows) {
        add_symbols(c);
    }

    let resolver = Resolver {
        ctx: ctx.clone(),
        aliases,
    };
    (ctx, resolver)
}

/// Arrows, check marks and other symbols count as letters of the script around
/// them, and the font Windows gives for that script has few of them.
fn add_symbols(c: &mut Collection) {
    let names = [
        "Segoe UI",
        "Segoe UI Symbol",
        "Segoe UI Emoji",
        "Segoe UI Historic",
        "Cambria Math",
    ];
    let families: Vec<_> = names.iter().filter_map(|name| c.family_id(name)).collect();
    if families.is_empty() {
        return;
    }
    for script in [b"Latn", b"Grek", b"Cyrl", b"Zyyy", b"Zinh"] {
        c.set_fallbacks(Script::from_bytes(*script), families.iter().copied());
    }
}

impl Resolver {
    /// The first family of the list that exists, by its real name. A list
    /// that names no generic family ends with `serif`, the initial value.
    pub fn first_available(&mut self, list: &FontFamilyList) -> String {
        let c = self.ctx.collection.to_ask();
        let mut names_generic = false;
        for family in list.iter() {
            match family {
                SingleFontFamily::FamilyName(name) => {
                    let name: &str = &name.name;
                    if let Some(target) = self.aliases.get(&name.to_lowercase()) {
                        return target.clone();
                    }
                    if let Some(found) = c.family_by_name(name) {
                        return found.name().to_string();
                    }
                }
                SingleFontFamily::Generic(generic) => {
                    names_generic = true;
                    if let Some(name) = generic_name(c, fontique_generic(*generic)) {
                        return name;
                    }
                }
            }
        }
        if !names_generic {
            if let Some(name) = generic_name(c, GenericFamily::Serif) {
                return name;
            }
        }
        String::new()
    }
}

fn generic_name(c: &mut Collection, generic: GenericFamily) -> Option<String> {
    let id = c.generic_families(generic).next()?;
    c.family_name(id).map(str::to_string)
}

fn fontique_generic(generic: GenericFontFamily) -> GenericFamily {
    match generic {
        GenericFontFamily::Serif => GenericFamily::Serif,
        GenericFontFamily::Monospace => GenericFamily::Monospace,
        GenericFontFamily::Cursive => GenericFamily::Cursive,
        GenericFontFamily::Fantasy => GenericFamily::Fantasy,
        GenericFontFamily::SystemUi => GenericFamily::SystemUi,
        GenericFontFamily::None | GenericFontFamily::SansSerif => GenericFamily::SansSerif,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_generic_family_is_the_first_font_there_is() {
        let config = FontConfig {
            system: false,
            ..FontConfig::default()
        };
        let (mut ctx, _) = build(&config);
        let c = &mut ctx.collection;
        let own = c.family_names().next().expect("the font of bullets").to_owned();
        let ui = GenericFamily::UiMonospace;
        name_generics(c, &[(ui, &["Nowhere", &own])]);
        assert_eq!(generic_name(c, ui).as_deref(), Some(&*own));
        name_generics(c, &[(ui, &["Nowhere"])]);
        assert_eq!(generic_name(c, ui).as_deref(), Some(&*own), "it stays");
        assert_eq!(generic_name(c, GenericFamily::UiSerif), None);
    }
}
