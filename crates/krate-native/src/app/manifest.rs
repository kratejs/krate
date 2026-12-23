//! `app.json`, and the files it names.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use krate_build::BuildReport;
use krate_bundler::Bundler;
use krate_config::native::{NativeConfig, NativeWindow, native_default_permissions};
use krate_diag::{Diagnostic, Severity};
use krate_native_proto::manifest::{
    AutomationSpec, ChromeSpec, Fallback, GoHostSpec, HostChildSpec, HostJsSpec, MANIFEST_FILE,
    MacSpec, Manifest, MediaSpec, OverlaySpec, PointSpec, UpdaterSpec, WindowSpec,
};
use krate_native_proto::permission::PermissionTable;

use super::{Build, UNFINISHED, icon, io_error, purpose, shell, workers};
use crate::capability::{Needs, covers};
use crate::features::Uses;
use crate::host::{Kind, QUICKJS};
use crate::{Code, Project, runtime};

const USAGE: &str = "KR7290";
const MANIFEST: &str = "KR7192";

/// The program of the Go or the Rust host.
#[derive(Debug, Clone)]
pub struct GoBinary {
    /// Its name without an ending. While an app is developed each new build has
    /// a new one, because Windows holds the file of a program that runs.
    pub name: String,
    /// It is there already.
    pub kept: bool,
}

impl GoBinary {
    /// The program of the Rust host.
    pub fn rust() -> Self {
        Self {
            name: "krate-rusthost".into(),
            kept: false,
        }
    }
}

impl Default for GoBinary {
    fn default() -> Self {
        Self {
            name: "krate-gohost".into(),
            kept: false,
        }
    }
}

/// Everything but the UI.
pub struct Making<'m> {
    pub project: &'m Project<'m>,
    pub native: &'m NativeConfig,
    pub build: &'m Build,
    pub app: &'m Path,
    pub code: &'m Code,
    pub uses: &'m Uses,
    pub go: GoBinary,
    pub rust: GoBinary,
    pub notes: Vec<String>,
    pub warnings: Vec<Diagnostic>,
}

type Errors = Vec<Diagnostic>;

