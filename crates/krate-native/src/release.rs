//! `krate native build --release`: one file for each target, with the app inside
//! a copy of the shell.
//!
//! ```text
//! <out>/linux-amd64/Acme          the shell with the app
//! <out>/linux-amd64/host/         compiled host children and workers
//! <out>/linux-amd64/extensions/
//! <out>/report.json
//! ```
//!
//! Shells are compiled ahead, so no toolchain is needed for a target. Go host
//! code is compiled for it by Go, and is in the file too: the shell writes it to
//! the cache of the app when it starts first.

pub mod download;
pub mod report;
mod runtimes;

use std::path::{Path, PathBuf};

use krate_build::Builder;
use krate_bundler::{Bundler, RolldownBundler};
use krate_diag::Diagnostic;
use krate_native_embed::resources::Resources;
use krate_native_embed::{Packer, exe};
use krate_native_proto::manifest::{HostChildSpec, MANIFEST_FILE, Manifest};

use self::report::{Report, TargetReport};
use self::runtimes::Child;
pub(crate) use self::runtimes::is_version;
use crate::app::shell::{Parts, copy_tree, executable, file_safe};
use crate::app::{self, App, Build, Target, effective, io_error, workers};
use crate::go::Purpose;
use crate::host::{Kind, QUICKJS, SCRIPTC};
use crate::package::icons::Icon;
use crate::package::meta::{Meta, icon_error};
use crate::{Project, runtime};

/// The directory of the programs beside the app.
const HOST: &str = "host";
const NO_SHELL: &str = "KR7215";
/// The app needs the shell with the native renderer.
const NO_NATIVE_SHELL: &str = "KR7323";

/// Finds the shell for a target with what the app needs of it.
pub type FindShell<'f> = &'f dyn Fn(&Target, Parts) -> Result<PathBuf, String>;

pub struct Release<'r> {
    /// The directory of the output.
    pub out: PathBuf,
    pub targets: Vec<Target>,
    pub verbose: bool,
    pub shell: FindShell<'r>,
}

/// A file for a target.
pub struct Made {
    pub target: Target,
    pub program: PathBuf,
    pub size: u64,
}

pub struct Released {
    pub app: App,
    pub made: Vec<Made>,
    pub notes: Vec<String>,
}

type Result<T, E = Vec<Diagnostic>> = std::result::Result<T, E>;

impl Release<'_> {
    pub fn build(&self, builder: Builder) -> Result<Released> {
        let (root, config) = (builder.root.clone(), builder.config.clone());
        let native = effective(&config);
        let work = crate::Code::dir_of(&root).join("release");
        let build = Build {
            out: work.join("stage"),
            verbose: self.verbose,
            pages_only: true,
            ..Build::default()
        };
        let app = app::build(builder, &build)?;
        let (children, scriptc_only) = plan(&app);
        let mut manifest = app.manifest.clone();
        if scriptc_only {
            manifest.host_js = None;
        }
        let mut notes = Vec::new();
        let making = Making {
            release: self,
            project: &Project::read(&root, &config),
            native: &native,
            app: &app,
            children,
            manifest,
            profile: profile(&root, &config, &native.release.pgo, &mut notes),
            work,
            meta: Meta::read(&root, &native, app.manifest.clone())?,
        };
        let parts = parts(&app, &making.manifest);
        let mut made = Vec::new();
        let mut targets = Vec::new();
        for target in &self.targets {
            let (one, host) = making.target(target, parts)?;
            targets.push(TargetReport::of(&self.out, &one, host));
            made.push(one);
        }
        let profile = making.profile.as_deref();
        let report = Report::of(&root, &app, &native, Some(parts), profile, targets);
        report.write(&self.out)?;
        Ok(Released { app, made, notes })
    }
}

