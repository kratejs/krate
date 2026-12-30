//! Framework migrations into a Krate project (Go's internal/migrate).
//!
//! The Next.js migrator is conservative: it copies route files into Krate's
//! src/pages and src/api trees, strips imports Krate provides as globals,
//! and reports every pattern it cannot safely rewrite. It never deletes the
//! original Next.js tree: --apply moves it into the backup directory after
//! every write succeeded, and `krate migrate rollback` moves it back.

mod ast;
mod buildtools;
pub use buildtools::normalize_contentlayer_index;
mod compat;
mod configmerge;
mod document;
mod env;
mod fontmetrics;
mod fonts;
mod fonts_google;
mod fonts_local;
mod gojson;
mod json_imports;
mod jsscan;
mod libmigrate;
mod loaders;
mod localmodules;
mod locks;
mod metadata;
mod middleware;
mod nextauth;
mod nextauth_decl;
mod nextconfig;
mod nextconfig_code;
mod nextglobals;
mod nextra;
mod nextroutes;
mod nextscript;
mod ops;
pub use locks::with_lockfile_backup;
mod packagedeps;
mod page_alias;
mod pages;
mod preflight;
mod prerequisites;
pub use prerequisites::Prerequisite;
mod registry;
mod relocated;
mod rename;
mod server_jsx;
mod shell;
mod staticroute;
mod stranded;
mod tsconfig;
mod types;
pub(crate) mod util;
pub mod verify;
mod vue;
pub use vue::{VueInventory, vue_inventory};

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};

pub use metadata::page_metadata_tags;
pub use nextroutes::next_router_helper_source;
pub use ops::{
    BackupInfo, EnrichedManualItem, clean_backups, detect_package_manager, enrich_manual_items,
    format_plan_diff, latest_backup, list_backups, read_backup_routes,
};
pub use preflight::{ManualGroup, PreflightSummary, compute_preflight, format_preflight};
pub use types::{
    ApplyOptions, ApplyResult, FileKind, ManualItem, PlannedFile, Report, Route, ScanOptions,
    Severity, go_json_indent,
};

pub(crate) use localmodules::is_module_source;

use localmodules::{LocalGraph, prune_unchanged_modules};
use nextconfig::{NextConfigData, read_next_config, uses_tailwind_postcss};
use nextroutes::{has_use_client_directive, rewrite_api_server_source};
use packagedeps::{
    KrateSpecs, NodeDeploy, WalkStep, finish_package, package_plan, plan_preact_dependency,
};
use util::{file_exists, first_existing, fp, is_dir, join, re};

const NEXT_FRAMEWORK: &str = "nextjs";

/// Detects a Next.js project and returns a copy plan without writing.
pub fn scan_next(root: &str) -> Result<Report, String> {
    scan_next_with_options(root, &ScanOptions::default())
}

fn package_manifest(root: &str) -> Option<krate_config::json::Json> {
    gojson::decode_any(&std::fs::read(join(root, "package.json")).ok()?)
}

fn has_next_dependency(root: &str) -> bool {
    package_manifest(root).is_some_and(|pkg| {
        packagedeps::has_dependency(&pkg, "next")
            || ["peerDependencies", "optionalDependencies"]
                .iter()
                .any(|section| pkg.get(section).and_then(|deps| deps.get("next")).is_some())
    })
}

/// Whether root looks like a Next.js app the way the scan decides it.
pub fn is_next_project(root: &str) -> bool {
    if !first_existing(
        root,
        &[
            "next.config.ts",
            "next.config.mjs",
            "next.config.js",
            "next.config.cjs",
        ],
    )
    .is_empty()
    {
        return true;
    }
    has_next_dependency(root)
}

/// The Next.js migration plan for root.
pub fn scan_next_with_options(root: &str, opts: &ScanOptions) -> Result<Report, String> {
    let abs = fp::abs(root);
    let meta = std::fs::metadata(&abs)
        .map_err(|e| format!("project root: {}", go_io_error("stat", &abs, &e)))?;
    if !meta.is_dir() {
        return Err(format!("project root {abs} is not a directory"));
    }
    let mut app_dir = join(&abs, "app");
    let mut app_prefix = "app".to_string();
    if !is_dir(&app_dir) {
        app_dir = fp::join(&[&abs, "src", "app"]);
        app_prefix = "src/app".into();
    }
    let has_app = is_dir(&app_dir);
    let next_config = first_existing(
        &abs,
        &[
            "next.config.ts",
            "next.config.mjs",
            "next.config.js",
            "next.config.cjs",
        ],
    );
    let package_has_next = has_next_dependency(&abs);
    let root_pages = join(&abs, "pages");
    let root_has_pages = is_dir(&root_pages);
    if !has_app && !root_has_pages && next_config.is_empty() && !package_has_next {
        return Err(format!(
            "not a Next.js project: expected app/, pages/, next.config.*, or a next dependency under {abs}"
        ));
    }
    let mut pages_dir = root_pages;
    let mut pages_prefix = "pages".to_string();
    let mut has_pages = root_has_pages;
    if !has_pages {
        let src_pages = fp::join(&[&abs, "src", "pages"]);
        if is_dir(&src_pages) && (app_prefix == "src/app" || (!has_app && package_has_next)) {
            pages_dir = src_pages;
            pages_prefix = "src/pages".into();
            has_pages = true;
        }
    }

    let mut rep = Report {
        root: abs.clone(),
        framework: NEXT_FRAMEWORK.into(),
        offline: opts.offline,
        ..Default::default()
    };
    let mut next_cfg = NextConfigData {
        tailwind: uses_tailwind_postcss(&abs),
        ..Default::default()
    };
    let mut next_config_static = false;
    if !next_config.is_empty() {
        let base = fp::base(&next_config);
        rep.detected.push(base.clone());
        let (data, notes, ok) = read_next_config(&next_config);
        for w in &notes.warnings {
            rep.warn(format!("{base}: {w}"));
        }
        for i in &notes.info {
            rep.note(format!("{base}: {i}"));
        }
        if ok {
            let tailwind = next_cfg.tailwind;
            next_cfg = data;
            next_cfg.tailwind = tailwind;
            next_config_static = true;
            rep.warn("translated static next.config redirects/rewrites/headers/basePath/images; every key or rule left out is listed separately");
            rep.manual.extend(notes.manual);
            if !notes.skipped.is_empty() {
                rep.manual(
                    &base,
                    format!(
                        "next.config keys were not translated: {}; the other static keys were",
                        notes.skipped.join(", ")
                    ),
                    "write the skipped keys into krate.config.ts by hand",
                );
            }
        } else {
            rep.manual(
                &base,
                "Next.js configuration could not be proven static and was not translated",
                "move redirects/rewrites/headers/images/env into krate.config.ts; trailingSlash (written as \"never\"), basePath and compress were not read either, so set them there if the app uses them",
            );
        }
    }
    let specs = KrateSpecs::new(&abs, &opts.krate_version, &opts.krate_root);
    if !opts.no_update_package {
        let node = NodeDeploy {
            on: next_cfg.deploy_target == "node",
            rel: next_cfg.tracing_rel.clone(),
        };
        match package_plan(&abs, &specs, &node, &mut rep) {
            Some(pkg) => rep.files.push(pkg),
            None => rep.warn("package.json could not be read or parsed; not updated"),
        }
    } else {
        if std::fs::read_to_string(join(&abs, "package.json")).is_ok_and(|p| p.contains("\"next\""))
        {
            rep.manual(
                "package.json",
                "Next.js dependencies and scripts are still present",
                "re-run without --no-update-package, or install @krate/core and change dev/build/serve scripts manually",
            );
        }
        plan_preact_dependency(&abs, &mut rep);
    }
    rep.specs = Some(specs);
    if has_app {
        rep.detected.push(format!("{app_prefix}/"));
        scan_next_app(
            &abs,
            &app_dir,
            &app_prefix,
            next_cfg.output == "static",
            &mut rep,
        );
    }
    if has_pages {
        rep.detected.push(format!("{pages_prefix}/"));
        scan_next_pages(&abs, &pages_dir, &pages_prefix, &mut rep);
    }
    if has_pages {
        nextra::adapt(&mut rep, &pages_prefix);
    }
    middleware::plan_middleware(&abs, &mut rep);
    middleware::inject_middleware_redirects(&abs, &mut rep, &next_cfg.middleware_redirects);
    plan_instrumentation(&abs, &mut rep);
    page_alias::adjust(&mut rep);
    link_relative_imports(&mut rep);
    json_imports::adjust(&mut rep);
    if has_app {
        server_jsx::adjust(&mut rep);
    }
    registry::adjust(&mut rep);
    relocated::adjust(&mut rep);
    if has_pages && !has_app {
        pages::mark_pages_router_client_modules(&mut rep);
    }
    fonts::migrate_next_fonts(&mut rep, &abs);
    nextroutes::rewrite_next_module_imports(&mut rep);
    nextroutes::migrate_next_router(&mut rep);
    // Split client entries after rewriting next/navigation.
    if has_app {
        pages::wrap_package_hook_pages(&mut rep, true);
    }
    buildtools::flag_next_intl(&abs, &mut rep);
    buildtools::flag_tailwind_plugins(&abs, &mut rep);
    buildtools::flag_tailwind_v3(&abs, &mut rep);
    buildtools::flag_contentlayer(&abs, &mut rep);
    if !opts.skip_libs {
        libmigrate::migrate_react_konva(&mut rep, &abs);
        libmigrate::migrate_framer_motion(&mut rep, &abs);
        libmigrate::migrate_lenis(&mut rep, &abs);
        libmigrate::migrate_react_three(&mut rep, &abs);
    }
    nextauth::migrate_next_auth(&mut rep, &abs);
    warn_client_boundary_runtime(&mut rep);
    let mut env_dirs = Vec::new();
    if !next_cfg.env_dir.is_empty() {
        env_dirs.push(join(&abs, &next_cfg.env_dir));
    }
    let public_env = env::read_public_env(&abs, &env_dirs);
    if env::rewrite_public_env(&mut rep, &public_env, &next_cfg.env) {
        next_cfg.env_prefix = vec!["KRATE_PUBLIC_".into(), "NEXT_PUBLIC_".into()];
    }
    metadata::rewrite_metadata_types(&mut rep);
    metadata::image_response_styles(&mut rep);
    rewrite_test_imports(&mut rep);
    flag_inline_use_server(&mut rep);
    flag_svg_component_imports(&mut rep);
    if has_app || has_pages {
        plan_default_not_found(&abs, &mut rep);
        note_default_title(&mut rep);
    }
    warn_unmigrated_sources(&abs, &mut rep);
    if opts.check_prerequisites {
        prerequisites::environment(&mut rep, &next_cfg.env_dir);
    }
    prune_unchanged_modules(&mut rep);
    add_api_rewrites(&mut next_cfg, &rep);
    let head_links = rep.head_links.clone();
    next_cfg.head.extend(head_links);
    if !rep.middleware_node.is_empty() {
        next_cfg.middleware_runtime = "node".into();
        let why = rep.middleware_node.join(", ");
        rep.warn(format!("the middleware {why}, which the embedded runtime cannot run: set ssr.middlewareRuntime to \"node\""));
    }
    let mut trees = Vec::new();
    if has_app {
        trees.push(app_prefix.clone());
    }
    if has_pages {
        trees.push(pages_prefix.clone());
    }
    for f in &rep.files {
        if f.kind == FileKind::Middleware && !f.source.is_empty() && f.source != f.target {
            trees.push(f.source.clone());
        }
    }
    plan_move_aside(&abs, &trees, &mut rep);
    prerequisites::inspect(&mut rep, opts.check_prerequisites);
    stranded::rewrite_stranded_imports(&abs, &mut rep);
    finish_package(&mut rep, &abs, opts.clean_next_plugins);

    let has_krate_config = [
        "krate.config.ts",
        "krate.config.js",
        "krate.config.mjs",
        "krate.config.json",
    ]
    .iter()
    .any(|n| file_exists(join(&abs, n)));
    let mut entry = String::new();
    for f in &rep.files {
        if f.kind == FileKind::Page && f.target == "src/pages/index.tsx" {
            entry = f.target.clone();
        }
    }
    let mut evaluated = None;
    if !nextconfig_code::code_pieces(&next_cfg).is_empty() {
        let render = |cfg: &NextConfigData| -> Result<Vec<u8>, String> {
            if !has_krate_config {
                return Ok(nextconfig::config_json(&entry, cfg));
            }
            Ok(configmerge::merge_krate_config(&abs, cfg)
                .map(|(f, _)| f.content)
                .unwrap_or_default())
        };
        let env = nextconfig_code::config_verify_env(&abs, &next_cfg.env_dir);
        let (items, ev) = nextconfig_code::verify_carried(&abs, &mut next_cfg, &env, &render);
        rep.manual.extend(items);
        evaluated = ev;
    }
    if next_config_static && !next_cfg.headers.is_empty() {
        let sets: Vec<BTreeMap<String, String>> = match &evaluated {
            Some(cfg) => nextconfig_code::evaluated_header_sets(cfg),
            None => next_cfg
                .headers
                .iter()
                .filter(|r| r.code.is_none())
                .map(|r| r.headers.clone())
                .collect(),
        };
        if nextconfig_code::missing_hsts(&sets) {
            rep.note(nextconfig_code::HSTS_INFO);
        }
    }
    if !has_krate_config {
        rep.files.push(
            PlannedFile::new(FileKind::Config, "", "krate.config.ts")
                .with_content(nextconfig::config_json(&entry, &next_cfg)),
        );
    } else if next_config_static
        || !next_cfg.env_prefix.is_empty()
        || !next_cfg.site.is_empty()
        || !next_cfg.rewrites.is_empty()
        || !next_cfg.head.is_empty()
        || !next_cfg.middleware_runtime.is_empty()
    {
        match configmerge::merge_krate_config(&abs, &next_cfg) {
            Err(e) => rep.manual(
                "krate.config.ts",
                format!("translated Next.js config/metadata could not be merged into the existing Krate config: {e}"),
                "merge the generated values manually or move the existing config aside and re-run",
            ),
            Ok((merged, notes)) => {
                for note in notes {
                    rep.warn(format!("krate.config: {note}"));
                }
                if !merged.target.is_empty() {
                    let t = merged.target.clone();
                    rep.files.push(merged);
                    rep.warn(format!("merged missing Next.js values into {t}; existing config keys were kept"));
                }
            }
        }
    }

    match tsconfig::tsconfig_plan(&abs, &rep) {
        Ok(ts) => {
            rep.files.push(ts);
            rep.warn("merged/generated tsconfig.json for Krate JSX and route types");
            if let Some(bridge) = tsconfig::react_types_bridge_plan(&abs) {
                rep.files.push(bridge);
            }
        }
        Err(note) if !note.is_empty() => {
            rep.manual(
                "tsconfig.json",
                note,
                "set jsxImportSource to @krate/runtime and include .krate/types",
            );
        }
        Err(_) => {}
    }
    dedupe_targets(&mut rep);
    pages::aggregate_segment_config(&mut rep);
    for f in rep.files.iter_mut() {
        if f.kind.is(&[FileKind::Package, FileKind::Stub]) {
            continue;
        }
        if file_exists(join(&abs, &f.target)) {
            f.conflict = true;
            f.overwrites = true;
        }
    }
    rep.files.sort_by(|a, b| a.target.cmp(&b.target));
    rep.routes = route_inventory(&rep);
    for m in rep.manual.iter_mut() {
        m.severity = preflight::effective_severity(m.severity);
    }
    rep.manual.sort_by(|a, b| {
        a.source
            .cmp(&b.source)
            .then_with(|| a.reason.cmp(&b.reason))
    });
    rep.preflight = Some(compute_preflight(&rep));
    Ok(rep)
}

