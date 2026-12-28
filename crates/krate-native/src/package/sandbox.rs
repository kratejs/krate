//! Flatpak and Snap, whose sandboxes are opened as far as the permissions of the
//! app need it.
//!
//! The project for the tool of each is always written, and the package itself
//! where the tool is installed.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::Path;

use krate_config::native::native_default_permissions;

use krate_native_proto::libraries;
use super::linux::{desktop_entry, metainfo, mime_types, theme};
use super::meta::{Meta, one_line};
use super::tree::Tree;
use super::{Artifact, Making, Result, problem, wrote};

const SANDBOX: &str = "KR7302";
const RUNTIME: &str = "org.gnome.Platform";
const RUNTIME_VERSION: &str = "48";

/// A text in YAML.
fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => {}
            c => out.push(c),
        }
    }
    out + "\""
}

impl Meta {
    /// Whether the app has a permission or a part of it.
    fn has(&self, name: &str) -> bool {
        let own = &self.app.permissions;
        let list = if own.is_empty() && !self.app.strict_permissions {
            native_default_permissions()
        } else {
            &own[..]
        };
        list.iter().any(|p| {
            let rest = p.strip_prefix(name);
            rest.is_some_and(|r| r.is_empty() || r.starts_with([':', '.']))
        })
    }

    /// Whether anything of the app talks to the network.
    fn needs_network(&self) -> bool {
        ["net", "location", "media", "updater", "remote"]
            .iter()
            .any(|p| self.has(p))
            || ["camera", "microphone", "location"]
                .iter()
                .any(|k| self.uses(k))
    }
}

/// What is set apart from what the config adds.
fn with(own: BTreeSet<&str>, more: &[String]) -> Vec<String> {
    let added = more.iter().filter(|a| !own.contains(&***a));
    own.iter()
        .map(|a| (*a).to_owned())
        .chain(added.cloned())
        .collect()
}

/// The holes in the sandbox of Flatpak.
fn finish_args(m: &Meta) -> Vec<String> {
    let mut args = BTreeSet::from([
        "--share=ipc",
        "--socket=wayland",
        "--socket=fallback-x11",
        "--device=dri",
        "--socket=pulseaudio",
    ]);
    let films = ["camera", "microphone", "screen"];
    for (needed, arg) in [
        (m.needs_network(), "--share=network"),
        (m.has("notify"), "--talk-name=org.freedesktop.Notifications"),
        (m.has("tray"), "--talk-name=org.kde.StatusNotifierWatcher"),
        (m.has("os:secrets"), "--talk-name=org.freedesktop.secrets"),
        (
            m.has("media") || films.iter().any(|k| m.uses(k)),
            "--filesystem=xdg-run/pipewire-0",
        ),
        (
            m.has("location") || m.uses("location"),
            "--system-talk-name=org.freedesktop.GeoClue2",
        ),
        (m.has("power"), "--talk-name=org.freedesktop.ScreenSaver"),
    ] {
        if needed {
            args.insert(arg);
        }
    }
    if m.app.renderer == "native" {
        // It draws on the processor, into a window of X11, which a session of
        // Wayland has through XWayland. `fallback-x11` would not give it there.
        for unused in ["--socket=wayland", "--socket=fallback-x11", "--device=dri"] {
            args.remove(unused);
        }
        args.insert("--socket=x11");
    }
    with(args, &m.native.bundle.linux.flatpak.finish_args)
}

/// What a snap is connected to.
fn plugs(m: &Meta) -> Vec<String> {
    let mut plugs = BTreeSet::from([
        "desktop",
        "desktop-legacy",
        "wayland",
        "x11",
        "opengl",
        "audio-playback",
        "home",
    ]);
    for (needed, plug) in [
        (m.needs_network(), "network"),
        // Has the names on the bus that a tray icon and a notification use.
        (m.has("tray") || m.has("notify"), "unity7"),
        (m.has("os:secrets"), "password-manager-service"),
        (m.has("power:inhibit"), "screen-inhibit-control"),
        (m.uses("camera"), "camera"),
        (m.uses("microphone"), "audio-record"),
        (m.has("fs") || m.has("dialog"), "removable-media"),
    ] {
        if needed {
            plugs.insert(plug);
        }
    }
    with(plugs, &m.native.bundle.linux.snap.plugs)
}

