//! Work evaluations of one build share.
//!
//! A build evaluates many entries (one per route with static params, say)
//! that import the same project modules and packages. Each runs in a fresh
//! QuickJS runtime, but resolving and compiling those modules gives the
//! same result every time.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::ResolveHook;
use crate::compile::{self, ClassOptions, Compiled, JsxSettings};
use crate::error::ModuleMessage;
use crate::resolve::{ImportKind, ModuleResolver, Resolved};

/// Compiled source kept in one cache; modules past it are compiled again.
const MAX_BYTES: usize = 32 * 1024 * 1024;

/// Resolved imports and compiled modules, shared by the evaluations given
/// a clone of it (see [`crate::Options::modules`]). For evaluations close
/// together: a file added or moved later may resolve as it did before.
#[derive(Clone, Default)]
pub struct ModuleCache(Arc<Shared>);

#[derive(Default)]
struct Shared {
    resolver: ModuleResolver,
    compiled: Mutex<CompiledModules>,
}

#[derive(Default)]
struct CompiledModules {
    by_key: HashMap<Key, Arc<Compiled>>,
    bytes: usize,
}

/// Everything the compiled form depends on; the source by hash and length.
#[derive(PartialEq, Eq, Hash)]
struct Key {
    path: PathBuf,
    source: (u64, usize),
    import_source: Option<String>,
    class: ClassOptions,
}

impl std::fmt::Debug for ModuleCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModuleCache").finish_non_exhaustive()
    }
}

impl ModuleCache {
    pub(crate) fn resolve(
        &self,
        importer: &Path,
        spec: &str,
        kind: ImportKind,
        virtual_files: &HashMap<PathBuf, String>,
        hook: Option<&ResolveHook>,
    ) -> Result<(Resolved, bool), String> {
        let resolve = |r: &ModuleResolver| r.resolve(importer, spec, kind, virtual_files, hook);
        // The resolver remembers missing files. An earlier evaluation may
        // have written the one that was missing.
        resolve(&self.0.resolver).or_else(|_| resolve(&ModuleResolver::new()))
    }

    pub(crate) fn compile(
        &self,
        path: &Path,
        source: &str,
        jsx: &JsxSettings,
        class: ClassOptions,
    ) -> Result<Arc<Compiled>, Vec<ModuleMessage>> {
        let mut h = DefaultHasher::new();
        source.hash(&mut h);
        let key = Key {
            path: path.to_path_buf(),
            source: (h.finish(), source.len()),
            import_source: jsx.import_source.clone(),
            class,
        };
        if let Some(c) = self.lock().by_key.get(&key) {
            return Ok(c.clone());
        }
        let compiled = Arc::new(compile::compile(path, source, jsx, None, class)?);
        let mut all = self.lock();
        if all.bytes + compiled.code.len() <= MAX_BYTES {
            all.bytes += compiled.code.len();
            all.by_key.insert(key, compiled.clone());
        }
        Ok(compiled)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, CompiledModules> {
        self.0.compiled.lock().expect("compiled modules")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Options, RESULT_GLOBAL, eval};

    /// Evaluations sharing a cache see edits and files written since.
    #[test]
    fn shared_modules_follow_the_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = krate_diag::paths::canonicalize(dir.path()).unwrap();
        let modules = ModuleCache::default();
        let run = |spec: &str| {
            eval(&Options {
                source: format!("import v from {spec:?}; globalThis.{RESULT_GLOBAL} = v;"),
                resolve_dir: root.clone(),
                modules: Some(modules.clone()),
                ..Default::default()
            })
        };
        std::fs::write(root.join("a.ts"), "export default 1 as number;").unwrap();
        assert_eq!(run("./a").unwrap(), 1);
        assert_eq!(run("./a").unwrap(), 1);
        assert_eq!(modules.lock().by_key.len(), 2, "one entry, one module");
        std::fs::write(root.join("a.ts"), "export default 2 as number;").unwrap();
        assert_eq!(run("./a").unwrap(), 2);
        assert!(run("./b").is_err());
        std::fs::write(root.join("b.ts"), "export default 3;").unwrap();
        assert_eq!(run("./b").unwrap(), 3);
    }
}