/// Go's *PathError text for an io error.
pub(crate) fn go_io_error(op: &str, path: &str, e: &std::io::Error) -> String {
    let msg = match e.kind() {
        std::io::ErrorKind::NotFound => "no such file or directory".to_string(),
        std::io::ErrorKind::PermissionDenied => "permission denied".to_string(),
        _ => {
            let s = e.to_string();
            s.split(" (os error").next().unwrap_or(&s).to_lowercase()
        }
    };
    format!("{op} {path}: {msg}")
}

/// The App Router files that apply to a directory's subtree.
fn is_scoped_base(base: &str) -> bool {
    matches!(
        base,
        "layout" | "template" | "loading" | "error" | "not-found" | "forbidden" | "unauthorized"
    )
}

fn base_and_ext(rel: &str) -> (String, String) {
    let name = fp::base(rel);
    let ext = fp::ext(&name).to_string();
    (
        name[..name.len() - ext.len()].to_string(),
        ext.to_ascii_lowercase(),
    )
}

/// The filesystem routes of directories holding scoped files.
fn scoped_app_dirs(app_dir: &str) -> HashSet<String> {
    let mut out = HashSet::new();
    packagedeps::walk(app_dir, &mut |rel, name, is_dir| {
        if is_dir {
            return if skip_dir(name) {
                WalkStep::Skip
            } else {
                WalkStep::Continue
            };
        }
        let (base, ext) = base_and_ext(rel);
        if !is_source_ext(&ext) || !is_scoped_base(&base) || is_private_app_path(rel) {
            return WalkStep::Continue;
        }
        let (_, fs_route) = app_route(&fp::dir(rel));
        out.insert(fs_route);
        WalkStep::Continue
    });
    out
}