/// The runtime of the app with its version, and the SDK that belongs to it.
fn runtime(m: &Meta) -> (String, String, String) {
    let flatpak = &m.native.bundle.linux.flatpak;
    let or = |text: &str, other: &str| if text.is_empty() { other } else { text }.to_owned();
    let runtime = or(&flatpak.runtime, RUNTIME);
    let sdk = format!("{}.Sdk", runtime.trim_end_matches(".Platform"));
    (runtime, or(&flatpak.runtime_version, RUNTIME_VERSION), sdk)
}

fn flatpak_manifest(m: &Meta, source: &str) -> String {
    let (id, slug) = (&m.app_id, m.slug());
    let (runtime, version, sdk) = runtime(m);
    let mut out = format!(
        "# Generated by krate native package. Edit krate.config.ts, not this file.\napp-id: {id}\nruntime: {runtime}\nruntime-version: {}\nsdk: {sdk}\ncommand: {slug}\nfinish-args:\n",
        quoted(&version)
    );
    for arg in finish_args(m) {
        let _ = writeln!(out, "  - {}", quoted(&arg));
    }
    let _ = write!(
        out,
        "modules:\n  - name: {slug}\n    buildsystem: simple\n    build-commands:\n"
    );
    let install =
        |from: &str, to: &str| format!("install -Dm644 {id}{from} /app/share/{to}/{id}{from}");
    let mut commands = vec![
        format!("install -d /app/lib/{slug} /app/bin"),
        format!("cp -a files/. /app/lib/{slug}/"),
        format!("ln -s ../lib/{slug}/{slug} /app/bin/{slug}"),
        install(".desktop", "applications"),
        install(".metainfo.xml", "metainfo"),
        "cp -a icons/. /app/share/icons/".into(),
    ];
    if !m.files.is_empty() {
        commands.push(install(".xml", "mime/packages"));
    }
    for command in commands {
        let _ = writeln!(out, "      - {}", quoted(&command));
    }
    out + "    sources:\n" + source
}

/// Stores name an app by its id, which has three parts there.
fn check_id(m: &Meta, format: &str) -> Result<()> {
    if m.app_id.matches('.').count() >= 2 {
        return Ok(());
    }
    let message = format!(
        "a {format} needs an app id with at least three parts, such as com.acme.notes (got {:?})",
        m.app_id
    );
    let hint = "Flathub and the Snap Store build their ids from the reverse-DNS app id";
    Err(problem(SANDBOX, "native.appId", message, hint))
}

/// The end of what a tool wrote, for an error.
fn tail(text: &str, lines: usize) -> String {
    let all: Vec<&str> = text.trim().lines().collect();
    let last = &all[all.len().saturating_sub(lines)..];
    format!("    {}", last.join("\n    "))
}

/// Lets `appstreamcli` read what software centers get. Its remarks matter for
/// Flathub, and only errors stop a package.
fn validate(making: &mut Making<'_>, file: &Path) -> Result<()> {
    let Some(mut tool) = making.tool("appstreamcli") else {
        making.note("the AppStream metainfo was not validated: appstreamcli is not installed (apt install appstream)");
        return Ok(());
    };
    tool.args(["validate", "--no-net"]).arg(file);
    let Err(said) = making.run(&mut tool) else {
        return Ok(());
    };
    let kind = |k: &str| said.lines().any(|l| l.trim_start().starts_with(k));
    if !kind("E:") && ["W:", "I:", "P:"].iter().any(|k| kind(k)) {
        making.note(format!("appstreamcli has remarks about the AppStream metainfo (set native.bundle.linux.summary, description, license and homepage before publishing to Flathub):\n{}", tail(&said, 12)));
        return Ok(());
    }
    let message = format!("appstreamcli rejected the metainfo:\n{}", tail(&said, 12));
    let hint = "set native.bundle.linux.summary, description, license and homepage; the file is kept in the flatpak directory";
    Err(problem(SANDBOX, &file.to_string_lossy(), message, hint))
}

/// Writes a project directory anew.
fn project(dir: &Path, tree: &Tree) -> Result<()> {
    let write = || {
        match std::fs::remove_dir_all(dir) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        tree.write(dir)
    };
    write().map_err(|e| wrote(dir, &e))
}