impl Making<'_> {
    /// Writes the files and the manifest.
    pub fn write(
        &mut self,
        site: Option<&BuildReport>,
        needs: Option<Needs>,
        bundler: &dyn Bundler,
    ) -> Result<(Manifest, Option<Needs>), Errors> {
        std::fs::write(self.app.join(UNFINISHED), "")
            .map_err(|e| io_error("writing the app directory", &e))?;
        let develop = self.build.develop.is_some();
        let mut m = self.names();
        m.assets = "dist".into();
        if let Some(site) = site {
            m.fallbacks = fallbacks(site, &self.app.join("dist"));
            m.features = Some(self.uses.features_with(&self.native.features));
        }
        m.memory.clone_from(&self.native.memory);
        m.single_instance = !self.native.file_associations.is_empty();
        m.media = media(self.native, self.uses);
        if self.native.bundle.macos.agent {
            m.mac = Some(MacSpec { agent: true });
        }
        if self.native.renderer != "webview" {
            m.renderer.clone_from(&self.native.renderer);
            m.renderer_window.clone_from(&self.native.renderer_window);
        }
        m.debug = develop || self.native.debug;
        if !develop && self.native.platforms.iter().any(|p| p == "macos") {
            let missing = self.missing_usage();
            self.warnings.extend(missing);
        }
        self.icon(&mut m)
            .map_err(|e| io_error("writing the icon", &e))?;
        let needs = self.permissions(&mut m, needs)?;
        self.host(&mut m)
            .map_err(|e| io_error("writing the host code", &e))?;
        if !self.build.pages_only {
            m.workers = workers::write(self.project, self.native, self.build, bundler, self.app)?;
        }
        self.extensions(&mut m)?;
        self.automation(&mut m);
        m.updater = self.native.updater.as_ref().map(|u| UpdaterSpec {
            url: u.url.clone(),
            public_key: u.public_key.clone(),
            channel: u.channel.clone(),
            max_starts: u.max_starts,
            health_timeout: u.health_timeout,
            confirm: u.confirm.clone(),
        });
        self.compile_go(&mut m)?;
        self.compile_rust(&mut m)?;
        self.save(&m)?;
        Ok((m, needs))
    }

    /// The names of the app and its window.
    fn names(&mut self) -> Manifest {
        let n = self.native;
        let or = |text: &str, other: String| if text.is_empty() { other } else { text.into() };
        let root = self.project.root.file_name().unwrap_or_default();
        let product = or(&n.product_name, root.to_string_lossy().into_owned());
        let id = or(&n.app_id, default_id(&product));
        if n.app_id.is_empty() {
            self.notes
                .push(format!("native.appId is not set; using {id}"));
        }
        let w = &n.window;
        Manifest {
            app_id: id,
            version: or(&n.version, "0.1.0".into()),
            window: WindowSpec {
                title: product.clone(),
                width: w.width,
                height: w.height,
                resizable: Some(w.resizable != Some(false)),
                path: "/".into(),
                permissions: w.permissions.clone(),
                keep_alive: w.keep_alive,
                context_menu: w.context_menu.clone(),
                chrome: chrome(w),
            },
            product_name: product,
            ..Manifest::default()
        }
    }

    fn icon(&mut self, m: &mut Manifest) -> std::io::Result<()> {
        if self.native.icons.is_empty() {
            return Ok(());
        }
        match icon::read(self.project.root, &self.native.icons) {
            Ok(png) => {
                m.icon = "icon.png".into();
                std::fs::write(self.app.join(&m.icon), png)
            }
            Err(why) => {
                self.notes
                    .push(format!("{why}; the windows keep the default icon"));
                Ok(())
            }
        }
    }

    /// The permissions of the app. A build for people grants what the code
    /// needs and nothing else.
    fn permissions(
        &mut self,
        m: &mut Manifest,
        needs: Option<Needs>,
    ) -> Result<Option<Needs>, Errors> {
        let allowed = &self.native.permissions;
        let Some(mut needs) = needs else {
            m.permissions = self.permissions_while_developed();
            m.permissions = with_workers(std::mem::take(&mut m.permissions), self.native);
            return Ok(None);
        };
        needs.add_webview(self.uses);
        let refused = needs.refused(allowed);
        if !refused.is_empty() {
            return Err(refused);
        }
        if m.single_instance {
            // Files that are opened reach the app through this area.
            needs.require("app");
        }
        m.permissions = with_workers(needs.permissions(), self.native);
        m.strict_permissions = true;
        if let Some(of_window) = &mut m.window.permissions {
            of_window.retain(|p| covers(&m.permissions, p));
        }
        Ok(Some(needs))
    }

    /// The list of the config, or else the defaults with what the pages ask
    /// the webview for.
    fn permissions_while_developed(&mut self) -> Vec<String> {
        let listed = &self.native.permissions;
        let devices = [
            (self.uses.captures(), "media"),
            (self.uses.location, "location"),
        ];
        let asked = devices.iter().filter(|(used, _)| *used).map(|(_, p)| *p);
        let asked: Vec<&str> = asked.collect();
        if listed.is_empty() {
            if asked.is_empty() {
                return Vec::new();
            }
            let mut all = native_default_permissions().to_vec();
            all.extend(asked.iter().map(|p| (*p).to_owned()));
            return all;
        }
        let file = self.uses.at.as_ref().map_or("the UI", |(f, _)| f);
        for p in asked.iter().filter(|p| !covers(listed, p)) {
            self.notes.push(format!("{file} uses the webview's camera, microphone, screen capture or location, but native.permissions does not list {p:?}: the shell will deny those requests"));
        }
        listed.clone()
    }

    /// Without a sentence for its prompt macOS ends an app that asks for a
    /// device.
    fn missing_usage(&self) -> Vec<Diagnostic> {
        let (u, said) = (self.uses, &self.native.media.usage);
        let Some((file, line)) = &u.at else {
            return Vec::new();
        };
        let all = [
            (u.camera, &said.camera, "camera", "the camera"),
            (
                u.microphone,
                &said.microphone,
                "microphone",
                "the microphone",
            ),
            (u.location, &said.location, "location", "the location"),
            (
                u.screen,
                &said.screen_capture,
                "screenCapture",
                "screen capture",
            ),
        ];
        let missing = all
            .iter()
            .filter(|(used, said, ..)| *used && said.is_empty());
        let warn = |(_, _, key, what): &(bool, &String, &str, &str)| {
            let message = format!("the UI uses {what} but native.media.usage.{key} is not set");
            let hint = format!(
                "set native.media.usage.{key} to the sentence macOS shows in its consent prompt; packaging uses a generic one until then"
            );
            let line = i64::try_from(*line).unwrap_or(1);
            Diagnostic::new(file, line, 1, message, hint, "")
                .with_code(USAGE)
                .with_severity(Severity::Warning)
        };
        missing.map(warn).collect()
    }

    /// Copies the bundles of TypeScript host code.
    fn host(&mut self, m: &mut Manifest) -> std::io::Result<()> {
        let none = Vec::new();
        let mut inspect = self
            .build
            .develop
            .as_ref()
            .map_or(&none, |d| &d.inspect)
            .iter();
        for g in &self.code.host.groups {
            let shell = g.runtime == QUICKJS;
            // Compiled code is made by a release. Its bundle for the shell runs
            // until then.
            if !shell && !runtime::is_child(&g.runtime) {
                continue;
            }
            let (dir, file) = if shell {
                ("host".to_owned(), "host.js")
            } else {
                (format!("host/{}", g.runtime), "host.mjs")
            };
            std::fs::create_dir_all(self.app.join(&dir))?;
            let (bundle, map) = (format!("{dir}/{file}"), format!("{dir}/{file}.map"));
            std::fs::copy(&g.bundle, self.app.join(&bundle))?;
            std::fs::copy(&g.map, self.app.join(&map))?;
            if shell {
                m.host_js = Some(HostJsSpec {
                    bundle,
                    map,
                    memory_mb: self.native.host.memory_mb,
                });
                continue;
            }
            let at = inspect.next().map(|a| &**a);
            let command = runtime::command(&g.runtime, &self.native.permissions, at);
            if !self.build.pages_only && crate::go::program(&command[0]).is_none() {
                self.notes.push(format!("{} is not on PATH: this app directory needs it to start its host code (a release build bundles the runtime)", command[0]));
            }
            m.host_children.push(HostChildSpec {
                runtime: g.runtime.clone(),
                entry: bundle,
                map,
                command,
                funcs: owned(g.ids(Kind::Func)),
                streams: owned(g.ids(Kind::Stream)),
                signals: owned(g.ids(Kind::Signal)),
            });
        }
        Ok(())
    }

    fn extensions(&self, m: &mut Manifest) -> Result<(), Errors> {
        for listed in &self.native.extensions {
            let from = krate_diag::paths::native(self.project.root.join(listed));
            if !from.join("manifest.json").is_file() {
                let message = format!("native.extensions entry {listed:?} has no manifest.json");
                let hint = "list the folder of an unpacked extension";
                return Err(vec![self.project.in_config(MANIFEST, &message, hint)]);
            }
            let name = from.file_name().unwrap_or_default().to_string_lossy();
            let to = format!("extensions/{name}");
            shell::copy_tree(&from, &self.app.join(&to))
                .map_err(|e| io_error(&format!("copying {listed}"), &e))?;
            m.extensions.push(to);
        }
        Ok(())
    }

    fn automation(&mut self, m: &mut Manifest) {
        let Some(a) = &self.native.automation else {
            return;
        };
        if m.debug {
            m.automation = Some(AutomationSpec { port: a.port });
        } else {
            self.notes.push("native.automation is ignored in a release build; set native.debug to keep the debugging endpoint".into());
        }
    }

    /// Compiles the Go host.
    fn compile_go(&self, m: &mut Manifest) -> Result<(), Errors> {
        let Some((go, host)) = &self.code.go else {
            return Ok(());
        };
        if host.glue.is_empty() {
            return Ok(());
        }
        let binary = format!("gohost/{}", self.build.target.program(&self.go.name));
        m.go_host = Some(GoHostSpec {
            binary: binary.clone(),
            sha256: String::new(),
            // Without those that have run already.
            funcs: owned(host.served()),
            streams: owned(host.ids(Kind::Stream)),
            signals: owned(host.ids(Kind::Signal)),
        });
        if self.go.kept {
            return Ok(());
        }
        let to = self.app.join(binary);
        go.compile(
            host,
            &self.code.dir,
            &to,
            &self.build.target,
            purpose(self.build),
        )
    }

    /// Compiles the Rust host.
    fn compile_rust(&self, m: &mut Manifest) -> Result<(), Errors> {
        let Some(host) = &self.code.rust else {
            return Ok(());
        };
        // Everything the UI imports may have run already.
        if !host.serves() {
            return Ok(());
        }
        let binary = format!("rusthost/{}", self.build.target.program(&self.rust.name));
        m.rust_host = Some(GoHostSpec {
            binary: binary.clone(),
            sha256: String::new(),
            funcs: owned(host.served()),
            streams: owned(host.ids(Kind::Stream)),
            signals: owned(host.ids(Kind::Signal)),
        });
        if self.rust.kept {
            return Ok(());
        }
        let to = self.app.join(binary);
        host.compile(&to, &self.build.target, purpose(self.build))
    }

    /// Writes the manifest after the shell's own checks of it.
    fn save(&self, m: &Manifest) -> Result<(), Errors> {
        let json = serde_json::to_string_pretty(m).unwrap_or_default() + "\n";
        let table = Arc::new(PermissionTable::default());
        if let Err(why) = Manifest::parse(json.as_bytes(), MANIFEST_FILE, &table) {
            let hint = "the shell would refuse this app: change the setting of the native block that the message names";
            return Err(vec![self.project.in_config(MANIFEST, &why, hint)]);
        }
        std::fs::write(self.app.join(MANIFEST_FILE), json)
            .and_then(|()| std::fs::remove_file(self.app.join(UNFINISHED)))
            .map_err(|e| io_error("writing app.json", &e))
    }
}