/// The profile for the Go compiler, when the project has one.
fn profile(
    root: &Path,
    config: &krate_config::Config,
    name: &str,
    notes: &mut Vec<String>,
) -> Option<PathBuf> {
    if name.is_empty() {
        return None;
    }
    let path = krate_diag::paths::native(root.join(name));
    if path.is_file() {
        return Some(path);
    }
    let asked = config.native.as_ref().map(|n| &*n.release.pgo);
    if asked.is_some_and(|p| !p.is_empty()) {
        notes.push(format!("native.release.pgo {name} does not exist; building without profile-guided optimization (krate native profile creates it)"));
    }
    None
}

/// The host code that runs in processes of its own, by the index of its group,
/// and whether the bundle for the shell has nothing but what scriptc compiles.
fn plan(app: &App) -> (Vec<usize>, bool) {
    let groups = &app.code.host.groups;
    let compiled = |r: &str| r == SCRIPTC || runtime::is_child(r);
    let children = (0..groups.len()).filter(|i| compiled(&groups[*i].runtime));
    let of = |runtime: &str| groups.iter().find(|g| g.runtime == runtime);
    let only = of(SCRIPTC).is_some_and(|native| {
        of(QUICKJS).is_some_and(|shell| {
            let ids: Vec<&str> = native.registered.iter().map(|r| &*r.id).collect();
            shell.registered.iter().all(|r| ids.contains(&&*r.id))
        })
    });
    (children.collect(), only)
}

/// What an app needs of the shell.
pub fn parts(app: &App, manifest: &Manifest) -> Parts {
    let of_go = app.code.go.iter().flat_map(|(_, h)| &h.areas);
    let of_rust = app.code.rust.iter().flat_map(|h| &h.areas);
    let imported: Vec<&String> = of_go.chain(of_rust).collect();
    let imports = |area: &str| imported.iter().any(|a| *a == area);
    let permits = |area: &str| crate::capability::covers(&app.manifest.permissions, area);
    let needs = |area: &str| permits(area) || imports(area);
    Parts {
        typescript: manifest.host_js.is_some(),
        sqlite: needs("kv") || needs("db"),
    }
}

struct Making<'m> {
    release: &'m Release<'m>,
    project: &'m Project<'m>,
    native: &'m krate_config::native::NativeConfig,
    app: &'m App,
    children: Vec<usize>,
    /// What all targets have in common.
    manifest: Manifest,
    profile: Option<PathBuf>,
    work: PathBuf,
    meta: Meta,
}

