// Copyright 2021 the Parley Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use alloc::vec::Vec;
use core::ops::{Deref, DerefMut};

use fontique::{Collection, FamilyId, SourceCache};

use crate::style::{FontFamily, FontFamilyName};

/// A font database/cache (wrapper around a Fontique [`Collection`] and [`SourceCache`]).
///
/// This type is designed to be a global resource with only one per-application (or per-thread).
#[derive(Default, Clone)]
pub struct FontContext {
    pub collection: Fonts,
    pub source_cache: SourceCache,
}

impl FontContext {
    /// Create a new `FontContext`, discovering system fonts if available.
    pub fn new() -> Self {
        Self::default()
    }
}

// A platform renderer can supply a system fallback with native-only
// outlines. This runs only after the requested families miss a cluster.
#[cfg(target_os = "macos")]
pub(crate) type SystemFallback = fn(
    &fontique::QueryFont,
    fontique::Attributes,
    Option<&str>,
    Option<FamilyId>,
    f32,
) -> Option<fontique::QueryFont>;

/// Krate patch: a [`Collection`] with the families that `font-family` lists came to. Each text
/// of a page asks for one of a few lists, and looking a name up makes a copy of it in lower case.
///
/// Whoever gets the collection to change it makes it forget them. A copy that shares its fonts
/// does not hear of those that another copy gets.
#[derive(Default, Clone)]
pub struct Fonts {
    collection: Collection,
    #[cfg(target_os = "macos")]
    pub system_fallback: Option<SystemFallback>,
    known: Vec<(FontFamily<'static>, Vec<FamilyId>)>,
}

/// Pages have fewer lists than this. One with more starts again.
const MOST: usize = 16;

impl From<Collection> for Fonts {
    fn from(collection: Collection) -> Self {
        Self {
            collection,
            known: Vec::new(),
            #[cfg(target_os = "macos")]
            system_fallback: None,
        }
    }
}

impl Deref for Fonts {
    type Target = Collection;

    fn deref(&self) -> &Collection {
        &self.collection
    }
}

impl DerefMut for Fonts {
    fn deref_mut(&mut self) -> &mut Collection {
        self.known.clear();
        &mut self.collection
    }
}

impl Fonts {
    /// The collection to ask it for fonts, which takes a mutable one, and not to change it.
    pub fn to_ask(&mut self) -> &mut Collection {
        &mut self.collection
    }

    /// The families of a list that there are.
    pub(crate) fn families(&mut self, list: &FontFamily<'_>) -> &[FamilyId] {
        let at = match self.known.iter().position(|(known, _)| same(known, list)) {
            Some(at) => at,
            None => {
                if self.known.len() == MOST {
                    self.known.clear();
                }
                let families = self.look_up(list);
                self.known.push((list.clone().into_owned(), families));
                self.known.len() - 1
            }
        };
        &self.known[at].1
    }

    fn look_up(&mut self, list: &FontFamily<'_>) -> Vec<FamilyId> {
        let mut out = Vec::new();
        let fonts = &mut self.collection;
        let mut add = |family: &FontFamilyName<'_>| match family {
            FontFamilyName::Named(name) => out.extend(fonts.family_by_name(name).map(|f| f.id())),
            FontFamilyName::Generic(family) => out.extend(fonts.generic_families(*family)),
        };
        match list {
            FontFamily::Source(source) => FontFamilyName::parse_css_list(source)
                .map_while(Result::ok)
                .for_each(|family| add(&family)),
            FontFamily::Single(family) => add(family),
            FontFamily::List(families) => families.iter().for_each(add),
        }
        out
    }
}

/// `==` takes only lists that live equally long.
fn same(a: &FontFamily<'_>, b: &FontFamily<'_>) -> bool {
    match (a, b) {
        (FontFamily::Source(a), FontFamily::Source(b)) => a == b,
        (FontFamily::Single(a), FontFamily::Single(b)) => a == b,
        (FontFamily::List(a), FontFamily::List(b)) => {
            a.len() == b.len() && a.iter().zip(b.iter()).all(|(a, b)| a == b)
        }
        _ => false,
    }
}
