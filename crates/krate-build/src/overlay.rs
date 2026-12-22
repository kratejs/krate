//! Texts that stand in for files of the project.
//!
//! The UI of a desktop app is built from its source without the host code,
//! which `krate-native` takes out before the build.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use krate_bundler::ModuleSource;
use krate_diag::Diagnostic;

/// The texts, by the paths of the files. A dev session changes them while it
/// runs.
#[derive(Debug, Default)]
pub struct Overlays(RwLock<BTreeMap<PathBuf, Arc<str>>>);

impl Overlays {
    pub fn new(texts: BTreeMap<PathBuf, String>) -> Self {
        let new = Self::default();
        new.set(texts);
        new
    }

    /// Takes the texts of a new analysis and gives the files that have another
    /// text now, or got or lost one.
    pub fn set(&self, texts: BTreeMap<PathBuf, String>) -> Vec<PathBuf> {
        let new: BTreeMap<PathBuf, Arc<str>> =
            texts.into_iter().map(|(p, t)| (p, t.into())).collect();
        let mut old = self.0.write().unwrap_or_else(|e| e.into_inner());
        let changed = |(path, text): &(&PathBuf, &Arc<str>)| old.get(*path) != Some(*text);
        let mut files: Vec<PathBuf> = new.iter().filter(changed).map(|(p, _)| p.clone()).collect();
        files.extend(old.keys().filter(|p| !new.contains_key(*p)).cloned());
        *old = new;
        files
    }

    pub fn get(&self, path: &Path) -> Option<Arc<str>> {
        let texts = self.0.read().unwrap_or_else(|e| e.into_inner());
        texts.get(path).cloned()
    }
}

/// The texts in front of the other sources of a build.
#[derive(Debug)]
pub(crate) struct Overlaid {
    pub overlays: Arc<Overlays>,
    pub inner: Arc<dyn ModuleSource>,
}

impl ModuleSource for Overlaid {
    fn load(&self, path: &str) -> Option<Result<String, Vec<Diagnostic>>> {
        match self.overlays.get(Path::new(path)) {
            Some(text) => Some(Ok(text.to_string())),
            None => self.inner.load(path),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setting_texts_tells_what_changed() {
        let texts = |all: &[(&str, &str)]| {
            let own = |(p, t): &(&str, &str)| (PathBuf::from(p), (*t).to_owned());
            all.iter().map(own).collect::<BTreeMap<_, _>>()
        };
        let o = Overlays::new(texts(&[("a", "1"), ("b", "1"), ("c", "1")]));
        let changed = o.set(texts(&[("a", "1"), ("b", "2"), ("d", "1")]));
        assert_eq!(changed, ["b", "d", "c"].map(PathBuf::from));
        assert_eq!(o.get(Path::new("b")).as_deref(), Some("2"));
        assert_eq!(o.get(Path::new("c")), None);
    }
}