impl Making<'_> {
    /// Makes the file for a target. Gives what has to stay beside it, too.
    fn target(&self, target: &Target, parts: Parts) -> Result<(Made, Vec<String>)> {
        let (os, arch) = (&target.os, &target.arch);
        let shell = (self.release.shell)(target, parts).map_err(|why| {
            let (code, name) = if self.native.renderer == "native" {
                (NO_NATIVE_SHELL, "krate-shell-native")
            } else {
                (NO_SHELL, "krate-shell")
            };
            let hint =
                format!("pass --shell <path>, or set KRATE_SHELL to a {name} for {os}/{arch}");
            vec![
                Diagnostic::error(format!("no shell to build the app for {os}/{arch}: {why}"))
                    .with_code(code)
                    .with_hint(hint),
            ]
        })?;
        let name = format!("{os}-{arch}");
        let dir = self.release.out.join(&name);
        let empty = |dir: &Path| {
            match std::fs::remove_dir_all(dir) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
            std::fs::create_dir_all(dir)
        };
        empty(&dir).map_err(|e| io_error("preparing the output directory", &e))?;

        let mut manifest = self.manifest.clone();
        let mut beside = self.children(target, &dir, &mut manifest)?;
        let mut build = Build {
            out: dir.clone(),
            target: target.clone(),
            verbose: self.release.verbose,
            ..Build::default()
        };
        manifest.workers =
            workers::write(self.project, self.native, &build, &RolldownBundler, &dir)?;
        if !manifest.workers.is_empty() {
            beside.push(format!("{name}/{}", workers::DIR));
        }
        // Engines read extensions from the disk.
        if !manifest.extensions.is_empty() {
            copy_tree(&self.app.dir.join("extensions"), &dir.join("extensions"))
                .map_err(|e| io_error("copying the extensions", &e))?;
            beside.push(format!("{name}/extensions"));
        }
        build.out = self.work.join(&name);
        let go = self.go(target, &build.out, &mut manifest)?;
        let rust = self.rust(target, &build.out, &mut manifest)?;
        let programs: Vec<(String, Vec<u8>)> = go.into_iter().chain(rust).collect();
        let logic = self.logic(&build)?;

        let archive = self
            .archive(&manifest, &programs, logic.as_deref())
            .map_err(|e| io_error("packing the app", &e))?;
        let program = dir.join(target.program(&file_safe(&manifest.product_name)));
        let made = std::fs::read(&shell)
            .map_err(|e| format!("{}: {e}", shell.display()))
            .and_then(|mut data| {
                if os == "windows" {
                    exe::dress(&mut data, &self.resources()?)?;
                }
                exe::attach(&mut data, &archive, &manifest.app_id)?;
                let write = || {
                    std::fs::write(&program, &data)?;
                    executable(&program)
                };
                write().map_err(|e| format!("{}: {e}", program.display()))?;
                Ok(data.len() as u64)
            });
        let size = made.map_err(|why| {
            let message = format!("building the executable for {os}/{arch}: {why}");
            vec![Diagnostic::error(message).with_code(NO_SHELL)]
        })?;
        let made = Made {
            target: target.clone(),
            program,
            size,
        };
        Ok((made, beside))
    }

    /// Compiles the page scripts for a target of the native renderer, and gives
    /// the directory with them.
    fn logic(&self, build: &Build) -> Result<Option<PathBuf>> {
        if self.native.renderer != "native" {
            return Ok(None);
        }
        let root = self.project.root;
        let scripts =
            crate::logic::Scripts::of(root, self.native, &self.app.dir, &build.out, build);
        for note in scripts.build()? {
            krate_diag::outln!("  ! {note}");
        }
        Ok(Some(build.out.clone()))
    }

    /// Compiles the host children into the directory of the target.
    fn children(
        &self,
        target: &Target,
        dir: &Path,
        manifest: &mut Manifest,
    ) -> Result<Vec<String>> {
        let host = &self.native.host;
        manifest.host_children.clear();
        let mut beside = Vec::new();
        for group in self.children.iter().map(|i| &self.app.code.host.groups[*i]) {
            let child = Child {
                runtime: &group.runtime,
                bundle: &group.bundle,
                version: &host.version,
                permissions: &manifest.permissions,
                verbose: self.release.verbose,
            };
            if host.bundle == Some(false) {
                return Err(child.not_bundled());
            }
            krate_diag::outln!(
                "  > Compiling the {} host ({}/{})",
                group.runtime,
                target.os,
                target.arch
            );
            let bundler: &dyn Bundler = &RolldownBundler;
            child.compile(bundler, target, &dir.join(HOST))?;
            let entry = format!("{HOST}/{}", target.program(&child.name()));
            beside.push(format!("{}-{}/{entry}", target.os, target.arch));
            manifest.host_children.push(HostChildSpec {
                runtime: group.runtime.clone(),
                entry,
                funcs: sorted(group.ids(Kind::Func)),
                streams: sorted(group.ids(Kind::Stream)),
                signals: sorted(group.ids(Kind::Signal)),
                ..HostChildSpec::default()
            });
        }
        Ok(beside)
    }

    /// Compiles the Go host, which goes into the file. Gives its name there.
    fn go(
        &self,
        target: &Target,
        work: &Path,
        manifest: &mut Manifest,
    ) -> Result<Option<(String, Vec<u8>)>> {
        let (Some((go, host)), Some(spec)) = (&self.app.code.go, &mut manifest.go_host) else {
            return Ok(None);
        };
        spec.binary = format!("gohost/{}", target.program("krate-gohost"));
        let to = work.join(&spec.binary);
        let purpose = Purpose::Release(self.profile.as_deref());
        go.compile(host, &self.app.code.dir, &to, target, purpose)?;
        let program =
            std::fs::read(&to).map_err(|e| io_error("reading the program of the Go host", &e))?;
        spec.sha256 = krate_native_embed::sha256(&program);
        Ok(Some((spec.binary.clone(), program)))
    }

    /// The same for the Rust host.
    fn rust(
        &self,
        target: &Target,
        work: &Path,
        manifest: &mut Manifest,
    ) -> Result<Option<(String, Vec<u8>)>> {
        let (Some(host), Some(spec)) = (&self.app.code.rust, &mut manifest.rust_host) else {
            return Ok(None);
        };
        spec.binary = format!("rusthost/{}", target.program("krate-rusthost"));
        let to = work.join(&spec.binary);
        host.compile(&to, target, Purpose::Release(None))?;
        let program =
            std::fs::read(&to).map_err(|e| io_error("reading the program of the Rust host", &e))?;
        spec.sha256 = krate_native_embed::sha256(&program);
        Ok(Some((spec.binary.clone(), program)))
    }

    /// Packs the files of the app that the shell reads out of itself.
    fn archive(
        &self,
        manifest: &Manifest,
        programs: &[(String, Vec<u8>)],
        logic: Option<&Path>,
    ) -> std::io::Result<Vec<u8>> {
        let mut pack = Packer::default();
        let json = serde_json::to_string_pretty(manifest)? + "\n";
        pack.add(MANIFEST_FILE, json.as_bytes())?;
        for (name, program) in programs {
            pack.add(name, program)?;
        }
        let mut files = Vec::new();
        list(&self.app.dir, "", &mut files)?;
        files.sort_unstable();
        let script = manifest.host_js.as_ref();
        for name in files {
            let wanted = match name.split_once('/') {
                Some((HOST, _)) => script.is_some_and(|s| name == s.bundle || name == s.map),
                Some(("extensions", _)) => false,
                _ => name != MANIFEST_FILE,
            };
            if wanted {
                pack.add(&name, &std::fs::read(self.app.dir.join(&name))?)?;
            }
        }
        if let Some(made) = logic {
            crate::logic::add(made, &mut pack)?;
        }
        pack.finish()
    }

    fn resources(&self) -> Result<Resources, String> {
        resources(&self.meta).map_err(|d| d.first().map_or_else(String::new, |d| d.message.clone()))
    }
}