fn owned(ids: Vec<&str>) -> Vec<String> {
    let mut ids: Vec<String> = ids.into_iter().map(str::to_owned).collect();
    ids.sort_unstable();
    ids
}

/// An id for an app that has none: its name behind a domain nobody owns.
fn default_id(product: &str) -> String {
    let letters = product.to_ascii_lowercase();
    let letters: String = letters
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect();
    if letters.is_empty() {
        return "com.example.app".into();
    }
    // A part of an id starts with a letter.
    let digit = letters.starts_with(|c: char| c.is_ascii_digit());
    format!("com.example.{}{letters}", if digit { "app" } else { "" })
}

/// The pages of dynamic routes that take params the build does not know.
fn fallbacks(site: &BuildReport, dist: &Path) -> Vec<Fallback> {
    let pages = site.routes.iter().filter(|r| r.template);
    let there = pages.filter(|r| dist.join(&r.html_file).is_file());
    let all: BTreeMap<String, String> = there
        .map(|r| {
            let pattern = format!("/{}", r.path.trim_matches('/'));
            (pattern, r.html_file.replace('\\', "/"))
        })
        .collect();
    let mut all: Vec<(String, String)> = all.into_iter().collect();
    all.sort_by_key(|(p, _)| krate_config::route_order::pattern_rank(p));
    let each = all.into_iter();
    each.map(|(pattern, file)| Fallback { pattern, file })
        .collect()
}