fn scan_next_app(root: &str, app_dir: &str, prefix: &str, static_export: bool, rep: &mut Report) {
    let scoped = scoped_app_dirs(app_dir);
    let mut rels = Vec::new();
    packagedeps::walk(app_dir, &mut |rel, name, is_dir| {
        if is_dir {
            return if skip_dir(name) {
                WalkStep::Skip
            } else {
                WalkStep::Continue
            };
        }
        rels.push(rel.to_string());
        WalkStep::Continue
    });
    let migrated_prefix = prefix.strip_prefix("src/").unwrap_or(prefix);
    for rel in rels {
        let (base, ext) = base_and_ext(&rel);
        if is_private_app_path(&rel) {
            if is_asset_ext(&ext) {
                let target = format!("src/migrated/{migrated_prefix}/{rel}");
                let f = planned(
                    root,
                    &format!("{prefix}/{rel}"),
                    &target,
                    FileKind::Asset,
                    rep,
                );
                rep.files.push(f);
            }
            continue;
        }
        if middleware::plan_static_icon(root, prefix, &rel, rep)
            || plan_static_metadata(root, prefix, &rel, rep)
        {
            continue;
        }
        if !is_source_ext(&ext) && !is_asset_ext(&ext) {
            continue;
        }
        let dir = fp::dir(&rel);
        let (mut route, fs_route) = app_route(&dir);
        let source = format!("{prefix}/{rel}");
        if route.is_empty() {
            route = ".".into();
        }
        let is_root = fs_route == "." || fs_route.is_empty();
        match base.as_str() {
            "page" => {
                let mut target = route_file("src/pages", &fs_route, &ext);
                if is_slot_route(&fs_route)
                    || (scoped.contains(&fs_route) && !is_root)
                    || reserved_route_segment(&fs_route)
                {
                    target = format!("src/pages/{fs_route}/index{ext}");
                }
                let f = planned(root, &source, &target, FileKind::Page, rep);
                rep.files.push(f);
            }
            "layout" => {
                middleware::plan_layout(
                    root,
                    &source,
                    &layout_file("src/pages", &fs_route, &ext),
                    &ext,
                    prefix,
                    rep,
                );
            }
            "route" => {
                let mut api_path = route.strip_prefix("api/").unwrap_or(&route).to_string();
                let raw = std::fs::read_to_string(join(app_dir, &rel)).unwrap_or_default();
                let rh = staticroute::classify_next_route_handler(&raw);
                let is_static = rh.has_get
                    && !rh.has_non_get
                    && !rh.force_dynamic
                    && (static_export || rh.force_static);
                if is_static {
                    if api_path == route {
                        if is_root || route == "." {
                            rep.manual(&source, "route handler at the app root cannot become a static route at /", "a static file at / would shadow the home page; move it to a named path or into src/api");
                            continue;
                        }
                        let target = segment_file("src/pages", &fs_route, "route", &ext);
                        let mut pf = planned(root, &source, &target, FileKind::StaticRoute, rep);
                        let mut note = format!(
                            "migrated as a build-time static route at /{route} (no /api rewrite)"
                        );
                        if rh.has_gsp {
                            note.push_str(" with generateStaticParams");
                        }
                        pf.rewrites.push(note);
                        rep.files.push(pf);
                        rep.note(format!("{source}: migrated GET route handler as a build-time static route ({target}) at /{route}"));
                        continue;
                    }
                    if api_path == "." || api_path.is_empty() {
                        api_path = "index".into();
                    }
                    let target = route_file("src/api", &api_path, &ext);
                    let mut pf = planned(root, &source, &target, FileKind::StaticRoute, rep);
                    pf.rewrites.push(format!(
                        "build-time static GET API route at /api/{api_path}"
                    ));
                    rep.files.push(pf);
                    rep.note(format!("{source}: migrated GET API route handler ({target}) for build-time static generation at /api/{api_path}"));
                    continue;
                }
                if static_export && (rh.has_non_get || rh.force_dynamic || !rh.has_get) {
                    let reason = if rh.force_dynamic {
                        "route handler exports dynamic = \"force-dynamic\" under output: 'export'"
                    } else if rh.has_non_get {
                        "route handler exports non-GET HTTP methods under output: 'export'"
                    } else {
                        "route handler is not a static GET-only handler under output: 'export'"
                    };
                    rep.manual(&source, reason, "output: \"static\" cannot run request-time API handlers; remove output: \"static\" or convert to a static GET handler");
                }
                if api_path == route {
                    match middleware::route_rewrite(&route, &api_path) {
                        Some(rw) => {
                            rep.warn(format!("{source}: route handler moved to /api/{route}; a rewrite from {} keeps the public URL working", rw.source));
                            rep.api_rewrites.push(rw);
                        }
                        None => rep.manual(&source, "route handler at the app root becomes /api", "a rewrite for / would shadow the home page; point clients at /api or add the rewrite by hand"),
                    }
                }
                if api_path == "." || api_path.is_empty() {
                    api_path = "index".into();
                }
                let f = planned(
                    root,
                    &source,
                    &route_file("src/api", &api_path, &ext),
                    FileKind::Api,
                    rep,
                );
                rep.files.push(f);
            }
            "loading" => {
                let f = planned(
                    root,
                    &source,
                    &loading_file("src/pages", &fs_route, &ext),
                    FileKind::Loading,
                    rep,
                );
                rep.files.push(f);
            }
            "not-found" => {
                if is_slot_route(&fs_route) {
                    rep.manual(
                        &source,
                        "not-found.tsx inside a parallel-route slot has no equivalent",
                        "move the not-found UI to the slot's parent directory",
                    );
                    continue;
                }
                let f = planned(
                    root,
                    &source,
                    &segment_file("src/pages", &fs_route, "404", &ext),
                    FileKind::NotFound,
                    rep,
                );
                rep.files.push(f);
            }
            "forbidden" | "unauthorized" => {
                if is_slot_route(&fs_route) {
                    rep.manual(
                        &source,
                        format!("{base}.tsx inside a parallel-route slot has no equivalent"),
                        "move the page to the slot's parent directory",
                    );
                    continue;
                }
                let (kind, status) = if base == "unauthorized" {
                    (FileKind::Unauthorized, "401")
                } else {
                    (FileKind::Forbidden, "403")
                };
                let f = planned(
                    root,
                    &source,
                    &segment_file("src/pages", &fs_route, status, &ext),
                    kind,
                    rep,
                );
                rep.files.push(f);
            }
            "error" => {
                if is_slot_route(&fs_route) {
                    rep.manual(
                        &source,
                        "error.tsx inside a parallel-route slot has no equivalent",
                        "move the error UI to the slot's parent directory",
                    );
                    continue;
                }
                let f = planned(
                    root,
                    &source,
                    &segment_file("src/pages", &fs_route, "error", &ext),
                    FileKind::Error,
                    rep,
                );
                rep.files.push(f);
            }
            "global-error" => {
                if fs_route != "." {
                    rep.manual(
                        &source,
                        "global-error.tsx outside the app root has no equivalent",
                        "use error.tsx in the directory instead",
                    );
                    continue;
                }
                if next_root_has(app_dir, "error") {
                    rep.manual(&source, "global-error.tsx and the root error.tsx both map to the root error page", "merge them into src/pages/error.tsx; global-error.tsx renders its own <html> and <body>, which Krate's root layout already provides");
                    continue;
                }
                let f = planned(
                    root,
                    &source,
                    &segment_file("src/pages", &fs_route, "error", &ext),
                    FileKind::Error,
                    rep,
                );
                rep.files.push(f);
                rep.warn(format!("{source}: global-error.tsx became the root error page (src/pages/error.tsx). Krate renders it inside the root layout, so remove the <html> and <body> elements it renders"));
            }
            "template" => {
                let target = if fs_route != "." {
                    format!("src/pages/{fs_route}/_template{ext}")
                } else {
                    format!("src/pages/_template{ext}")
                };
                let f = planned(root, &source, &target, FileKind::Layout, rep);
                rep.files.push(f);
            }
            "default" => {
                if is_slot_route(&fs_route) {
                    let f = planned(
                        root,
                        &source,
                        &format!("src/pages/{fs_route}/default{ext}"),
                        FileKind::Page,
                        rep,
                    );
                    rep.files.push(f);
                } else {
                    rep.manual(
                        &source,
                        "Next.js default.tsx outside a parallel-route slot has no equivalent",
                        "render the fallback from the layout or page",
                    );
                }
            }
            _ => {
                if is_next_metadata_route(&base) {
                    plan_metadata_route(root, &source, &base, &ext, &fs_route, rep);
                    continue;
                }
                if is_asset_ext(&ext) {
                    let target = format!("src/migrated/{migrated_prefix}/{rel}");
                    let f = planned(root, &source, &target, FileKind::Asset, rep);
                    rep.files.push(f);
                }
            }
        }
    }
}

fn scan_next_pages(root: &str, pages_dir: &str, prefix: &str, rep: &mut Report) {
    let mut documents = Vec::new();
    let mut rels = Vec::new();
    packagedeps::walk(pages_dir, &mut |rel, name, is_dir| {
        if is_dir {
            return if skip_dir(name) {
                WalkStep::Skip
            } else {
                WalkStep::Continue
            };
        }
        rels.push(rel.to_string());
        WalkStep::Continue
    });
    for rel in rels {
        let (base, ext) = base_and_ext(&rel);
        if !is_source_ext(&ext) {
            continue;
        }
        let source = format!("{prefix}/{rel}");
        if let Some(api) = rel.strip_prefix("api/") {
            let f = planned(root, &source, &format!("src/api/{api}"), FileKind::Api, rep);
            rep.files.push(f);
            continue;
        }
        match base.as_str() {
            "_app" => {
                let layout_target = format!("src/pages/_layout{ext}");
                if file_exists(join(root, &layout_target)) {
                    rep.manual(&source, "Pages Router _app was not migrated: an existing _layout.tsx must be merged with it by hand", "wrap the page tree with the _app providers in src/pages/_layout");
                    continue;
                }
                if rep.files.iter().any(|f| f.target == layout_target) {
                    continue;
                }
                let mut f = planned(root, &source, &layout_target, FileKind::Layout, rep);
                match pages::pages_app_to_layout(&f.text(), matches!(ext.as_str(), ".ts" | ".tsx"))
                {
                    Err(reason) => {
                        let asset_target = format!("src/migrated/pages/{rel}");
                        f.kind = FileKind::Asset;
                        f.target = asset_target.clone();
                        rep.files.push(f);
                        rep.manual(
                            &source,
                            format!("Pages Router _app was copied to {asset_target} but not turned into a layout: {reason}"),
                            format!("write src/pages/_layout{ext} by hand: render the _app providers around {{children}}"),
                        );
                    }
                    Ok((body, notes)) => {
                        f.set_text(body);
                        f.rewrites.push("turned the Pages Router _app into the root layout: <Component {...pageProps} /> became {children}".into());
                        rep.files.push(f);
                        for n in notes {
                            rep.manual(&source, n, "a Krate layout receives only children; read per-page data in the page");
                        }
                    }
                }
            }
            "_document" => documents.push(source),
            "_error" | "_middleware" => rep.manual(
                &source,
                "special Pages Router file is not migrated",
                "use a Krate error boundary or middleware",
            ),
            _ => {
                let f = planned(
                    root,
                    &source,
                    &format!("src/pages/{rel}"),
                    FileKind::Page,
                    rep,
                );
                rep.files.push(f);
            }
        }
    }
    if let [source] = documents.as_slice()
        && document::plan(root, prefix, source, rep).is_some()
    {
        return;
    }
    for source in documents {
        rep.manual(
            &source,
            "Pages Router _document is not migrated",
            "set document metadata in site config or a layout",
        );
    }
}

/// Reads and rewrites one source file for its planned target.
pub(crate) fn planned(
    root: &str,
    source: &str,
    target: &str,
    kind: FileKind,
    rep: &mut Report,
) -> PlannedFile {
    let mut f = PlannedFile::new(kind, source, target);
    let path = join(root, source);
    let data = match std::fs::read(&path) {
        Ok(d) => d,
        Err(e) => {
            let msg = go_io_error("open", &path, &e);
            f.rewrites.push(format!("could not read source: {msg}"));
            rep.warn(format!("{source}: could not read source: {msg}"));
            return f;
        }
    };
    let raw = String::from_utf8_lossy(&data);
    let adapted = if kind == FileKind::Page
        && (source.starts_with("pages/") || source.starts_with("src/pages/"))
        && !source.ends_with(".mdx")
        && !source.ends_with(".md")
    {
        loaders::adapt(&raw, source)
    } else {
        None
    };
    let (mut body, mut rewrites, mut manual) =
        rewrite_next_source(adapted.as_deref().unwrap_or(&raw), kind);
    if adapted.is_some() {
        rewrites.push("adapted static data exports to an async Krate page".into());
    }
    if source.ends_with(".md") || source.ends_with(".mdx") {
        manual
            .retain(|m| !m.starts_with("getStaticProps ") && !m.starts_with("getServerSideProps "));
    }
    if kind.is(&[FileKind::Page, FileKind::Layout]) {
        let (b, r, m) = shell::rewrite_catch_all_params(&body, target);
        body = b;
        rewrites.extend(r);
        manual.extend(m);
    }
    if kind.is(&[FileKind::Api, FileKind::StaticRoute]) {
        let (b, r, m) = rewrite_api_server_source(&body);
        body = b;
        rewrites.extend(r);
        manual.extend(m);
    }
    f.set_text(body);
    f.rewrites.extend(rewrites);
    for m in manual {
        rep.manual(source, m, "review this file after migration");
    }
    f
}