/// What the Explorer shows of the program.
pub fn resources(meta: &Meta) -> Result<Resources> {
    let icon = Icon::read(meta.icon.as_deref(), &meta.app_id);
    let icons = icon.and_then(|i| i.windows());
    let at = meta.icon.as_deref().unwrap_or(Path::new("native.icons"));
    Ok(Resources {
        app_id: meta.app_id.clone(),
        product: meta.product.clone(),
        program: format!("{}.exe", meta.file_name()),
        version: meta.version.text.clone(),
        numbers: meta.version.windows(),
        publisher: meta.publisher_name(),
        icons: icons.map_err(|why| icon_error(at, why))?,
    })
}

fn sorted(ids: Vec<&str>) -> Vec<String> {
    let mut ids: Vec<String> = ids.into_iter().map(str::to_owned).collect();
    ids.sort_unstable();
    ids
}

/// The files below a directory, with `/` in their names.
fn list(root: &Path, inside: &str, to: &mut Vec<String>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(root.join(inside))? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name
            .to_str()
            .ok_or_else(|| std::io::Error::other(format!("{} is not UTF-8", name.display())))?;
        let name = if inside.is_empty() {
            name.to_owned()
        } else {
            format!("{inside}/{name}")
        };
        if entry.path().is_dir() {
            list(root, &name, to)?;
        } else {
            to.push(name);
        }
    }
    Ok(())
}