pub(super) fn flatpak(making: &mut Making<'_>, app: &Tree) -> Result<()> {
    let m = making.meta;
    check_id(m, "flatpak")?;
    let (id, arch) = (&m.app_id, super::linux::arch(&making.arch));
    let mut tree = Tree::default();
    tree.graft("files", app);
    // Only files that begin with the id leave the sandbox, the icon included.
    let entry = desktop_entry(m, &m.slug(), id, &m.summary());
    tree.data(&format!("{id}.desktop"), entry);
    tree.data(&format!("{id}.metainfo.xml"), metainfo(m));
    if let Some(types) = mime_types(m) {
        tree.data(&format!("{id}.xml"), types);
    }
    theme(&mut tree, "icons", making.icon, id)?;

    // Flathub builds from an archive that somebody hosts.
    let name = format!(
        "{}-{}-flatpak-sources-{}.tar.gz",
        m.slug(),
        m.version.text,
        making.arch
    );
    let mut packed = Vec::new();
    let archive = making.out.join(&name);
    tree.tar_gz(&mut packed, false)
        .and_then(|()| std::fs::write(&archive, &packed))
        .map_err(|e| wrote(&archive, &e))?;
    let url = match &*making.base_url {
        "" => {
            making.note(format!("flatpak: set --update-base-url to the directory that will host {name}; the Flathub manifest names it by file name only"));
            name.clone()
        }
        base => format!("{}/{name}", base.trim_end_matches('/')),
    };
    let source = format!(
        "      - type: archive\n        url: {}\n        sha256: {}\n        only-arches:\n          - {arch}\n",
        quoted(&url),
        krate_native_embed::sha256(&packed)
    );
    let flathub = making.out.join(format!("{id}.flathub.yml"));
    std::fs::write(&flathub, flatpak_manifest(m, &source)).map_err(|e| wrote(&flathub, &e))?;

    let dir = making.out.join(format!("flatpak-{}", making.arch));
    let local = format!("{id}.yml");
    tree.data(
        &local,
        flatpak_manifest(m, "      - type: dir\n        path: .\n"),
    );
    project(&dir, &tree)?;
    let local = dir.join(local);
    for (path, format, detail) in [
        (&local, "flatpak-manifest", "flatpak-builder manifest"),
        (
            &archive,
            "flatpak-sources",
            "source archive for the Flathub manifest",
        ),
        (&flathub, "flathub-manifest", "for a Flathub pull request"),
    ] {
        making.made(Artifact::new(path, format).detail(detail));
    }
    validate(making, &dir.join(format!("{id}.metainfo.xml")))?;

    let (runtime, version, sdk) = runtime(m);
    let install = format!("flatpak install flathub {runtime}//{version} {sdk}//{version}");
    let tools = (making.tool("flatpak-builder"), making.tool("flatpak"));
    let (Some(mut builder), Some(mut bundler)) = tools else {
        making.note(format!("no .flatpak bundle: flatpak-builder and flatpak have to be installed (apt install flatpak-builder; then {install}); the manifest is in {}", dir.display()));
        return Ok(());
    };
    let repo = dir.join("repo");
    builder.current_dir(&dir);
    builder.args(["--force-clean", "--disable-rofiles-fuse"]);
    builder.arg(format!("--arch={arch}"));
    builder.arg(format!("--repo={}", repo.display()));
    if std::env::var_os("KRATE_FLATPAK_INSTALL_DEPS").is_some_and(|v| v == "1") {
        builder.args(["--user", "--install-deps-from=flathub"]);
    }
    builder.arg(dir.join("build")).arg(&local);
    making.run(&mut builder).map_err(|said| {
        let hint = format!(
            "install the runtime and SDK first: {install} (or set KRATE_FLATPAK_INSTALL_DEPS=1)"
        );
        let message = format!("flatpak-builder failed:\n{}", tail(&said, 20));
        problem(SANDBOX, &local.to_string_lossy(), message, hint)
    })?;
    let bundle = making.named(".flatpak");
    bundler.current_dir(&dir).arg("build-bundle");
    bundler
        .arg(format!("--arch={arch}"))
        .arg(&repo)
        .arg(&bundle)
        .arg(id);
    making.run(&mut bundler).map_err(|said| {
        let message = format!("flatpak build-bundle failed:\n{}", tail(&said, 20));
        problem(SANDBOX, &bundle.to_string_lossy(), message, "")
    })?;
    making.made(Artifact::new(&bundle, "flatpak"));
    Ok(())
}

/// Lower-case letters, digits and single dashes, 2 to 40 of them.
fn snap_name(m: &Meta) -> String {
    let slug = m.slug();
    let letter = slug.starts_with(|c: char| c.is_ascii_lowercase());
    let mut name = if letter { slug } else { format!("app-{slug}") };
    name.truncate(40);
    let name = name.trim_end_matches('-');
    if name.len() < 2 {
        format!("{name}-app")
    } else {
        name.into()
    }
}