re!(ASYNC_DEFAULT_EXPORT, r"export\s+default\s+async\b");
re!(
    SEGMENT_CONFIG_EXPORT,
    r"(?m)^export\s+const\s+(fetchCache|runtime|preferredRegion|maxDuration)\b"
);
re!(
    KEPT_MAX_DURATION,
    r"(?m)^export\s+const\s+maxDuration\s*=\s*\d+\s*(?:as\s+const\s*)?;?[ \t]*\r?$"
);
re!(
    KEPT_RUNTIME,
    r#"(?m)^export\s+const\s+runtime\s*=\s*(?:"(?:nodejs|edge|experimental-edge)"|'(?:nodejs|edge|experimental-edge)')\s*(?:as\s+const\s*)?;?[ \t]*\r?$"#
);
re!(
    USE_CACHE_DIRECTIVE,
    r#"(?m)^\s*["']use cache(?::[a-z-]+)?["']"#
);

/// Unsupported patterns as human-readable notes.
fn apply_manual(src: &str, kind: FileKind) -> Vec<String> {
    let mut out = Vec::new();
    let checks: [(&str, &str); 6] = [
        (
            "export function generateViewport",
            "generateViewport is not supported; export a static `viewport` object or set the viewport meta in <Head>",
        ),
        (
            "export async function generateViewport",
            "generateViewport is not supported; export a static `viewport` object or set the viewport meta in <Head>",
        ),
        (
            "getStaticProps",
            "getStaticProps is not supported; use build-time data or createResource",
        ),
        (
            "getServerSideProps",
            "getServerSideProps is not supported; use a server render mode or createResource",
        ),
        (
            "from 'next/legacy/image'",
            "next/legacy/image needs a manual Image migration",
        ),
        (
            "from \"next/legacy/image\"",
            "next/legacy/image needs a manual Image migration",
        ),
    ];
    for (needle, reason) in checks {
        if src.contains(needle)
            && (!matches!(needle, "getStaticProps" | "getServerSideProps")
                || ast::locate_reason_in_source(src, "entry.tsx", reason).is_some())
        {
            out.push(reason.to_string());
        }
    }
    if !kind.is(&[FileKind::Api, FileKind::StaticRoute, FileKind::Module])
        && (src.contains("from 'next/server'") || src.contains("from \"next/server\""))
    {
        out.push("next/server request/response helpers need a Request/Response migration".into());
    }
    for m in SEGMENT_CONFIG_EXPORT.captures_iter(src) {
        let name = &m[1];
        if name == "maxDuration" && kind == FileKind::Api {
            if KEPT_MAX_DURATION.is_match(src) {
                continue;
            }
            out.push("export const maxDuration must be a literal number of seconds for Krate to apply it as the route's request timeout; the default of 30s applies otherwise".into());
            continue;
        }
        if name == "runtime" && kind == FileKind::Api && KEPT_RUNTIME.is_match(src) {
            continue;
        }
        out.push(format!(
            "route segment config {name} has no Krate equivalent and was left in place"
        ));
    }
    if USE_CACHE_DIRECTIVE.is_match(src) {
        out.push(
            "\"use cache\" is not supported; use revalidate/tags on fetch or unstable_cache".into(),
        );
    }
    out
}

/// The safe source changes every migrated module gets.
pub(crate) fn rewrite_next_source(src: &str, kind: FileKind) -> (String, Vec<String>, Vec<String>) {
    let mut rewrites = Vec::new();
    let mut manual = Vec::new();
    let mut src = src.to_string();
    if kind == FileKind::Layout {
        if let Some(body) = shell::strip_document_shell(&src) {
            src = body;
            rewrites.push("removed the <html>/<body> document shell; their attributes (lang, className, ...) moved into <Head> as <html> and <body> elements".to_string());
        } else if src.contains("<html") || src.contains("<body") {
            manual.push(
                "root layout document shell could not be rewritten automatically".to_string(),
            );
        }
    }
    let (s, r, m) = nextglobals::rewrite_next_global_imports(&src);
    src = s;
    rewrites.extend(r);
    manual.extend(m);
    let (s, dropped) = pages::drop_segment_config(&src, kind);
    src = s;
    rewrites.extend(dropped);
    manual.extend(apply_manual(&src, kind));
    let (notes, layout_manual) = segment_config_notes(&src, kind);
    rewrites.extend(notes);
    manual.extend(layout_manual);
    (src, rewrites, manual)
}

re!(
    REVALIDATE_EXPORT,
    r"(?m)^export\s+const\s+revalidate\s*=\s*(false|\d+)\s*;?"
);
re!(
    DYNAMIC_EXPORT,
    r#"(?m)^export\s+const\s+dynamic\s*=\s*["'](auto|force-dynamic|force-static|error)["']"#
);
re!(
    DYNAMIC_PARAMS_EXPORT,
    r"(?m)^export\s+const\s+dynamicParams\s*=\s*(true|false)\b"
);

/// What Krate does with the segment exports it reads natively.
fn segment_config_notes(src: &str, kind: FileKind) -> (Vec<String>, Vec<String>) {
    let mut found: Vec<(String, &str)> = Vec::new();
    if let Some(m) = REVALIDATE_EXPORT.captures(src) {
        let v = &m[1];
        let text = match v {
            "false" => "export const revalidate = false is kept: the page stays static".to_string(),
            "0" => "export const revalidate = 0 is kept: the page renders per request (SSR)"
                .to_string(),
            _ => format!(
                "export const revalidate = {v} is kept: the page renders as ISR, revalidated every {v}s"
            ),
        };
        found.push((text, "revalidate"));
    }
    if let Some(m) = DYNAMIC_EXPORT.captures(src) {
        let text = match &m[1] {
            "force-dynamic" => "export const dynamic = \"force-dynamic\" is kept: the page renders per request (SSR)".to_string(),
            v @ ("force-static" | "error") => format!("export const dynamic = \"{v}\" is kept: the page is built statically"),
            _ => "export const dynamic = \"auto\" is kept: Krate picks the render mode from the page".to_string(),
        };
        found.push((text, "dynamic"));
    }
    if let Some(m) = DYNAMIC_PARAMS_EXPORT.captures(src) {
        let text = if &m[1] == "false" {
            "export const dynamicParams = false is kept: params that generateStaticParams did not list answer 404"
        } else {
            "export const dynamicParams = true is kept: params that generateStaticParams did not list render on demand"
        };
        found.push((text.to_string(), "dynamicParams"));
    }
    let (mut notes, mut manual) = (Vec::new(), Vec::new());
    for (text, name) in found {
        match kind {
            FileKind::Page => notes.push(text),
            FileKind::Layout => manual.push(format!(
                "route segment config {name} in a layout is not read by Krate"
            )),
            _ => {}
        }
    }
    (notes, manual)
}

/// An app-router directory's URL route and the directory Krate uses under
/// src/pages (groups, slots and intercepting segments kept).
pub(crate) fn app_route(dir: &str) -> (String, String) {
    if dir == "." || dir.is_empty() {
        return (".".into(), ".".into());
    }
    let (mut url, mut fs) = (Vec::new(), Vec::new());
    for p in dir.split('/') {
        if p.is_empty() || p == "." {
            continue;
        }
        if p.starts_with('@')
            || is_intercepting_segment(p)
            || (p.starts_with('(') && p.ends_with(')'))
        {
            fs.push(p);
        } else {
            url.push(p);
            fs.push(p);
        }
    }
    let fs_route = if fs.is_empty() {
        ".".to_string()
    } else {
        fs.join("/")
    };
    (url.join("/"), fs_route)
}

/// Whether a path relative to the app directory sits under a private folder.
fn is_private_app_path(rel: &str) -> bool {
    let parts: Vec<&str> = rel.split('/').collect();
    parts[..parts.len() - 1].iter().any(|p| p.starts_with('_'))
}

/// Whether a directory name starts with a Next interception marker.
pub(crate) fn is_intercepting_segment(seg: &str) -> bool {
    ["(...)", "(..)(..)", "(..)", "(.)"]
        .iter()
        .any(|m| seg.starts_with(m) && seg.len() > m.len())
}

fn is_slot_route(fs_route: &str) -> bool {
    fp::base(fs_route).starts_with('@')
}

fn reserved_route_segment(fs_route: &str) -> bool {
    if fs_route == "." || fs_route.is_empty() {
        return false;
    }
    matches!(
        fp::base(fs_route).as_str(),
        "error"
            | "loading"
            | "not-found"
            | "layout"
            | "_layout"
            | "template"
            | "_template"
            | "404"
            | "500"
            | "403"
            | "401"
            | "forbidden"
            | "unauthorized"
            | "index"
    )
}

fn route_file(base: &str, route: &str, ext: &str) -> String {
    if route == "." || route.is_empty() {
        format!("{base}/index{ext}")
    } else {
        format!("{base}/{route}{ext}")
    }
}

fn layout_file(base: &str, route: &str, ext: &str) -> String {
    if route == "." || route.is_empty() {
        format!("{base}/_layout{ext}")
    } else {
        format!("{base}/{route}/_layout{ext}")
    }
}

fn loading_file(base: &str, route: &str, ext: &str) -> String {
    if route == "." || route.is_empty() {
        format!("{base}/loading{ext}")
    } else {
        format!("{base}/{route}/loading{ext}")
    }
}

/// The target of a segment page for a filesystem route.
pub(crate) fn segment_file(base: &str, fs_route: &str, name: &str, ext: &str) -> String {
    if fs_route == "." || fs_route.is_empty() {
        format!("{base}/{name}{ext}")
    } else {
        format!("{base}/{fs_route}/{name}{ext}")
    }
}