/// The app has to have what its workers have.
fn with_workers(mut permissions: Vec<String>, native: &NativeConfig) -> Vec<String> {
    let wanted = native.workers.iter().flat_map(|(_, w)| &w.permissions);
    let missing: Vec<String> = wanted
        .filter(|p| !covers(&permissions, p))
        .cloned()
        .collect();
    if missing.is_empty() {
        return permissions;
    }
    if permissions.is_empty() {
        permissions = native_default_permissions().to_vec();
    }
    permissions.extend(missing);
    permissions.sort_unstable();
    permissions.dedup();
    permissions
}

fn media(native: &NativeConfig, uses: &Uses) -> Option<MediaSpec> {
    let m = &native.media;
    let all = [
        ("camera", &m.camera),
        ("microphone", &m.microphone),
        ("screen", &m.screen),
        ("location", &m.location),
        ("notifications", &m.notifications),
        ("clipboardRead", &m.clipboard_read),
    ];
    let set = all.iter().filter(|(_, policy)| !policy.is_empty());
    let spec = MediaSpec {
        policy: set
            .map(|(kind, p)| ((*kind).to_owned(), (*p).clone()))
            .collect(),
        no_remember: m.remember == Some(false),
        uses: uses.devices(),
    };
    (spec != MediaSpec::default()).then_some(spec)
}

/// The chrome of a window that is not a plain one of its system.
fn chrome(w: &NativeWindow) -> Option<ChromeSpec> {
    let overlay = w.title_bar_overlay.as_ref().filter(|o| !o.off);
    let spec = ChromeSpec {
        title_bar: match &*w.title_bar {
            "native" => String::new(),
            other => other.into(),
        },
        transparent: w.transparent,
        backdrop: w.backdrop.clone(),
        vibrancy: w.vibrancy.clone(),
        title_bar_overlay: overlay.map(|o| OverlaySpec {
            color: o.color.clone(),
            symbol_color: o.symbol_color.clone(),
            height: o.height,
        }),
        traffic_light_position: w
            .traffic_light_position
            .as_ref()
            .map(|p| PointSpec { x: p.x, y: p.y }),
        tabbing_identifier: w.tabbing_identifier.clone(),
        tabbing_mode: w.tabbing_mode.clone(),
    };
    (spec != ChromeSpec::default()).then_some(spec)
}
