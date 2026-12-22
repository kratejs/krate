//! The host code of a project, in both languages, apart from its UI.

use std::path::{Path, PathBuf};

use krate_bundler::Bundler;
use krate_diag::Diagnostic;

use crate::go::{self, Go, GoHost};
use crate::host::{self, HostCode};
use crate::placement::{self, Placement};
use crate::{Project, target};

/// Where a build keeps what it makes of host code, below the root.
const DIR: &str = ".krate/native";

/// Everything a build knows about the host code of an app.
pub struct Code {
    pub placement: Placement,
    pub host: HostCode,
    pub go: Option<(Go, GoHost)>,
    /// The directory of the bundles, the glue and the declarations.
    pub dir: PathBuf,
}

impl Code {
    /// The directory of a project for [`Code::dir`].
    pub fn dir_of(root: &Path) -> PathBuf {
        krate_diag::paths::native(root.join(DIR))
    }

    /// Reads and checks a project, bundles its host code and runs its build
    /// functions. The Go host is not compiled yet. `last` has what became of the
    /// same Go files before; reading them takes the go command.
    pub fn read(
        project: &Project<'_>,
        bundler: &dyn Bundler,
        verbose: bool,
        last: Option<&Self>,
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
        let go = match last.and_then(|l| l.same_go(&host)) {
            Some((go, stubs)) => {
                host.overlays.extend(stubs);
                Some(go)
            }
            None => go::connect(project, &mut host, &dir, verbose)?,
        };
        host.finish(project, &dir)?;
        Ok(Self {
            placement,
            host,
            go,
            dir,
        })
    }

    /// The Go host and its stubs, when the UI imports the same of it as in
    /// `new`. The values of build functions depend on the calls, so an app with
    /// some reads its Go files each time.
    fn same_go(&self, new: &HostCode) -> Option<((Go, GoHost), Vec<(PathBuf, String)>)> {
        let (go, host) = self.go.as_ref()?;
        let imports = |code: &HostCode| {
            let each = code.go.iter();
            let mut all: Vec<(PathBuf, Vec<String>)> =
                each.map(|i| (i.file.clone(), i.names.clone())).collect();
            all.sort();
            all
        };
        let bakes = host.modules.iter().any(|m| !m.build.is_empty());
        if bakes || imports(&self.host) != imports(new) || new.go.iter().any(|i| i.namespace) {
            return None;
        }
        let stub =
            |m: &go::Module| Some((m.import.clone(), self.host.overlays.get(&m.import)?.clone()));
        let stubs = host.modules.iter().filter_map(stub).collect();
        Some(((go.clone(), host.clone()), stubs))
    }
}