fn route_inventory(rep: &Report) -> Vec<Route> {
    let manual: HashSet<&str> = rep.manual.iter().map(|m| m.source.as_str()).collect();
    let mut out = Vec::new();
    for f in &rep.files {
        let route = match f.kind {
            FileKind::Page => page_route(&f.target),
            FileKind::Api => api_route(&f.target),
            FileKind::StaticRoute => {
                if f.target.starts_with("src/api/") {
                    api_route(&f.target)
                } else {
                    staticroute::static_handler_route(&f.target)
                }
            }
            _ => String::new(),
        };
        if route.is_empty() {
            continue;
        }
        let status = if f.conflict {
            "conflict"
        } else if manual.contains(f.source.as_str()) {
            "manual"
        } else {
            "auto"
        };
        out.push(Route {
            route,
            source: f.source.clone(),
            target: f.target.clone(),
            kind: f.kind.as_str().into(),
            status: status.into(),
            dependencies: f.dependencies.clone(),
        });
    }
    out
}

fn page_route(target: &str) -> String {
    let rel = target.strip_prefix("src/pages/").unwrap_or(target);
    let rel = &rel[..rel.len() - fp::ext(rel).len()];
    let mut parts = Vec::new();
    for seg in rel.split('/') {
        if seg.starts_with('@') {
            return String::new();
        }
        if seg.starts_with('(') && seg.ends_with(')') && !is_intercepting_segment(seg) {
            continue;
        }
        parts.push(seg);
    }
    match parts.last().copied() {
        Some("_layout" | "_template" | "loading") => return String::new(),
        Some("index") => {
            parts.pop();
        }
        _ => {}
    }
    if parts.is_empty() {
        "/".into()
    } else {
        format!("/{}", parts.join("/"))
    }
}

fn api_route(target: &str) -> String {
    let rel = target.strip_prefix("src/api/").unwrap_or(target);
    let rel = &rel[..rel.len() - fp::ext(rel).len()];
    if rel == "index" || rel.is_empty() {
        return "/api".into();
    }
    format!("/api/{}", rel.strip_suffix("/index").unwrap_or(rel))
}

fn dedupe_targets(rep: &mut Report) {
    let mut seen: HashMap<String, String> = HashMap::new();
    let mut warnings = Vec::new();
    for f in rep.files.iter_mut() {
        if let Some(prior) = seen.get(&f.target) {
            warnings.push(format!(
                "{prior} and {} both map to {}; keeping the first",
                f.source, f.target
            ));
            f.conflict = true;
            continue;
        }
        seen.insert(f.target.clone(), f.source.clone());
    }
    rep.warnings.extend(warnings);
}

pub(crate) fn skip_dir(name: &str) -> bool {
    matches!(
        name,
        "node_modules" | ".next" | ".git" | "dist" | ".krate" | "coverage"
    )
}

fn is_source_ext(ext: &str) -> bool {
    matches!(ext, ".tsx" | ".jsx" | ".ts" | ".js" | ".mdx" | ".md")
}

fn is_asset_ext(ext: &str) -> bool {
    matches!(
        ext,
        ".tsx" | ".jsx" | ".ts" | ".js" | ".css" | ".scss" | ".sass" | ".json" | ".mdx" | ".md"
    )
}

fn metadata_route_exts(base: &str) -> Option<&'static [&'static str]> {
    match base {
        "sitemap" | "robots" | "manifest" => Some(&[".ts", ".js", ".mjs"]),
        "opengraph-image" | "twitter-image" => Some(&[".ts", ".tsx", ".js", ".jsx"]),
        _ => None,
    }
}

/// Maps a Next.js metadata route module to the same file in src/pages.
fn plan_metadata_route(
    root: &str,
    source: &str,
    base: &str,
    ext: &str,
    fs_route: &str,
    rep: &mut Report,
) {
    if metadata_route_exts(base).is_some_and(|e| e.contains(&ext)) {
        let f = planned(
            root,
            source,
            &segment_file("src/pages", fs_route, base, ext),
            FileKind::MetadataRoute,
            rep,
        );
        rep.files.push(f);
        return;
    }
    let reason = format!(
        "Next.js metadata route {base}.{} is not migrated",
        ext.trim_start_matches('.')
    );
    let hint = if metadata_route_exts(base).is_some() {
        format!(
            "Krate runs {base} files with the extensions .ts, .js, .mjs (sitemap, robots, manifest) or .ts, .tsx, .js, .jsx (images)"
        )
    } else {
        "render the icon once (ImageResponse or any image tool), save it as icon.png/apple-icon.png under public/, and link it from the site head config".into()
    };
    rep.manual(source, reason, hint);
}

/// Static sitemap.xml, robots.txt, manifest and opengraph/twitter images.
fn plan_static_metadata(root: &str, prefix: &str, rel: &str, rep: &mut Report) -> bool {
    let name = fp::base(rel);
    let ext = fp::ext(&name).to_ascii_lowercase();
    let stem = name[..name.len() - fp::ext(&name).len()].to_string();
    let (_, fs_route) = app_route(&fp::dir(rel));
    let source = format!("{prefix}/{rel}");
    let target = if matches!(
        name.as_str(),
        "sitemap.xml" | "robots.txt" | "manifest.json" | "manifest.webmanifest"
    ) {
        segment_file("public", &fs_route, &name, "")
    } else if (stem == "opengraph-image" || stem == "twitter-image")
        && matches!(ext.as_str(), ".png" | ".jpg" | ".jpeg" | ".gif" | ".webp")
    {
        segment_file("src/pages", &fs_route, &stem, &ext)
    } else if name == "opengraph-image.alt.txt" || name == "twitter-image.alt.txt" {
        rep.manual.push(
            ManualItem::new(
                &source,
                format!("the {name} alt text file is not read"),
                "export const alt = \"...\" from an opengraph-image/twitter-image module, or set metadata.openGraph.images[].alt",
            )
            .advisory(),
        );
        return true;
    } else {
        return false;
    };
    let path = join(root, &source);
    match std::fs::read(&path) {
        Err(e) => rep.warn(format!(
            "{source}: could not read source: {}",
            go_io_error("open", &path, &e)
        )),
        Ok(data) => {
            let mut f = PlannedFile::new(FileKind::Public, &source, target).with_content(data);
            f.rewrites.push("copied unchanged".into());
            rep.files.push(f);
        }
    }
    true
}

fn is_next_metadata_route(base: &str) -> bool {
    matches!(
        base,
        "sitemap"
            | "robots"
            | "manifest"
            | "opengraph-image"
            | "twitter-image"
            | "icon"
            | "apple-icon"
            | "instrumentation"
            | "instrumentation-client"
    )
}

re!(
    RELATIVE_IMPORT,
    r#"(?m)(\bfrom\s*|\bimport\s*\(\s*|\bimport\s+|\brequire\s*\(\s*)(["'])(\.{1,2}/[^"'\r\n]+)(["'])"#
);

/// Copies app-local modules under src/migrated and rewrites the import
/// specifiers in migrated route files.
fn link_relative_imports(rep: &mut Report) {
    let assets: HashMap<String, String> = rep
        .files
        .iter()
        .filter(|f| {
            f.kind
                .is(&[FileKind::Asset, FileKind::Page, FileKind::MetadataRoute])
                && !f.source.is_empty()
        })
        .map(|f| (f.source.clone(), f.target.clone()))
        .collect();
    let mut g = LocalGraph::new(rep, assets.clone());
    let kinds = [
        FileKind::Page,
        FileKind::Layout,
        FileKind::Api,
        FileKind::StaticRoute,
        FileKind::MetadataRoute,
        FileKind::NotFound,
        FileKind::Forbidden,
        FileKind::Unauthorized,
        FileKind::Error,
        FileKind::Asset,
        FileKind::Loading,
        FileKind::Middleware,
    ];
    let mut manual = Vec::new();
    for f in rep.files.iter_mut() {
        if f.source.is_empty() || !f.kind.is(&kinds) {
            continue;
        }
        let (body, rewrites, unresolved, deps) = rewrite_relative_imports_with(
            &f.text(),
            &f.source,
            &f.target,
            &assets,
            Some(&mut |dir: &str, spec: &str| g.resolve_relative(dir, spec)),
        );
        let (body, alias_rewrites) = g.rewrite_alias(&body, &f.source, &fp::dir(&f.target));
        f.set_text(body);
        f.rewrites.extend(rewrites);
        f.rewrites.extend(alias_rewrites);
        f.dependencies.extend(deps);
        if f.kind.is(&[FileKind::Asset, FileKind::Middleware]) {
            continue;
        }
        for u in unresolved {
            manual.push(ManualItem::new(
                &f.source,
                format!("relative import {u} has no copied target"),
                "copy the imported file under src/ and update the import",
            ));
        }
    }
    rep.manual.append(&mut g.manual);
    rep.manual.extend(manual);
    let modules = g.drain();
    rep.manual.append(&mut g.manual);
    rep.files.extend(modules);
}

pub(crate) fn rewrite_relative_imports(
    src: &str,
    source: &str,
    target: &str,
    assets: &HashMap<String, String>,
) -> (String, Vec<String>, Vec<String>, Vec<String>) {
    rewrite_relative_imports_with(src, source, target, assets, None)
}

type LocalResolver<'a> = &'a mut dyn FnMut(&str, &str) -> Option<String>;