fn snapcraft(m: &Meta, arch: &str) -> String {
    let (name, slug, snap) = (snap_name(m), m.slug(), &m.native.bundle.linux.snap);
    let or = |text: &str, other: &str| if text.is_empty() { other } else { text }.to_owned();
    let description = m.description();
    let description = description.lines().map(|l| format!("  {}\n", l.trim_end()));
    let homepage = match &*m.native.bundle.linux.homepage {
        "" => String::new(),
        url => format!("website: {}\n", quoted(url)),
    };
    let license = match m.license() {
        "LicenseRef-proprietary" => "Proprietary",
        license => license,
    };
    let staged: Vec<&str> = if m.app.renderer == "native" {
        libraries::RENDERER.iter().map(|l| l.deb).collect()
    } else {
        vec!["libwebkit2gtk-4.1-0"]
    };
    let staged: String = staged.iter().map(|p| format!("      - {p}\n")).collect();
    let plugs = plugs(m).into_iter().map(|p| format!("      - {p}\n"));
    format!(
        r#"# Generated by krate native package. Edit krate.config.ts, not this file.
name: {name}
title: {title}
version: {version}
summary: {summary}
description: |
{description}license: {license}
{homepage}base: core24
grade: {grade}
confinement: {confinement}
icon: snap/gui/icon.png
platforms:
  {arch}:
    build-on: [{arch}]
    build-for: [{arch}]
apps:
  {name}:
    command: usr/lib/{slug}/{slug}
    extensions: [gnome]
    desktop: usr/share/applications/{id}.desktop
    environment:
      GTK_USE_PORTAL: "1"
    plugs:
{plugs}parts:
  app:
    plugin: dump
    source: files
    stage-packages:
{staged}"#,
        title = quoted(&one_line(&m.product)),
        version = quoted(&m.version.text),
        // The store takes 79 characters.
        summary = quoted(&m.summary().chars().take(79).collect::<String>()),
        description = description.collect::<String>(),
        license = quoted(license),
        grade = or(&snap.grade, "stable"),
        confinement = or(&snap.confinement, "strict"),
        id = m.app_id,
        plugs = plugs.collect::<String>(),
    )
}

pub(super) fn snap(making: &mut Making<'_>, app: &Tree) -> Result<()> {
    let m = making.meta;
    check_id(m, "snap")?;
    let (id, name) = (&m.app_id, snap_name(m));
    let mut tree = Tree::default();
    tree.graft(&format!("files/usr/lib/{}", m.slug()), app);
    let entry = desktop_entry(m, &name, "${SNAP}/meta/gui/icon.png", &m.summary());
    tree.data(&format!("files/usr/share/applications/{id}.desktop"), entry);
    if let Some(types) = mime_types(m) {
        tree.data(&format!("files/usr/share/mime/packages/{id}.xml"), types);
    }
    let png = making.icon.png(512);
    let png = png.map_err(|e| problem("KR7223", "native.icons", e, ""))?;
    tree.data("snap/gui/icon.png", png);
    tree.data("snap/snapcraft.yaml", snapcraft(m, &making.arch));
    let dir = making.out.join(format!("snap-{}", making.arch));
    project(&dir, &tree)?;
    let yaml = dir.join("snap").join("snapcraft.yaml");
    making.made(Artifact::new(&yaml, "snapcraft-yaml").detail("snapcraft project"));

    let Some(mut tool) = making.tool("snapcraft") else {
        making.note(format!("no .snap: snapcraft was not found in PATH (sudo snap install snapcraft --classic); build it with `snapcraft pack` in {}", dir.display()));
        return Ok(());
    };
    // It writes nothing outside of the project.
    let to = making.named(".snap");
    let file = to.file_name().unwrap_or_default().to_owned();
    tool.current_dir(&dir).args(["pack", "--output"]).arg(&file);
    if std::env::var_os("KRATE_SNAP_DESTRUCTIVE").is_some_and(|v| v == "1") {
        tool.arg("--destructive-mode");
    }
    let at = yaml.to_string_lossy().into_owned();
    making.run(&mut tool).map_err(|said| {
        let message = format!("snapcraft failed:\n{}", tail(&said, 20));
        let hint = "snapcraft builds in LXD by default: run `lxd init --auto` first, or set KRATE_SNAP_DESTRUCTIVE=1 on an Ubuntu 24.04 machine";
        problem(SANDBOX, &at, message, hint)
    })?;
    std::fs::rename(dir.join(&file), &to).map_err(|e| wrote(&to, &e))?;
    making.made(Artifact::new(&to, "snap"));
    Ok(())
}
