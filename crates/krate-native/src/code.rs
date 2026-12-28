//! The host code of a project, in all its languages, apart from its UI.

use std::path::{Path, PathBuf};

use krate_bundler::Bundler;
use krate_diag::Diagnostic;

use crate::go::{self, Go, GoHost};
use crate::host::{self, CompiledImport, HostCode};
use crate::placement::{self, Placement};
use crate::rusthost::{self, RustHost};
use crate::{Project, target};

/// Where a build keeps what it makes of host code, below the root.
const DIR: &str = ".krate/native";
const SAME: &str = "KR7260";

/// Everything a build knows about the host code of an app.
pub struct Code {
    pub placement: Placement,
    pub host: HostCode,
    pub go: Option<(Go, GoHost)>,
    pub rust: Option<RustHost>,
    /// The directory of the bundles, the glue and the declarations.
    pub dir: PathBuf,
}

/// What an earlier reading has of files that are the same since.
#[derive(Clone, Copy, Default)]
pub struct Before<'c> {
    pub go: Option<&'c Code>,
    pub rust: Option<&'c Code>,
}

impl Code {
    /// The directory of a project for [`Code::dir`].
    pub fn dir_of(root: &Path) -> PathBuf {
        krate_diag::paths::native(root.join(DIR))
    }

    /// Reads and checks a project, bundles its host code and runs its build
    /// functions. The Go and Rust hosts are not compiled yet. `last` has what
    /// became of the same Go and Rust files before; reading the Go ones takes the
    /// go command.
    pub fn read(
        project: &Project<'_>,
        bundler: &dyn Bundler,
        verbose: bool,
        last: Before<'_>,
    ) -> Result<Self, Vec<Diagnostic>> {
        let placement = placement::analyze(project);
        let mut errors = placement.errors.clone();
        errors.extend(target::check(project));
        if !errors.is_empty() {
            return Err(errors);
        }
        let dir = Self::dir_of(project.root);
        let options = host::Options {
            entries: Vec::new(),
            out: dir.clone(),
            bundler,
        };
        let mut host = host::split(project, &placement, &options)?;
        let go = match last.go.and_then(|l| l.same_go(&host)) {
            Some((go, stubs)) => {
                host.overlays.extend(stubs);
                Some(go)
            }
            None => go::connect(project, &mut host, &dir, verbose)?,
        };
        let rust = match last.rust.and_then(|l| l.same_rust(&host)) {
            Some((rust, stubs)) => {
                host.overlays.extend(stubs);
                Some(rust)
            }
            None => rusthost::connect(project, &mut host, &dir, verbose)?,
        };
        same_ids(&host, go.as_ref().map(|(_, h)| h), rust.as_ref())?;
        host.finish(project, &dir)?;
        Ok(Self {
            placement,
            host,
            go,
            rust,
            dir,
        })
    }

    /// The Go host and its stubs, when the UI imports the same of it as in
    /// `new`. The values of build functions depend on the calls, so an app with
    /// some reads its Go files each time.
    fn same_go(&self, new: &HostCode) -> Option<((Go, GoHost), Vec<(PathBuf, String)>)> {
        let (go, host) = self.go.as_ref()?;
        let bakes = host.modules.iter().any(|m| !m.build.is_empty());
        if bakes || !same_imports(&self.host.go, &new.go) {
            return None;
        }
        let stubs = self.stubs(&host.modules);
        Some(((go.clone(), host.clone()), stubs))
    }

    /// The same for the Rust host.
    fn same_rust(&self, new: &HostCode) -> Option<(RustHost, Vec<(PathBuf, String)>)> {
        let host = self.rust.as_ref()?;
        let bakes = host.modules.iter().any(|m| !m.build.is_empty());
        if bakes || !same_imports(&self.host.rust, &new.rust) {
            return None;
        }
        Some((host.clone(), self.stubs(&host.modules)))
    }

    fn stubs(&self, modules: &[go::Module]) -> Vec<(PathBuf, String)> {
        let stub =
            |m: &go::Module| Some((m.import.clone(), self.host.overlays.get(&m.import)?.clone()));
        modules.iter().filter_map(stub).collect()
    }
}

/// Whether the UI imports the same names of the same files.
fn same_imports(old: &[CompiledImport], new: &[CompiledImport]) -> bool {
    let of = |all: &[CompiledImport]| {
        let each = all.iter();
        let mut all: Vec<(PathBuf, Vec<String>)> =
            each.map(|i| (i.file.clone(), i.names.clone())).collect();
        all.sort();
        all
    };
    of(old) == of(new) && !new.iter().any(|i| i.namespace)
}

/// Files that differ in nothing but their language have the same module in the
/// ids of their functions, so a name can be in one of them only.
fn same_ids(
    host: &HostCode,
    go: Option<&GoHost>,
    rust: Option<&RustHost>,
) -> Result<(), Vec<Diagnostic>> {
    let Some(rust) = rust else { return Ok(()) };
    let go = go.map_or(&[][..], |g| &g.modules);
    let mut errors = Vec::new();
    for m in &rust.modules {
        for name in &m.host {
            let id = format!("{}.{name}", m.id);
            let script = host.registered.iter().find(|r| r.id == id);
            let script = script.map(|r| r.file.clone());
            let in_go = go.iter().find(|g| g.id == m.id && g.host.contains(name));
            let other = script.or_else(|| in_go.map(|_| format!("{}.go", m.id)));
            let mut imports = host.rust.iter();
            let import = imports.find(|i| i.file == m.import && i.names.contains(name));
            if let (Some(other), Some(i)) = (other, import) {
                let message = format!("{}.rs and {other} both have {name} for the page", m.id);
                let hint = "rename one of the functions or one of the files";
                errors.push(i.at.error(SAME, message, hint));
            }
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}