/// rewrite_relative_imports with a fallback resolver for specifiers that
/// are not copied app assets.
pub(crate) fn rewrite_relative_imports_with(
    src: &str,
    source: &str,
    target: &str,
    assets: &HashMap<String, String>,
    mut local: Option<LocalResolver<'_>>,
) -> (String, Vec<String>, Vec<String>, Vec<String>) {
    let mut rewrites = Vec::new();
    let mut unresolved = Vec::new();
    let mut deps = Vec::new();
    let source_dir = fp::dir(source);
    let target_dir = fp::dir(target);
    let out = RELATIVE_IMPORT
        .replace_all(src, |c: &regex::Captures| {
            let whole = c[0].to_string();
            let (prefix, quote, spec, suffix) = (&c[1], &c[2], &c[3], &c[4]);
            let mut asset = resolve_asset(&source_dir, spec, assets);
            if asset.is_none()
                && let Some(l) = local.as_mut()
            {
                asset = l(&source_dir, spec);
                if asset.is_some() && source_dir == target_dir {
                    return whole;
                }
            }
            let Some(asset) = asset else {
                unresolved.push(spec.to_string());
                return whole;
            };
            let Ok(mut rel) = fp::rel(&target_dir, &asset) else {
                unresolved.push(spec.to_string());
                return whole;
            };
            if fp::ext(spec).is_empty() {
                let e = fp::ext(&rel).to_string();
                if matches!(
                    e.to_ascii_lowercase().as_str(),
                    ".tsx" | ".ts" | ".jsx" | ".js" | ".mjs" | ".mts" | ".mdx" | ".md"
                ) {
                    rel.truncate(rel.len() - e.len());
                }
            } else {
                let se = fp::ext(spec);
                if matches!(se, ".js" | ".jsx" | ".mjs")
                    && fp::ext(&rel) != se
                    && is_module_source(&rel)
                {
                    let e = fp::ext(&rel).len();
                    rel.truncate(rel.len() - e);
                    rel.push_str(se);
                }
            }
            if !rel.starts_with('.') {
                rel = format!("./{rel}");
            }
            if rel == spec {
                deps.push(asset);
                return whole;
            }
            rewrites.push(format!("import {spec} -> {rel}"));
            deps.push(asset);
            format!("{prefix}{quote}{rel}{suffix}")
        })
        .into_owned();
    (out, rewrites, unresolved, util::unique_strings(&deps))
}

fn resolve_asset(source_dir: &str, spec: &str, assets: &HashMap<String, String>) -> Option<String> {
    let candidate = fp::join(&[source_dir, spec]);
    if let Some(t) = assets.get(&candidate) {
        return Some(t.clone());
    }
    if fp::ext(&candidate).is_empty() {
        for ext in [
            ".tsx", ".ts", ".jsx", ".js", ".css", ".scss", ".sass", ".json", ".mdx", ".md",
        ] {
            if let Some(t) = assets.get(&format!("{candidate}{ext}")) {
                return Some(t.clone());
            }
            if let Some(t) = assets.get(&format!("{candidate}/index{ext}")) {
                return Some(t.clone());
            }
        }
    }
    None
}

/// The absolute path of a plan target, refusing anything outside root.
fn target_path(root: &str, rel: &str) -> Result<String, String> {
    if fp::is_abs(rel) || rel.contains('\\') {
        return Err(format!("migration target must be relative: {rel}"));
    }
    let clean = fp::clean(rel);
    if clean == "." || clean == ".." || clean.starts_with("../") {
        return Err(format!("migration target escapes project root: {rel}"));
    }
    // In-place rewrites must not traverse a link into another project or
    // replace a symlink with a regular file that rollback cannot restore.
    let mut path = std::path::PathBuf::from(root);
    for part in clean.split('/') {
        path.push(part);
        match path.symlink_metadata() {
            Ok(meta) if meta.is_symlink() => {
                return Err(format!("migration target uses a symbolic link: {rel}"));
            }
            Ok(_) => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
            Err(e) => return Err(format!("checking migration target {rel}: {e}")),
        }
    }
    let target = fp::join(&[root, &clean]);
    match fp::rel(root, &target) {
        Ok(w) if !w.starts_with("..") => Ok(target),
        _ => Err(format!("migration target escapes project root: {rel}")),
    }
}

/// Notes that client components inside async server components hydrate with
/// Preact.
fn warn_client_boundary_runtime(rep: &mut Report) {
    let (mut client, mut server) = (false, false);
    for f in &rep.files {
        if !f.kind.is(&[
            FileKind::Page,
            FileKind::Layout,
            FileKind::Asset,
            FileKind::NotFound,
            FileKind::Forbidden,
            FileKind::Unauthorized,
            FileKind::Error,
        ]) {
            continue;
        }
        let src = f.text();
        if has_use_client_directive(&src) {
            client = true;
        }
        if f.kind != FileKind::Asset && ASYNC_DEFAULT_EXPORT.is_match(&src) {
            server = true;
        }
    }
    if client && server {
        rep.warn("\"use client\" components inside async server components hydrate with Preact; install preact (the package.json update adds it)");
    }
}

/// Whether the app root has a source file with the given base name.
fn next_root_has(app_dir: &str, name: &str) -> bool {
    [".tsx", ".ts", ".jsx", ".js"]
        .iter()
        .any(|ext| util::exists(join(app_dir, &format!("{name}{ext}"))))
}

/// Folds the rewrites collected for out-of-api route handlers into the
/// translated Next config.
fn add_api_rewrites(next: &mut NextConfigData, rep: &Report) {
    for rw in &rep.api_rewrites {
        if !next.rewrites.iter().any(|h| h.source == rw.source) {
            next.rewrites.push(rw.clone());
        }
    }
}

re!(
    NEXT_RUNTIME_CHECK,
    r#"(?:process\.env\.NEXT_RUNTIME\s*(===|!==|==|!=)\s*["'](nodejs|edge)["'])|(?:["'](nodejs|edge)["']\s*(===|!==|==|!=)\s*process\.env\.NEXT_RUNTIME)"#
);
re!(
    ON_REQUEST_ERROR_EXPORT,
    r"(?m)^\s*export\s+(?:(?:async\s+)?function\s+onRequestError\b|(?:const|let|var)\s+onRequestError\b)|^\s*export\s*\{[^}]*\bonRequestError\b"
);

/// Replaces NEXT_RUNTIME comparisons with constants (Krate runs register()
/// in Node only).
fn fold_next_runtime(src: &str) -> Option<String> {
    let mut changed = false;
    let out = NEXT_RUNTIME_CHECK
        .replace_all(src, |c: &regex::Captures| {
            let (op, val) = match c.get(1) {
                Some(op) => (op.as_str(), &c[2]),
                None => (&c[4], &c[3]),
            };
            changed = true;
            let equal = op == "===" || op == "==";
            let is_node = val == "nodejs";
            (equal == is_node).to_string()
        })
        .into_owned();
    changed.then_some(out)
}

fn read_dir_sorted(dir: &str) -> Vec<(String, bool)> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut v: Vec<(String, bool)> = rd
        .filter_map(|e| e.ok())
        .map(|e| {
            (
                e.file_name().to_string_lossy().into_owned(),
                e.file_type().map(|t| t.is_dir()).unwrap_or(false),
            )
        })
        .collect();
    v.sort();
    v
}

const FOLD_NOTE: &str =
    "folded process.env.NEXT_RUNTIME checks: Krate runs instrumentation in Node only";

/// Next instrumentation files: NEXT_RUNTIME checks folded, onRequestError
/// and instrumentation-client reported.
fn plan_instrumentation(abs: &str, rep: &mut Report) {
    let planned: HashSet<String> = rep.files.iter().map(|f| f.target.clone()).collect();
    for dir in ["", "src"] {
        for (name, is_dir) in read_dir_sorted(&if dir.is_empty() {
            abs.to_string()
        } else {
            join(abs, dir)
        }) {
            let ext = fp::ext(&name).to_string();
            let stem = &name[..name.len() - ext.len()];
            if is_dir
                || !matches!(ext.as_str(), ".ts" | ".js" | ".mjs")
                || (stem != "instrumentation" && !stem.starts_with("instrumentation-"))
            {
                continue;
            }
            let rel = if dir.is_empty() {
                name.clone()
            } else {
                format!("{dir}/{name}")
            };
            if stem.starts_with("instrumentation-client") {
                rep.manual(&rel, "Next.js instrumentation-client file is not migrated", "import the client-side setup from a client component or layout script instead; Krate does not load instrumentation-client automatically");
                continue;
            }
            let Ok(data) = std::fs::read(join(abs, &rel)) else {
                continue;
            };
            let src = String::from_utf8_lossy(&data).into_owned();
            if ON_REQUEST_ERROR_EXPORT.is_match(&src) {
                rep.manual.push(ManualItem::new(&rel, "onRequestError is exported but Krate does not call it", "report errors from the places that catch them (try/catch in an API route, an error boundary), or send them to your error tracker from there").advisory());
            }
            if planned.contains(&rel) {
                for f in rep.files.iter_mut().filter(|f| f.target == rel) {
                    if let Some(out) = fold_next_runtime(&f.text()) {
                        f.set_text(out);
                        f.rewrites.push(FOLD_NOTE.into());
                    }
                }
                continue;
            }
            let Some(out) = fold_next_runtime(&src) else {
                continue;
            };
            let mut f = PlannedFile::new(FileKind::Module, &rel, &rel).with_content(out);
            f.orig = Some(data);
            f.rewrites.push(FOLD_NOTE.into());
            rep.files.push(f);
        }
    }
}

/// Lists script files at the project root and src/ that the plan leaves.
fn warn_unmigrated_sources(abs: &str, rep: &mut Report) {
    let planned: HashSet<&str> = rep
        .files
        .iter()
        .filter(|f| !f.source.is_empty())
        .map(|f| f.source.as_str())
        .collect();
    let mut names = Vec::new();
    for dir in ["", "src"] {
        for (name, is_dir) in read_dir_sorted(&if dir.is_empty() {
            abs.to_string()
        } else {
            join(abs, dir)
        }) {
            let ext = fp::ext(&name).to_ascii_lowercase();
            if is_dir
                || name.starts_with('.')
                || !matches!(
                    ext.as_str(),
                    ".ts" | ".tsx" | ".js" | ".jsx" | ".mjs" | ".cjs" | ".mts" | ".cts"
                )
            {
                continue;
            }
            let rel = if dir.is_empty() {
                name.clone()
            } else {
                format!("{dir}/{name}")
            };
            let stem = &name[..name.len() - fp::ext(&name).len()];
            if planned.contains(rel.as_str())
                || name.contains(".config.")
                || stem.ends_with(".d")
                || name.contains(".test.")
                || name.contains(".spec.")
                || name.contains(".setup.")
                || stem == "instrumentation"
                || stem.starts_with("instrumentation-")
            {
                continue;
            }
            names.push(rel);
        }
    }
    if names.is_empty() {
        return;
    }
    names.sort();
    let (shown, more) = if names.len() > 8 {
        (&names[..8], format!(" (+{} more)", names.len() - 8))
    } else {
        (&names[..], String::new())
    };
    rep.warn(format!("script files at the project root or src/ were not migrated and stay where they are: {}{more}; check that none of them carries behavior the app needs (auth, request interception, startup code)", shown.join(", ")));
}

/// Flags inline "use server" functions in "use client" modules.
fn flag_inline_use_server(rep: &mut Report) {
    let mut items = Vec::new();
    for f in &rep.files {
        if !f.kind.is(&[
            FileKind::Page,
            FileKind::Layout,
            FileKind::Loading,
            FileKind::Asset,
            FileKind::Module,
            FileKind::Api,
            FileKind::StaticRoute,
            FileKind::NotFound,
            FileKind::Forbidden,
            FileKind::Unauthorized,
            FileKind::Error,
            FileKind::MetadataRoute,
        ]) {
            continue;
        }
        let src = f.text();
        if !src.contains("use server") {
            continue;
        }
        let Some(line) = compat::first_inline_use_server_line(&src) else {
            continue;
        };
        if !krate_frontend::graph::directives::has_use_client_directive(&src) {
            continue;
        }
        let source = if f.source.is_empty() {
            &f.target
        } else {
            &f.source
        };
        items.push(ManualItem::new(
            source,
            format!("inline \"use server\" function (line {line}) in a \"use client\" module fails the build with KR7001"),
            "move the function into a server component, or into a module whose first statement is \"use server\", export it, and import it where it is used",
        ));
    }
    rep.manual.extend(items);
}

const DEFAULT_NOT_FOUND_PAGE: &str = include_str!("assets/default-404.tsx");

re!(
    ROOT_NOT_FOUND_TARGET,
    r"^src/pages/(404|not-found)\.(tsx|ts|jsx|js)$"
);

/// Writes src/pages/404.tsx for an app with no root not-found page.
fn plan_default_not_found(root: &str, rep: &mut Report) {
    if rep
        .files
        .iter()
        .any(|f| ROOT_NOT_FOUND_TARGET.is_match(&f.target))
    {
        return;
    }
    for name in ["404", "not-found"] {
        for ext in [".tsx", ".ts", ".jsx", ".js"] {
            if file_exists(fp::join(&[root, "src", "pages", &format!("{name}{ext}")])) {
                return;
            }
        }
    }
    let mut f = PlannedFile::new(FileKind::NotFound, "", "src/pages/404.tsx")
        .with_content(DEFAULT_NOT_FOUND_PAGE);
    f.rewrites.push("generated: the app has no not-found page, and Next.js serves a default HTML 404 page where Krate would answer plain text".into());
    rep.files.push(f);
}

re!(TITLE_IN_SOURCE, r"\btitle\b|generateMetadata");

fn note_default_title(rep: &mut Report) {
    if rep.files.iter().any(|f| {
        f.kind == FileKind::Layout
            && f.target == "src/pages/_layout.tsx"
            && TITLE_IN_SOURCE.is_match(&f.text())
    }) {
        return;
    }
    rep.note("the root layout sets no title: a page with no <title> and no other head content gets `<title>Krate App</title>` where Next.js emitted none; export metadata.title from the root layout, or set site.name in krate.config.ts, to use your own");
}

re!(
    SVG_DEFAULT_IMPORT,
    r#"import\s+([A-Za-z_$][\w$]*)\s+from\s+["']([^"']+\.svg)["']"#
);

/// Flags SVG default imports rendered as components.
fn flag_svg_component_imports(rep: &mut Report) {
    let mut items = Vec::new();
    for f in &mut rep.files {
        if !f.kind.is(&[
            FileKind::Page,
            FileKind::Layout,
            FileKind::Loading,
            FileKind::Asset,
            FileKind::Module,
            FileKind::NotFound,
            FileKind::Forbidden,
            FileKind::Unauthorized,
            FileKind::Error,
        ]) {
            continue;
        }
        let src = f.text();
        if !src.contains(".svg") {
            continue;
        }
        let updated = prerequisites::decorative_svg(&src, &f.target);
        if updated != src {
            f.set_text(updated);
            f.rewrites
                .push("rendered decorative SVG imports as images".into());
        }
        let src = f.text();
        let source = if f.source.is_empty() {
            &f.target
        } else {
            &f.source
        };
        let mut seen = HashSet::new();
        for m in SVG_DEFAULT_IMPORT.captures_iter(&src) {
            let name = &m[1];
            if seen.contains(name)
                || !util::go_re(&format!(r"<{}[\s/>]", util::quote_meta(name))).is_match(&src)
            {
                continue;
            }
            seen.insert(name.to_string());
            items.push(ManualItem::new(
                source,
                format!("{name} is imported from {} and rendered as a component (<{name} />); an SVG import is the file URL in Krate and the build fails with KR8009", gojson::go_quote(&m[2])),
                format!("Next.js gets a component from SVGR here. Render the file with <img src={{{name}}} alt=\"\" />, or paste the SVG markup into a component (icons that take props or inherit currentColor need the markup inline)"),
            ));
        }
    }
    rep.manual.extend(items);
}

fn is_test_source(source: &str) -> bool {
    let base = fp::base(source);
    base.contains(".test.") || base.contains(".spec.") || source.contains("/__tests__/")
}

/// Points the relative imports of copied test files at the migrated routes.
fn rewrite_test_imports(rep: &mut Report) {
    let routes: HashMap<String, String> = rep
        .files
        .iter()
        .filter(|f| {
            f.kind.is(&[
                FileKind::Page,
                FileKind::Layout,
                FileKind::Api,
                FileKind::StaticRoute,
                FileKind::NotFound,
                FileKind::Error,
            ]) && !f.source.is_empty()
        })
        .map(|f| (f.source.clone(), f.target.clone()))
        .collect();
    for f in rep.files.iter_mut() {
        if f.kind != FileKind::Asset || !is_test_source(&f.source) {
            continue;
        }
        let (body, rewrites, _, deps) =
            rewrite_relative_imports(&f.text(), &f.source, &f.target, &routes);
        if rewrites.is_empty() {
            continue;
        }
        f.set_text(body);
        f.rewrites.extend(rewrites);
        f.dependencies.extend(deps);
    }
}

/// Records the original Next route trees Apply moves into the backup.
fn plan_move_aside(abs: &str, trees: &[String], rep: &mut Report) {
    let planned: HashSet<String> = rep
        .files
        .iter()
        .filter(|f| !f.source.is_empty())
        .map(|f| f.source.clone())
        .collect();
    for tree in trees {
        let prefix = format!("{tree}/");
        if rep
            .files
            .iter()
            .any(|f| f.kind != FileKind::Stub && f.target.starts_with(&prefix))
        {
            rep.warn(format!("{tree}/ also holds migrated output, so --apply leaves it in place; delete the original Next files there by hand"));
            continue;
        }
        rep.move_aside.push(tree.clone());
        stranded::warn_outside_references(abs, tree, rep);
        let mut left = Vec::new();
        let tree_abs = join(abs, tree);
        if util::file_exists(&tree_abs) {
            if !planned.contains(tree.as_str()) {
                left.push(tree.clone());
            }
        } else {
            packagedeps::walk(&tree_abs, &mut |rel, name, is_dir| {
                if is_dir {
                    return if skip_dir(name) {
                        WalkStep::Skip
                    } else {
                        WalkStep::Continue
                    };
                }
                let r = format!("{tree}/{rel}");
                if !planned.contains(&r) {
                    left.push(r);
                }
                WalkStep::Continue
            });
        }
        if !left.is_empty() {
            left.sort();
            let (shown, more) = if left.len() > 5 {
                (&left[..5], format!(" (+{} more)", left.len() - 5))
            } else {
                (&left[..], String::new())
            };
            rep.warn(format!("{} file(s) in {tree}/ are not migrated and move to the backup with the tree: {}{more}", left.len(), shown.join(", ")));
        }
    }
}

/// Moves a directory, copying when the backup is on another filesystem.
fn move_tree(src: &str, dst: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(fp::dir(dst))?;
    match rename::vacant(src.as_ref(), dst.as_ref()) {
        Err(e) if e.kind() == std::io::ErrorKind::CrossesDevices => {
            move_by_copy(std::path::Path::new(src), std::path::Path::new(dst))
        }
        other => other,
    }
}

fn move_by_copy(src: &std::path::Path, dst: &std::path::Path) -> std::io::Result<()> {
    // Rollback treats a visible backup as complete. Stage the copy beside
    // its destination and leave the original untouched until it succeeds.
    let staging = tempfile::tempdir_in(dst.parent().unwrap())?;
    let copied = staging.path().join("tree");
    copy_tree(src, &copied)?;
    // Retire the original by rename, never by a potentially partial delete.
    let retired = tempfile::tempdir_in(src.parent().unwrap())?;
    let original = retired.path().join("tree");
    rename::vacant(src, &original)?;
    if let Err(e) = rename::vacant(&copied, dst) {
        if let Err(restore) = rename::vacant(&original, src) {
            let _ = retired.keep();
            return Err(std::io::Error::other(format!(
                "{e}; restoring {} failed: {restore}; original retained at {}",
                src.display(),
                original.display()
            )));
        }
        return Err(e);
    }
    Ok(())
}

fn copy_tree(src: &std::path::Path, dst: &std::path::Path) -> std::io::Result<()> {
    let meta = std::fs::symlink_metadata(src)?;
    if meta.is_dir() {
        std::fs::create_dir_all(dst)?;
        let mut entries: Vec<_> = std::fs::read_dir(src)?.collect::<Result<_, _>>()?;
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            copy_tree(&e.path(), &dst.join(e.file_name()))?;
        }
        return Ok(());
    }
    if !meta.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            format!(
                "cannot copy link or special file {} across filesystems",
                src.display()
            ),
        ));
    }
    std::fs::copy(src, dst).map(|_| ())
}

#[derive(Serialize, Deserialize, Default)]
struct Manifest {
    version: i32,
    framework: String,
    root: String,
    created: String,
    files: Option<Vec<ManifestFile>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    moved: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    routes: Vec<Route>,
}

#[derive(Serialize, Deserialize, Default)]
struct ManifestFile {
    target: String,
    kind: String,
    existed: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    backup: String,
}

fn write_file_atomic(path: &str, data: &[u8]) -> std::io::Result<()> {
    let dir = fp::dir(path);
    let mut tmp = tempfile::NamedTempFile::new_in(&dir)?;
    std::io::Write::write_all(&mut tmp, data)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o644));
    }
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

fn utc_now() -> (String, String) {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let (h, m, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    let (y, mo, d) = civil_from_days(days);
    (
        format!("{y:04}{mo:02}{d:02}-{h:02}{m:02}{s:02}"),
        format!("{y:04}-{mo:02}-{d:02}T{h:02}:{m:02}:{s:02}Z"),
    )
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Writes a plan after preflighting every target; existing targets need
/// Force and are backed up first.
pub fn apply(rep: &Report, opts: &ApplyOptions) -> Result<ApplyResult, String> {
    let mut conflicts = Vec::new();
    let mut seen = HashSet::new();
    for f in &rep.files {
        let target = target_path(&rep.root, &f.target)?;
        if !seen.insert(target.clone()) {
            return Err(format!("migration plan has duplicate target {}", f.target));
        }
        // A directory cannot be atomically replaced by a file. Reject
        // special files too, before opening anything for the backup.
        match std::fs::symlink_metadata(&target) {
            Ok(meta) if meta.is_file() => {}
            Ok(_) => {
                return Err(format!(
                    "migration target is not a regular file: {}",
                    f.target
                ));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("checking migration target {}: {e}", f.target)),
        }
        if !opts.force && !f.kind.is(&[FileKind::Package, FileKind::Stub]) {
            conflicts.push(f.target.clone());
        }
    }
    if !conflicts.is_empty() {
        conflicts.sort();
        return Err(format!(
            "refusing to overwrite {} existing file(s): {} (re-run with --force)",
            conflicts.len(),
            conflicts.join(", ")
        ));
    }
    if rep.files.is_empty() {
        return Err("nothing to migrate".into());
    }
    let mut moves = Vec::new();
    for tree in &rep.move_aside {
        let abs = target_path(&rep.root, tree)?;
        if util::exists(&abs) {
            moves.push(fp::clean(tree));
        }
    }
    let (stamp, created) = utc_now();
    let mut backup_dir = if opts.backup_dir.is_empty() {
        target_path(&rep.root, &format!(".krate/migrate/nextjs-{stamp}"))?
    } else {
        opts.backup_dir.clone()
    };
    if !fp::is_abs(&backup_dir) {
        backup_dir = join(&rep.root, &backup_dir);
    }
    // Rollback removes this directory. Never reuse a previous migration's
    // backup, even when two --apply calls have the same timestamp.
    std::fs::create_dir_all(fp::dir(&backup_dir))
        .and_then(|()| std::fs::create_dir(&backup_dir))
        .map_err(|e| {
            format!(
                "creating backup directory: {}",
                go_io_error("mkdir", &backup_dir, &e)
            )
        })?;
    let mut man = Manifest {
        version: 1,
        framework: rep.framework.clone(),
        root: rep.root.clone(),
        created,
        files: Some(Vec::new()),
        moved: moves.clone(),
        routes: rep.routes.clone(),
    };
    for f in &rep.files {
        let target = target_path(&rep.root, &f.target)?;
        let mut entry = ManifestFile {
            target: f.target.clone(),
            kind: f.kind.as_str().into(),
            ..Default::default()
        };
        if file_exists(&target) && f.kind != FileKind::Stub {
            entry.existed = true;
            entry.backup = format!("files/{}", fp::clean(&f.target));
            let data = std::fs::read(&target).map_err(|e| {
                format!(
                    "reading {} for backup: {}",
                    f.target,
                    go_io_error("open", &target, &e)
                )
            })?;
            let dst = join(&backup_dir, &entry.backup);
            std::fs::create_dir_all(fp::dir(&dst)).map_err(|e| e.to_string())?;
            write_file_atomic(&dst, &data).map_err(|e| e.to_string())?;
        }
        if let Some(files) = man.files.as_mut() {
            files.push(entry);
        }
    }
    let man_data = serde_json::to_string_pretty(&man).map_err(|e| e.to_string())?;
    write_file_atomic(
        &join(&backup_dir, "manifest.json"),
        format!("{}\n", types::go_escape_json(&man_data)).as_bytes(),
    )
    .map_err(|e| e.to_string())?;
    let mut written = Vec::new();
    for f in rep.files.iter().filter(|f| f.kind != FileKind::Stub) {
        let target = target_path(&rep.root, &f.target)?;
        if let Err(e) = std::fs::create_dir_all(fp::dir(&target)) {
            let _ = rollback(&backup_dir);
            return Err(e.to_string());
        }
        if let Err(e) = write_file_atomic(&target, &f.content) {
            let _ = rollback(&backup_dir);
            return Err(format!("writing {}: {e}", f.target));
        }
        written.push(f.target.clone());
    }
    for tree in &moves {
        let src = target_path(&rep.root, tree)?;
        if let Err(e) = move_tree(&src, &fp::join(&[&backup_dir, "moved", tree])) {
            let _ = rollback(&backup_dir);
            return Err(format!("moving {tree} into the backup: {e}"));
        }
    }
    for f in rep.files.iter().filter(|f| f.kind == FileKind::Stub) {
        let target = target_path(&rep.root, &f.target)?;
        if let Err(e) = std::fs::create_dir_all(fp::dir(&target)) {
            let _ = rollback(&backup_dir);
            return Err(e.to_string());
        }
        if let Err(e) = write_file_atomic(&target, &f.content) {
            let _ = rollback(&backup_dir);
            return Err(format!("writing {}: {e}", f.target));
        }
        written.push(f.target.clone());
    }
    Ok(ApplyResult {
        backup_dir,
        written,
        moved: moves,
    })
}

/// Restores every overwritten file, moves the original route trees back and
/// removes every file the migration created.
pub fn rollback(backup_dir: &str) -> Result<(), String> {
    let manifest_path = join(backup_dir, "manifest.json");
    let data = std::fs::read(&manifest_path).map_err(|e| {
        format!(
            "read migration manifest: {}",
            go_io_error("open", &manifest_path, &e)
        )
    })?;
    let man: Manifest =
        serde_json::from_slice(&data).map_err(|e| format!("parse migration manifest: {e}"))?;
    let root = fp::clean(&man.root);
    locks::restore(&root, backup_dir)?;
    let files = man.files.unwrap_or_default();
    for f in files.iter().filter(|f| f.kind == FileKind::Stub.as_str()) {
        // A failed write can trigger rollback before some or all of the
        // original trees have moved. In that case the stub's path still
        // holds the user's original file. This also protects rollback retries.
        if !man.moved.iter().any(|tree| {
            std::path::Path::new(&f.target).starts_with(tree)
                && std::fs::symlink_metadata(fp::join(&[backup_dir, "moved", tree])).is_ok()
        }) {
            continue;
        }
        let target = target_path(&root, &f.target)?;
        if let Err(e) = std::fs::remove_file(&target)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            return Err(format!(
                "remove {}: {}",
                f.target,
                go_io_error("remove", &target, &e)
            ));
        }
        let mut d = fp::dir(&target);
        while d != root && d.starts_with(&root) {
            if std::fs::remove_dir(&d).is_err() {
                break;
            }
            d = fp::dir(&d);
        }
    }
    for tree in &man.moved {
        let dest = target_path(&root, tree)?;
        let saved = fp::join(&[backup_dir, "moved", tree]);
        if !util::exists(&saved) {
            continue;
        }
        if std::fs::symlink_metadata(&dest).is_ok() {
            return Err(format!(
                "cannot restore {tree}: it already exists (the original is kept in {saved})"
            ));
        }
        move_tree(&saved, &dest).map_err(|e| format!("restore {tree}: {e}"))?;
    }
    for f in files.iter().filter(|f| f.kind != FileKind::Stub.as_str()) {
        let target = target_path(&root, &f.target)?;
        if !f.existed {
            if let Err(e) = std::fs::remove_file(&target)
                && e.kind() != std::io::ErrorKind::NotFound
            {
                return Err(format!(
                    "remove {}: {}",
                    f.target,
                    go_io_error("remove", &target, &e)
                ));
            }
            continue;
        }
        let backup = join(backup_dir, &f.backup);
        match fp::rel(backup_dir, &backup) {
            Ok(w) if !w.starts_with("..") => {}
            _ => {
                return Err(format!(
                    "backup path escapes migration directory: {}",
                    f.backup
                ));
            }
        }
        let data = std::fs::read(&backup).map_err(|e| {
            format!(
                "read backup for {}: {}",
                f.target,
                go_io_error("open", &backup, &e)
            )
        })?;
        std::fs::create_dir_all(fp::dir(&target)).map_err(|e| e.to_string())?;
        write_file_atomic(&target, &data).map_err(|e| format!("restore {}: {e}", f.target))?;
    }
    std::fs::remove_dir_all(backup_dir).or_else(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            Ok(())
        } else {
            Err(e.to_string())
        }
    })
}

/// The --json output of an applied migration: the plan, the result and the
/// verification when one ran.
pub fn applied_json(
    rep: &Report,
    res: &ApplyResult,
    ver: Option<&verify::MigrationVerification>,
) -> String {
    #[derive(Serialize)]
    struct Out<'a> {
        plan: &'a Report,
        result: &'a ApplyResult,
        #[serde(skip_serializing_if = "Option::is_none")]
        verification: Option<&'a verify::MigrationVerification>,
    }
    go_json_indent(&Out {
        plan: rep,
        result: res,
        verification: ver,
    })
}

/// The @krate packages verification needs (the config's @krate/core plus
/// any other a generated file imports) that do not resolve from the project.
pub fn unresolved_krate_packages(rep: &Report) -> Vec<String> {
    let mut need = packagedeps::planned_krate_imports(rep);
    need.insert("@krate/core".to_string());
    // Use the same package exports/main resolution as the build. Workspace
    // packages commonly put their entry under dist/ or src/.
    let importer = join(&rep.root, "krate.config.ts");
    need.into_iter()
        .filter(|p| packagedeps::krate_release_for(p).is_some())
        .filter(|p| krate_frontend::resolve::resolve_import(&importer, p).is_empty())
        .collect()
}
