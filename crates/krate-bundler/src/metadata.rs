//! Page metadata: `export const metadata`, `generateMetadata` and
//! `export const viewport` of the page and its layouts, plus what the
//! metadata route files of each URL directory contribute (opengraph-image,
//! twitter-image and icon images), merged and written as head tags with
//! the rules of the runtime's `metadata.ts` (which Go runs at build time).
//!
//! Each module's object is evaluated at build time (see
//! [`crate::params::Evaluation`]) and merged from the root layout to the
//! page: a later key replaces an earlier one, a string `title` takes the
//! nearest `title.template` above it, `title.absolute` skips templates.
//! The tags form a head part ranked below the page's own `<Head>`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::app::Page;
use crate::client::ClientCompiler;
use crate::params::{Evaluation, ScriptEnv};
use crate::tiers::TierAnalyzer;

/// What the metadata route files of each URL directory contribute to the
/// metadata of the pages at and below it.
#[derive(Debug, Clone, Default)]
pub struct MetaFiles {
    pub pages_dir: PathBuf,
    /// By URL directory ("" for the root, "blog/[slug]"): a Metadata
    /// object with `openGraph.images`, `twitter.images` or `icons`, whose
    /// URLs may hold `[param]` placeholders.
    pub by_dir: BTreeMap<String, Map<String, Value>>,
}

/// One level of a page's metadata chain.
struct Segment<'a> {
    module: Option<&'a Path>,
    files: Option<&'a Map<String, Value>>,
}

/// The URL directory of a directory under the pages directory: route
/// groups left out.
pub fn url_dir(pages_dir: &Path, dir: &Path) -> String {
    let rel = dir.strip_prefix(pages_dir).unwrap_or(Path::new(""));
    rel.components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .filter(|s| !(s.len() > 2 && s.starts_with('(') && s.ends_with(')')))
        .collect::<Vec<_>>()
        .join("/")
}

/// The chain of a page, outermost first: each layout and the page, with
/// the files of each URL directory placed at their level.
fn segments<'a>(page: &'a Page, files: Option<&'a MetaFiles>) -> Vec<Segment<'a>> {
    let modules: Vec<&Path> = page
        .layouts
        .iter()
        .map(PathBuf::as_path)
        .chain(std::iter::once(page.source.as_path()))
        .collect();
    let Some(files) = files.filter(|f| !f.by_dir.is_empty()) else {
        return modules
            .into_iter()
            .map(|m| Segment {
                module: Some(m),
                files: None,
            })
            .collect();
    };
    let pattern = if page.is_status_page() {
        String::new()
    } else {
        page.pattern
            .as_deref()
            .unwrap_or(&page.route)
            .trim_matches('/')
            .to_owned()
    };
    let mut levels = vec![String::new()];
    let mut acc = String::new();
    for part in pattern.split('/').filter(|p| !p.is_empty()) {
        if !acc.is_empty() {
            acc.push('/');
        }
        acc.push_str(part);
        levels.push(acc.clone());
    }
    let last = levels.len() - 1;
    let level_of = |m: &Path| -> usize {
        if m == page.source {
            return last;
        }
        let dir = url_dir(&files.pages_dir, m.parent().unwrap_or(Path::new("")));
        levels.iter().position(|l| *l == dir).unwrap_or(0)
    };
    let mut out = Vec::new();
    for (i, level) in levels.iter().enumerate() {
        let mut level_files = files.by_dir.get(level);
        for m in modules.iter().filter(|m| level_of(m) == i) {
            out.push(Segment {
                module: Some(m),
                files: level_files.take(),
            });
        }
        if let Some(f) = level_files {
            out.push(Segment {
                module: None,
                files: Some(f),
            });
        }
    }
    out
}

/// Records AST metadata export flags for `page.layouts` and `page.source`
/// from an already-parsed `ModuleSet` so `apply_all` does not re-parse them.
pub(crate) fn record_flags_from_set(
    page: &Page,
    set: &krate_ir::ModuleSet<'_>,
    compiler: &ClientCompiler,
    out: &std::sync::Mutex<BTreeMap<PathBuf, MetadataExportFlags>>,
) {
    let mut local = Vec::new();
    for path in page.layouts.iter().chain(std::iter::once(&page.source)) {
        let path_str = path.to_string_lossy();
        if let Some(idx) = set.index_of(path_str.as_ref()) {
            let m = set.get(idx);
            let info = compiler.module_info(m.program, m.source, m.path);
            local.push((path.clone(), MetadataExportFlags::from_info(&info)));
        }
    }
    if !local.is_empty() {
        let mut guard = out.lock().expect("metadata flags");
        for (p, f) in local {
            guard.entry(p).or_insert(f);
        }
    }
}

/// Resolves and attaches metadata head tags for all freshly compiled pages.
/// Static `metadata` / `viewport` exports across all layouts and pages are
/// first evaluated statically in parallel, and any remaining ones that need
/// QuickJS are batched into a single `krate_jseval::eval` call so shared
/// dependencies (such as `zod` or env helpers) load once per build.
pub(crate) fn apply_all(
    compiled: &mut [crate::app::CompiledPage],
    hit_flags: &[bool],
    flags_map: &BTreeMap<PathBuf, MetadataExportFlags>,
    cfg: &crate::app::AppConfig,
    tiers: &TierAnalyzer,
    compiler: &ClientCompiler,
) {
    use rayon::prelude::*;

    let files = cfg.meta_files.as_deref();
    let hosts = cfg.hosts.as_deref();

    let flags_of = |path: &Path| -> MetadataExportFlags {
        if let Some(&f) = flags_map.get(path) {
            return f;
        }
        let path_str = path.to_string_lossy();
        let Ok(source) = compiler.read(path_str.as_ref()) else {
            return MetadataExportFlags::default();
        };
        if !source.contains("generateMetadata")
            && !source.contains("metadata")
            && !source.contains("viewport")
            && !source.contains("export")
        {
            return MetadataExportFlags::default();
        }
        let prepared = compiler.prepare(path_str.as_ref(), source);
        krate_frontend::graph::parse_module(path_str.as_ref(), &prepared)
            .map(|info| MetadataExportFlags::from_info(&info))
            .unwrap_or_default()
    };

    // Collect unique static `(path, export_name)` items across all cache-miss
    // pages whose chain is not skipped by `skip_dynamic_meta`.
    let mut static_keys: std::collections::BTreeSet<(PathBuf, &'static str)> =
        std::collections::BTreeSet::new();
    for (c, &is_hit) in compiled.iter().zip(hit_flags) {
        if is_hit {
            continue;
        }
        let segs = segments(&c.page, files);
        let seg_flags: Vec<MetadataExportFlags> = segs
            .iter()
            .map(|s| s.module.map(flags_of).unwrap_or_default())
            .collect();
        let skip_dynamic_meta = c.per_request || c.page.route.contains('[');
        if skip_dynamic_meta && seg_flags.iter().any(|f| f.generate_metadata) {
            continue;
        }
        for (seg, f) in segs.into_iter().zip(seg_flags) {
            let Some(path) = seg.module else { continue };
            if !f.generate_metadata && f.metadata {
                static_keys.insert((path.to_path_buf(), "metadata"));
            }
            if f.viewport {
                static_keys.insert((path.to_path_buf(), "viewport"));
            }
        }
    }

    // Step 1: Try pure static evaluation in parallel for all unique keys not
    // already cached on `compiler.metadata`.
    let to_eval: Vec<(PathBuf, &'static str)> = static_keys
        .into_iter()
        .filter(|(p, name)| {
            let key = format!("{}\0{name}", p.to_string_lossy());
            compiler
                .metadata
                .lock()
                .expect("metadata")
                .get(&key)
                .and_then(|c| c.get())
                .is_none()
        })
        .collect();

    let store_meta = |path: &Path, name: &str, val: Option<Map<String, Value>>| {
        let key = format!("{}\0{name}", path.to_string_lossy());
        let cell = compiler
            .metadata
            .lock()
            .expect("metadata")
            .entry(key)
            .or_default()
            .clone();
        let _ = cell.set(val);
    };

    let modules = krate_jseval::ModuleCache::default();
    let prof_meta = std::env::var("KRATE_PROFILE_COMPILE").is_ok_and(|v| !v.is_empty());
    let t_step1 = std::time::Instant::now();
    let total_to_eval = to_eval.len();

    if !to_eval.is_empty() {
        let pending_js: Vec<(PathBuf, &'static str, Option<crate::slice::ModuleSlice>)> = to_eval
            .par_iter()
            .filter_map(|(path, name)| {
                match crate::params::try_static_export(path, name, tiers, compiler, hosts, &|v| {
                    v.is_object()
                }) {
                    Ok(crate::params::StaticExportOutcome::Evaluated(Value::Object(m))) => {
                        store_meta(path, name, Some(m));
                        None
                    }
                    Ok(crate::params::StaticExportOutcome::Evaluated(_)) => {
                        store_meta(path, name, None);
                        None
                    }
                    Ok(crate::params::StaticExportOutcome::NeedsJs(slice)) => {
                        Some((path.clone(), *name, slice))
                    }
                    Err(_) => {
                        store_meta(path, name, None);
                        None
                    }
                }
            })
            .collect();
        let d_step1 = t_step1.elapsed();
        let pending_count = pending_js.len();

        // Step 2: Evaluate all remaining static exports in ONE QuickJS runtime.
        let t_step2 = std::time::Instant::now();
        let mut batch_ok = 0usize;
        let mut batch_err_sample: Option<String> = None;
        let mut fallback_count = 0usize;
        let mut d_fallback = std::time::Duration::ZERO;
        if !pending_js.is_empty() {
            let script = ScriptEnv {
                resolver: Some(std::sync::Arc::new(tiers.resolver().clone())),
                env: cfg.script_env.clone().into_iter().collect(),
                node: Some((cfg.root.clone(), cfg.runtime_dist.clone())),
                modules: modules.clone(),
            };
            let batch_refs: Vec<crate::params::BatchEvalItem<'_>> = pending_js
                .iter()
                .map(|(p, n, s)| crate::params::BatchEvalItem {
                    page: p.as_path(),
                    name: n,
                    args: None,
                    slice: s.as_ref(),
                })
                .collect();
            match crate::params::batch_script_eval(&batch_refs, hosts, &script, &cfg.root) {
                Ok(results) => {
                    let mut fallbacks: Vec<(PathBuf, &'static str)> = Vec::new();
                    for ((path, name, slice), res) in pending_js.into_iter().zip(results) {
                        match res {
                            Ok(Value::Object(m)) => {
                                batch_ok += 1;
                                store_meta(&path, name, Some(m));
                            }
                            Ok(_) => {
                                batch_ok += 1;
                                store_meta(&path, name, None);
                            }
                            Err(e) if crate::node_eval::needs_node(&e) || slice.is_some() => {
                                if batch_err_sample.is_none() {
                                    batch_err_sample =
                                        Some(format!("{}:{name}: {e}", path.display()));
                                }
                                fallbacks.push((path, name));
                            }
                            Err(e) => {
                                if batch_err_sample.is_none() {
                                    batch_err_sample =
                                        Some(format!("{}:{name}: {e}", path.display()));
                                }
                                store_meta(&path, name, None);
                            }
                        }
                    }
                    fallback_count = fallbacks.len();
                    if !fallbacks.is_empty() {
                        let tf = std::time::Instant::now();
                        fallbacks.par_iter().for_each(|(path, name)| {
                            let ev = Evaluation {
                                page: path,
                                tiers,
                                compiler,
                                hosts,
                                script: &script,
                            };
                            let v = match ev.export(name, None, &|v| v.is_object()) {
                                Ok(Value::Object(m)) => Some(m),
                                _ => None,
                            };
                            store_meta(path, name, v);
                        });
                        d_fallback = tf.elapsed();
                    }
                }
                Err(e) => {
                    batch_err_sample = Some(format!("BATCH_ERR: {e}"));
                }
            }
        }
        let d_step2 = t_step2.elapsed();
        if prof_meta {
            krate_diag::errln!(
                "  [meta_batch] total={total_to_eval} static_ok={} pending_js={pending_count} (step1={d_step1:.1?}) batch_ok={batch_ok} fallbacks={fallback_count} (step2={d_step2:.1?}, fallback={d_fallback:.1?}) sample_err={:?}",
                total_to_eval - pending_count,
                batch_err_sample,
            );
        }
    }

    // Step 2b: Batch SSG `generateMetadata` calls across all cache-miss pages
    // whose layouts only have static metadata (already populated in Step 1/2).
    // This evaluates e.g. 20+ `generateStaticParams` routes of one dynamic
    // page in a single QuickJS runtime instead of 20+ separate runtimes.
    let t_step2b = std::time::Instant::now();
    let mut precomputed_gen: BTreeMap<usize, Option<Map<String, Value>>> = BTreeMap::new();
    {
        struct GenTask {
            page_idx: usize,
            path: PathBuf,
            args: String,
        }
        let mut gen_tasks: Vec<GenTask> = Vec::new();
        for (page_idx, (c, &is_hit)) in compiled.iter().zip(hit_flags).enumerate() {
            if is_hit || c.per_request || c.page.route.contains('[') {
                continue;
            }
            let segs = segments(&c.page, files);
            let seg_flags: Vec<MetadataExportFlags> = segs
                .iter()
                .map(|s| s.module.map(flags_of).unwrap_or_default())
                .collect();
            // Only batch when the page itself has `generateMetadata` and no
            // ancestor layout does (layout `generateMetadata` is rare and
            // handled directly in Step 3).
            let Some((last_seg, last_flags)) = segs.last().zip(seg_flags.last()) else {
                continue;
            };
            if !last_flags.generate_metadata
                || seg_flags[..seg_flags.len() - 1]
                    .iter()
                    .any(|f| f.generate_metadata)
            {
                continue;
            }
            let Some(page_path) = last_seg.module else {
                continue;
            };
            let params = c
                .page
                .props
                .as_deref()
                .and_then(|p| serde_json::from_str::<Value>(p).ok())
                .and_then(|p| p.get("params").cloned())
                .unwrap_or_else(|| serde_json::json!({}));
            // Compute the parent merged metadata from the already-cached layouts.
            let mut parent_acc = Merged::default();
            for (seg, f) in segs[..segs.len() - 1].iter().zip(&seg_flags) {
                let mut own = None;
                if let Some(p) = seg.module
                    && f.metadata
                {
                    let key = format!("{}\0metadata", p.to_string_lossy());
                    if let Some(m) = compiler
                        .metadata
                        .lock()
                        .expect("metadata")
                        .get(&key)
                        .and_then(|cell| cell.get())
                        .and_then(|opt| opt.clone())
                    {
                        parent_acc.merge(&m);
                        own = Some(m);
                    }
                }
                if let Some(fl) = seg.files {
                    parent_acc.merge_files(&fill_params(fl, &params), own.as_ref());
                }
            }
            let args = format!(
                "{{ params: {}, searchParams: {{}} }}, Promise.resolve({})",
                serde_json::to_string(&params).unwrap_or_else(|_| "{}".into()),
                serde_json::to_string(&parent_acc.md).unwrap_or_else(|_| "{}".into())
            );
            gen_tasks.push(GenTask {
                page_idx,
                path: page_path.to_path_buf(),
                args,
            });
        }
        if !gen_tasks.is_empty() {
            // Slice each unique `generateMetadata` file once.
            let unique_paths: std::collections::BTreeSet<PathBuf> =
                gen_tasks.iter().map(|t| t.path.clone()).collect();
            let slices: BTreeMap<PathBuf, Option<crate::slice::ModuleSlice>> = unique_paths
                .into_iter()
                .map(|p| {
                    let s = compiler
                        .read(&p.to_string_lossy())
                        .ok()
                        .map(|src| compiler.prepare(&p.to_string_lossy(), src))
                        .and_then(|src| {
                            crate::slice::slice_module(&p, &src, &["generateMetadata"])
                        });
                    (p, s)
                })
                .collect();
            let script = ScriptEnv {
                resolver: Some(std::sync::Arc::new(tiers.resolver().clone())),
                env: cfg.script_env.clone().into_iter().collect(),
                node: Some((cfg.root.clone(), cfg.runtime_dist.clone())),
                modules: modules.clone(),
            };
            let batch_refs: Vec<crate::params::BatchEvalItem<'_>> = gen_tasks
                .iter()
                .map(|t| crate::params::BatchEvalItem {
                    page: t.path.as_path(),
                    name: "generateMetadata",
                    args: Some(t.args.as_str()),
                    slice: slices.get(&t.path).and_then(|s| s.as_ref()),
                })
                .collect();
            let gen_total = gen_tasks.len();
            let mut gen_ok = 0usize;
            if let Ok(results) =
                crate::params::batch_script_eval(&batch_refs, hosts, &script, &cfg.root)
            {
                for (task, res) in gen_tasks.into_iter().zip(results) {
                    match res {
                        Ok(Value::Object(m)) => {
                            gen_ok += 1;
                            precomputed_gen.insert(task.page_idx, Some(m));
                        }
                        Ok(_) => {
                            gen_ok += 1;
                            precomputed_gen.insert(task.page_idx, None);
                        }
                        Err(e)
                            if crate::node_eval::needs_node(&e)
                                || slices.get(&task.path).is_some_and(|s| s.is_some()) =>
                        {
                            // Leave absent from `precomputed_gen` so Step 3 falls
                            // back to single-item `Evaluation::export` (e.g. Node).
                        }
                        Err(_) => {
                            precomputed_gen.insert(task.page_idx, None);
                        }
                    }
                }
            }
            if prof_meta {
                krate_diag::errln!(
                    "  [meta_gen_batch] total={gen_total} ok={gen_ok} ({:.1?})",
                    t_step2b.elapsed()
                );
            }
        }
    }

    // Step 3: Merge per-page metadata chains and splice into `heads` / `head`.
    compiled
        .par_iter_mut()
        .enumerate()
        .zip(hit_flags.par_iter())
        .for_each(|((page_idx, c), &is_hit)| {
            if is_hit {
                return;
            }
            let params = c
                .page
                .props
                .as_deref()
                .and_then(|p| serde_json::from_str::<Value>(p).ok())
                .and_then(|p| p.get("params").cloned())
                .unwrap_or_else(|| serde_json::json!({}));
            if let Some(meta) = head_part_with_flags(
                &c.page,
                &flags_of,
                c.per_request,
                &params,
                precomputed_gen.get(&page_idx),
                files,
                tiers,
                compiler,
                hosts,
                &cfg.script_env,
                Some((cfg.root.clone(), cfg.runtime_dist.clone())),
            ) {
                c.heads.insert(c.heads.len().min(1), meta);
                c.head = c.heads.concat();
            }
        });
}

/// The head tags of a page's metadata, or None when nothing in its chain
/// has any. `params` are the route's params.
#[allow(clippy::too_many_arguments)]
fn head_part_with_flags(
    page: &Page,
    flags_of: &dyn Fn(&Path) -> MetadataExportFlags,
    per_request: bool,
    params: &Value,
    precomputed_page_gen: Option<&Option<Map<String, Value>>>,
    files: Option<&MetaFiles>,
    tiers: &TierAnalyzer,
    compiler: &ClientCompiler,
    hosts: Option<&dyn crate::sources::HostProvider>,
    env: &BTreeMap<String, String>,
    node: Option<(PathBuf, PathBuf)>,
) -> Option<String> {
    let segs = segments(page, files);
    let flags_list: Vec<MetadataExportFlags> = segs
        .iter()
        .map(|seg| seg.module.map(flags_of).unwrap_or_default())
        .collect();
    // Matches Go's pageMetadataHeadFor: a per-request page (SSR/ISR or an
    // unexpanded dynamic route) whose chain exports `generateMetadata`
    // resolves its metadata chain per request on the server, not at build time.
    // A fallback template keeps what generateMetadata writes with the
    // placeholders, when it does no more than that.
    let generates = flags_list.iter().any(|f| f.generate_metadata);
    let skip_dynamic_meta = per_request || page.route.contains('[');
    let template = (skip_dynamic_meta && generates && !per_request)
        .then(|| crate::app::page_route(page))
        .flatten()
        .filter(krate_ir::PageRoute::is_template);
    if skip_dynamic_meta && generates && template.is_none() {
        return None;
    }
    let last_idx = segs.len().saturating_sub(1);
    let mut script: Option<ScriptEnv> = None;
    let mut acc = Merged::default();
    let mut any = false;
    for (i, (seg, flags)) in segs.into_iter().zip(flags_list).enumerate() {
        let mut own = None;
        if let Some(path) = seg.module
            && flags.any()
        {
            let pre_gen = (i == last_idx && flags.generate_metadata)
                .then_some(precomputed_page_gen)
                .flatten();
            let filled = match &template {
                Some(route) if flags.generate_metadata => Some(crate::params::template_metadata(
                    path, route, params, &acc.md, tiers, compiler, hosts,
                )?),
                _ => None,
            };
            let pre_gen = filled.is_some().then_some(&filled).or(pre_gen);
            let (m, viewport) = if let Some(pre) = pre_gen {
                let vp = if flags.viewport {
                    let script = script.get_or_insert_with(|| ScriptEnv {
                        resolver: Some(std::sync::Arc::new(tiers.resolver().clone())),
                        env: env.clone().into_iter().collect(),
                        node: node.clone(),
                        modules: Default::default(),
                    });
                    evaluate(
                        path,
                        MetadataExportFlags {
                            generate_metadata: false,
                            metadata: false,
                            viewport: true,
                        },
                        params,
                        &acc.md,
                        tiers,
                        compiler,
                        hosts,
                        script,
                    )
                    .1
                } else {
                    None
                };
                (pre.clone(), vp)
            } else {
                let script = script.get_or_insert_with(|| ScriptEnv {
                    resolver: Some(std::sync::Arc::new(tiers.resolver().clone())),
                    env: env.clone().into_iter().collect(),
                    node: node.clone(),
                    modules: Default::default(),
                });
                evaluate(path, flags, params, &acc.md, tiers, compiler, hosts, script)
            };
            if let Some(m) = &m {
                // A layout's title template applies to child segments.
                // Its sibling index belongs to the layout's own segment.
                let same_segment = page.source.file_stem().is_some_and(|s| s == "index")
                    && page.layouts.last().is_some_and(|p| p == path)
                    && path.parent() == page.source.parent();
                if same_segment {
                    // The enclosing segment still formats this layout's
                    // own title. Suppress only the newly declared template.
                    let inherited = acc.title_template.clone();
                    acc.merge(m);
                    acc.title_template = inherited;
                } else {
                    acc.merge(m);
                }
                any = true;
            }
            if let Some(v) = viewport {
                acc.merge_viewport(&v);
                any = true;
            }
            own = m;
        }
        if let Some(f) = seg.files {
            acc.merge_files(&fill_params(f, params), own.as_ref());
            any = true;
        }
    }
    if !any {
        return None;
    }
    acc.feed_twitter();
    if template.is_some() {
        let html = render(&acc.md, &acc.templates(), Some(&template_path(&page.route)));
        return Some(crate::app::mark_url_placeholders(&html));
    }
    let pathname = &page.route;
    Some(render(&acc.md, &acc.templates(), Some(pathname)))
}

/// A route's pattern with the placeholders of its params.
fn template_path(route: &str) -> String {
    let segment = |s: &str| match crate::app::route_param(s) {
        Some((name, _)) => format!("{}{name}__", krate_ir::PARAM_PLACEHOLDER),
        None => s.to_owned(),
    };
    route.split('/').map(segment).collect::<Vec<_>>().join("/")
}

/// Whether a fallback template's `generateMetadata` (its own or a layout's)
/// is right only with the request's params.
pub(crate) fn template_needs_request(
    page: &Page,
    tiers: &TierAnalyzer,
    compiler: &ClientCompiler,
    hosts: Option<&dyn crate::sources::HostProvider>,
    cfg: &crate::app::AppConfig,
) -> bool {
    let flags_of = |path: &Path| {
        let name = path.to_string_lossy();
        let Ok(source) = compiler.read(&name) else {
            return MetadataExportFlags::default();
        };
        krate_frontend::graph::parse_module(&name, &compiler.prepare(&name, source))
            .map(|info| MetadataExportFlags::from_info(&info))
            .unwrap_or_default()
    };
    if !segments(page, None)
        .iter()
        .any(|s| s.module.is_some_and(|m| flags_of(m).generate_metadata))
    {
        return false;
    }
    let params = page
        .props
        .as_deref()
        .and_then(|p| serde_json::from_str::<Value>(p).ok())
        .and_then(|p| p.get("params").cloned())
        .unwrap_or_else(|| serde_json::json!({}));
    head_part_with_flags(
        page,
        &flags_of,
        false,
        &params,
        None,
        None,
        tiers,
        compiler,
        hosts,
        &cfg.script_env,
        Some((cfg.root.clone(), cfg.runtime_dist.clone())),
    )
    .is_none()
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct MetadataExportFlags {
    generate_metadata: bool,
    metadata: bool,
    viewport: bool,
}

impl MetadataExportFlags {
    fn any(self) -> bool {
        self.generate_metadata || self.metadata || self.viewport
    }

    fn from_info(info: &krate_frontend::graph::ModuleInfo) -> Self {
        let reexport_all = info.imports.iter().any(|r| {
            r.kind == krate_frontend::graph::ImportKind::ReexportAll && !r.type_only && !r.elided
        });
        if reexport_all {
            return Self {
                generate_metadata: true,
                metadata: true,
                viewport: true,
            };
        }
        let has = |name: &str| info.exports.names.iter().any(|n| n == name);
        Self {
            generate_metadata: has("generateMetadata"),
            metadata: has("metadata"),
            viewport: has("viewport"),
        }
    }
}

/// A module's metadata (its `metadata`, or what `generateMetadata`
/// returns given the params and its parents' merged metadata) and its
/// static `viewport`.
#[allow(clippy::too_many_arguments)]
fn evaluate(
    path: &Path,
    flags: MetadataExportFlags,
    params: &Value,
    parent: &Map<String, Value>,
    tiers: &TierAnalyzer,
    compiler: &ClientCompiler,
    hosts: Option<&dyn crate::sources::HostProvider>,
    script: &ScriptEnv,
) -> (Option<Map<String, Value>>, Option<Map<String, Value>>) {
    let ev = Evaluation {
        page: path,
        tiers,
        compiler,
        hosts,
        script,
    };
    let object = |name: &str, args: Option<&str>| match ev.export(name, args, &|v| v.is_object()) {
        Ok(Value::Object(m)) => Some(m),
        _ => None,
    };
    let cached = |name: &str| {
        let key = format!("{}\0{name}", path.to_string_lossy());
        let cell = compiler
            .metadata
            .lock()
            .expect("metadata")
            .entry(key)
            .or_default()
            .clone();
        cell.get_or_init(|| object(name, None)).clone()
    };
    let metadata = if flags.generate_metadata {
        let args = format!(
            "{{ params: {}, searchParams: {{}} }}, Promise.resolve({})",
            serde_json::to_string(params).unwrap_or_else(|_| "{}".into()),
            serde_json::to_string(parent).unwrap_or_else(|_| "{}".into())
        );
        object("generateMetadata", Some(&args))
    } else if flags.metadata {
        cached("metadata")
    } else {
        None
    };
    let viewport = flags.viewport.then(|| cached("viewport")).flatten();
    (metadata, viewport)
}

/// The keys a segment's metadata sets, in the runtime's order.
const MERGE_KEYS: &[&str] = &[
    "title",
    "description",
    "applicationName",
    "authors",
    "generator",
    "keywords",
    "referrer",
    "creator",
    "publisher",
    "robots",
    "alternates",
    "openGraph",
    "twitter",
    "icons",
    "manifest",
    "themeColor",
    "viewport",
    "colorScheme",
    "verification",
    "appleWebApp",
    "formatDetection",
    "category",
    "itunes",
    "appLinks",
    "archives",
    "assets",
    "bookmarks",
    "other",
];

/// The title templates of `openGraph.title` and `twitter.title`.
#[derive(Debug, Default, Clone)]
pub(crate) struct Templates {
    open_graph: Option<String>,
    twitter: Option<String>,
}

#[derive(Debug, Default)]
struct Merged {
    md: Map<String, Value>,
    title_template: Option<String>,
    og_template: Option<String>,
    tw_template: Option<String>,
    /// The openGraph.images an opengraph-image file set, which feed
    /// twitter when nothing else does.
    og_file_images: Option<Value>,
}

fn template_of(v: &Value) -> Option<String> {
    v.get("title")?.get("template")?.as_str().map(str::to_owned)
}

impl Merged {
    fn templates(&self) -> Templates {
        Templates {
            open_graph: self.og_template.clone(),
            twitter: self.tw_template.clone(),
        }
    }

    fn merge(&mut self, next: &Map<String, Value>) {
        if let Some(base) = next.get("metadataBase") {
            self.md.insert("metadataBase".into(), base.clone());
        }
        for key in MERGE_KEYS {
            let Some(value) = next.get(*key) else {
                continue;
            };
            match *key {
                "title" => match value {
                    Value::String(t) => {
                        let t = match &self.title_template {
                            Some(tpl) => tpl.replacen("%s", t, 1),
                            None => t.clone(),
                        };
                        self.md.insert("title".into(), Value::String(t));
                    }
                    Value::Object(o) => {
                        if let Some(tpl) = o.get("template").and_then(Value::as_str) {
                            self.title_template = Some(tpl.to_owned());
                        }
                        if let Some(t) = o.get("absolute").or_else(|| o.get("default")) {
                            self.md.insert("title".into(), t.clone());
                        }
                    }
                    other => {
                        self.md.insert("title".into(), other.clone());
                    }
                },
                k => {
                    if let Some(tpl) = template_of(value) {
                        if k == "openGraph" {
                            self.og_template = Some(tpl);
                        } else if k == "twitter" {
                            self.tw_template = Some(tpl);
                        }
                    }
                    self.md.insert(k.into(), value.clone());
                }
            }
        }
    }

    /// A static `viewport` export: it sets only the keys it names over the
    /// parents' viewport and the defaults; themeColor and colorScheme
    /// become their own keys.
    fn merge_viewport(&mut self, v: &Map<String, Value>) {
        let mut rest = v.clone();
        let theme = rest.remove("themeColor");
        let scheme = rest.remove("colorScheme");
        let mut next = Map::new();
        if !rest.is_empty() {
            let mut merged = match self.md.get("viewport") {
                Some(Value::Object(prev)) => prev.clone(),
                _ => serde_json::json!({"width": "device-width", "initialScale": 1})
                    .as_object()
                    .cloned()
                    .unwrap_or_default(),
            };
            merged.extend(rest);
            next.insert("viewport".into(), Value::Object(merged));
        }
        if let Some(t) = theme {
            next.insert("themeColor".into(), t);
        }
        if let Some(c) = scheme {
            next.insert("colorScheme".into(), c);
        }
        self.merge(&next);
    }

    /// A file convention fills the fields the segment's own metadata left
    /// out.
    fn merge_files(&mut self, files: &Map<String, Value>, own: Option<&Map<String, Value>>) {
        let own_has = |k: &str, sub: Option<&str>| {
            own.and_then(|o| o.get(k)).is_some_and(|v| match sub {
                Some(s) => v.get(s).is_some(),
                None => true,
            })
        };
        if let Some(images) = files.get("openGraph").and_then(|o| o.get("images"))
            && !own_has("openGraph", Some("images"))
        {
            let mut og = match self.md.get("openGraph") {
                Some(Value::Object(o)) => o.clone(),
                _ => Map::new(),
            };
            og.insert("images".into(), images.clone());
            self.md.insert("openGraph".into(), Value::Object(og));
            self.og_file_images = Some(images.clone());
        }
        if let Some(images) = files.get("twitter").and_then(|o| o.get("images"))
            && !own_has("twitter", Some("images"))
        {
            let mut tw = Map::new();
            tw.insert("card".into(), "summary_large_image".into());
            if let Some(Value::Object(o)) = self.md.get("twitter") {
                tw.extend(o.clone());
            }
            tw.insert("images".into(), images.clone());
            self.md.insert("twitter".into(), Value::Object(tw));
        }
        for k in ["icons", "manifest"] {
            if let Some(v) = files.get(k)
                && !own_has(k, None)
            {
                self.md.insert(k.into(), v.clone());
            }
        }
    }

    /// An opengraph-image file with no twitter image anywhere also feeds
    /// twitter: a large card with the same image.
    fn feed_twitter(&mut self) {
        let Some(images) = &self.og_file_images else {
            return;
        };
        let og_is_file = self.md.get("openGraph").and_then(|o| o.get("images")) == Some(images);
        let tw = self.md.get("twitter");
        if !og_is_file || tw.and_then(|t| t.get("images")).is_some() {
            return;
        }
        let mut out = Map::new();
        out.insert("card".into(), "summary_large_image".into());
        if let Some(Value::Object(o)) = tw {
            out.extend(o.clone());
        }
        out.insert("images".into(), images.clone());
        self.md.insert("twitter".into(), Value::Object(out));
    }
}

/// Fills `[param]`, `[...param]` and `[[...param]]` placeholders in the
/// image URLs of a file convention's metadata.
fn fill_params(files: &Map<String, Value>, params: &Value) -> Map<String, Value> {
    let fill = |url: &str| -> String {
        let mut out = String::new();
        let mut rest = url;
        while let Some(open) = rest.find('[') {
            let Some(close) = rest[open..].find(']').map(|c| open + c) else {
                break;
            };
            let mut end = close + 1;
            if rest[open..].starts_with("[[") && rest[end..].starts_with(']') {
                end += 1;
            }
            let name = rest[open..end]
                .trim_matches(['[', ']'])
                .trim_start_matches("...");
            let head = &rest[..open];
            out.push_str(head.strip_suffix('/').unwrap_or(head));
            match params.get(name) {
                Some(Value::String(v)) if !v.is_empty() => {
                    out.push('/');
                    out.push_str(v);
                }
                Some(Value::Array(a)) if !a.is_empty() => {
                    let parts: Vec<&str> = a.iter().filter_map(Value::as_str).collect();
                    out.push('/');
                    out.push_str(&parts.join("/"));
                }
                _ => {}
            }
            rest = &rest[end..];
        }
        out.push_str(rest);
        out
    };
    let fix = |images: &Value| -> Value {
        match images {
            Value::Array(a) => Value::Array(
                a.iter()
                    .map(|i| match i.get("url").and_then(Value::as_str) {
                        Some(u) => {
                            let mut o = i.as_object().cloned().unwrap_or_default();
                            o.insert("url".into(), Value::String(fill(u)));
                            Value::Object(o)
                        }
                        None => i.clone(),
                    })
                    .collect(),
            ),
            other => other.clone(),
        }
    };
    let mut out = files.clone();
    for k in ["openGraph", "twitter"] {
        if let Some(Value::Object(o)) = files.get(k) {
            let mut o = o.clone();
            if let Some(images) = o.get("images").map(fix) {
                o.insert("images".into(), images);
            }
            out.insert(k.into(), Value::Object(o));
        }
    }
    out
}

// Rendering

/// `String(value)` of JavaScript for a JSON value; None for null.
fn js_string(v: &Value) -> Option<String> {
    Some(match v {
        Value::Null => return None,
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => match n.as_f64() {
            Some(f) if f.fract() == 0.0 && f.abs() < 1e21 && !n.is_i64() && !n.is_u64() => {
                format!("{}", f as i64)
            }
            _ => n.to_string(),
        },
        Value::Array(a) => a
            .iter()
            .map(|x| js_string(x).unwrap_or_default())
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".into(),
    })
}

fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c => out.push(c),
        }
    }
    out
}

fn to_array(v: Option<&Value>) -> Vec<&Value> {
    match v {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(a)) => a.iter().collect(),
        Some(v) => vec![v],
    }
}

fn str_of(v: Option<&Value>) -> Option<&str> {
    v.and_then(Value::as_str)
}

/// What relative URLs resolve against: metadataBase and the page's path.
struct UrlBase<'a> {
    base: Option<String>,
    pathname: Option<&'a str>,
}

/// Resolves "./x" against a page path, as path.posix.resolve does.
fn join_pathname(pathname: Option<&str>, rel: &str) -> String {
    let p = pathname.unwrap_or("/");
    let p = p.split(['?', '#']).next().unwrap_or("");
    let mut out: Vec<&str> = Vec::new();
    for seg in p.split('/').chain(rel.split('/')) {
        match seg {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            s => out.push(s),
        }
    }
    format!("/{}", out.join("/"))
}

/// The origin and path of an absolute URL.
fn split_url(u: &str) -> Option<(&str, &str)> {
    let scheme_end = u.find("://")?;
    let after = &u[scheme_end + 3..];
    let host_end = after.find(['/', '?', '#']).unwrap_or(after.len());
    if after[..host_end].is_empty() {
        return None;
    }
    let origin = &u[..scheme_end + 3 + host_end];
    let path = after[host_end..].split(['?', '#']).next().unwrap_or("");
    Some((origin, if path.is_empty() { "/" } else { path }))
}

fn has_scheme(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && s.find(':').is_some_and(|i| {
            s[1..i]
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
        })
}

/// Resolves a URL field against metadataBase (its path is a prefix).
/// Absolute URLs stay as they are.
fn resolve_url(v: Option<&Value>, ctx: &UrlBase<'_>) -> String {
    let Some(mut s) = v.and_then(js_string).filter(|s| !s.is_empty()) else {
        return String::new();
    };
    if s.starts_with("./") {
        s = join_pathname(ctx.pathname, &s);
    }
    let Some(base) = ctx.base.as_deref() else {
        return s;
    };
    if has_scheme(&s) || s.starts_with("//") {
        return s;
    }
    let Some((origin, path)) = split_url(base) else {
        return s;
    };
    let prefix = path.trim_end_matches('/');
    let path = if s.starts_with('/') {
        s
    } else {
        format!("/{s}")
    };
    // A convention image URL already carries the site base path.
    if !prefix.is_empty() && (path == prefix || path.starts_with(&format!("{prefix}/"))) {
        return format!("{origin}{path}");
    }
    format!("{origin}{prefix}{path}")
}

struct Tags(Vec<String>);

impl Tags {
    fn meta(&mut self, attr: &str, key: &str, content: Option<&Value>) {
        if let Some(c) = content.and_then(js_string).filter(|c| !c.is_empty()) {
            self.0.push(format!(
                "<meta {attr}=\"{}\" content=\"{}\">",
                esc(key),
                esc(&c)
            ));
        }
    }

    fn meta_str(&mut self, attr: &str, key: &str, content: &str) {
        self.meta(attr, key, Some(&Value::String(content.to_owned())));
    }

    fn link(&mut self, attrs: &[(&str, Option<String>)]) {
        let parts: Vec<String> = attrs
            .iter()
            .filter_map(|(k, v)| {
                v.as_deref()
                    .filter(|v| !v.is_empty())
                    .map(|v| format!("{k}=\"{}\"", esc(v)))
            })
            .collect();
        self.0.push(format!("<link {}>", parts.join(" ")));
    }
}

fn viewport_string(v: &Map<String, Value>) -> String {
    let mut parts = Vec::new();
    let mut add = |k: &str, val: Option<&Value>| {
        if let Some(s) = val.and_then(js_string).filter(|s| !s.is_empty()) {
            parts.push(format!("{k}={s}"));
        }
    };
    add("width", v.get("width"));
    add("height", v.get("height"));
    add("initial-scale", v.get("initialScale"));
    add("minimum-scale", v.get("minimumScale"));
    add("maximum-scale", v.get("maximumScale"));
    if let Some(u) = v.get("userScalable").and_then(Value::as_bool) {
        parts.push(format!("user-scalable={}", if u { "yes" } else { "no" }));
    }
    let mut add = |k: &str, val: Option<&Value>| {
        if let Some(s) = val.and_then(js_string).filter(|s| !s.is_empty()) {
            parts.push(format!("{k}={s}"));
        }
    };
    add("viewport-fit", v.get("viewportFit"));
    add("interactive-widget", v.get("interactiveWidget"));
    parts.join(", ")
}

/// Robots directives after index and follow, in Next.js's order.
const ROBOTS_KEYS: &[&str] = &[
    "noarchive",
    "nosnippet",
    "noimageindex",
    "nocache",
    "notranslate",
    "indexifembedded",
    "nositelinksearchbox",
    "unavailable_after",
    "max-video-preview",
    "max-image-preview",
    "max-snippet",
];

fn robots_string(r: &Value) -> String {
    let Some(o) = r.as_object() else {
        return js_string(r).unwrap_or_default();
    };
    let mut o = o.clone();
    for (alias, key) in [
        ("maxSnippet", "max-snippet"),
        ("maxImagePreview", "max-image-preview"),
        ("maxVideoPreview", "max-video-preview"),
    ] {
        if o.get(key).is_none_or(Value::is_null)
            && let Some(v) = o.get(alias).cloned()
        {
            o.insert(key.into(), v);
        }
    }
    let mut out = Vec::new();
    let truthy = |v: Option<&Value>| match v {
        Some(Value::Bool(b)) => *b,
        Some(Value::Null) | None => false,
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Number(n)) => n.as_f64() != Some(0.0),
        Some(_) => true,
    };
    for (k, yes, no) in [
        ("index", "index", "noindex"),
        ("follow", "follow", "nofollow"),
    ] {
        if truthy(o.get(k)) {
            out.push(yes.to_owned());
        } else if o.get(k).is_some_and(Value::is_boolean) {
            out.push(no.to_owned());
        }
    }
    for key in ROBOTS_KEYS {
        match o.get(*key) {
            None | Some(Value::Null) | Some(Value::Bool(false)) => {}
            Some(Value::Bool(true)) => out.push((*key).to_owned()),
            Some(v) => out.push(format!("{key}:{}", js_string(v).unwrap_or_default())),
        }
    }
    out.join(", ")
}

/// Image objects with their URLs resolved.
fn image_list(images: Option<&Value>, base: &UrlBase<'_>) -> Vec<Map<String, Value>> {
    to_array(images)
        .into_iter()
        .map(|img| {
            let mut o = match img {
                Value::Object(o) => o.clone(),
                other => {
                    let mut m = Map::new();
                    m.insert("url".into(), other.clone());
                    m
                }
            };
            let url = resolve_url(o.get("url"), base);
            o.insert("url".into(), Value::String(url));
            if o.get("secureUrl")
                .and_then(js_string)
                .is_some_and(|s| !s.is_empty())
            {
                let s = resolve_url(o.get("secureUrl"), base);
                o.insert("secureUrl".into(), Value::String(s));
            }
            o
        })
        .collect()
}

fn title_of(t: Option<&Value>, template: Option<&str>) -> String {
    match t {
        Some(Value::String(s)) => match template {
            Some(tpl) => tpl.replacen("%s", s, 1),
            None => s.clone(),
        },
        Some(Value::Object(o)) => o
            .get("absolute")
            .or_else(|| o.get("default"))
            .and_then(js_string)
            .unwrap_or_default(),
        _ => String::new(),
    }
}

/// The head tags of resolved metadata, one per line (the runtime's
/// renderMetadataTags).
pub(crate) fn render(
    md: &Map<String, Value>,
    templates: &Templates,
    pathname: Option<&str>,
) -> String {
    let base = UrlBase {
        base: md
            .get("metadataBase")
            .and_then(js_string)
            .filter(|s| !s.is_empty()),
        pathname,
    };
    let mut t = Tags(Vec::new());
    if let Some(title) = str_of(md.get("title")).filter(|s| !s.is_empty()) {
        let text = esc(title).replace("&quot;", "\"");
        t.0.push(format!("<title>{text}</title>"));
    }
    t.meta("name", "description", md.get("description"));
    t.meta("name", "application-name", md.get("applicationName"));
    for a in to_array(md.get("authors")) {
        if let Some(name) = a
            .get("name")
            .filter(|n| js_string(n).is_some_and(|s| !s.is_empty()))
        {
            t.meta("name", "author", Some(name));
        }
        if a.get("url")
            .and_then(js_string)
            .is_some_and(|s| !s.is_empty())
        {
            t.link(&[
                ("rel", Some("author".into())),
                ("href", Some(resolve_url(a.get("url"), &base))),
            ]);
        }
    }
    t.meta("name", "generator", md.get("generator"));
    if md.get("keywords").is_some_and(|k| !k.is_null()) {
        let words: Vec<String> = to_array(md.get("keywords"))
            .into_iter()
            .map(|k| js_string(k).unwrap_or_default())
            .collect();
        t.meta_str("name", "keywords", &words.join(","));
    }
    t.meta("name", "referrer", md.get("referrer"));
    match md.get("themeColor") {
        Some(Value::String(c)) => t.meta_str("name", "theme-color", c),
        Some(Value::Array(list)) => {
            for c in list {
                let color = c.get("color").and_then(js_string).unwrap_or_default();
                let media = c
                    .get("media")
                    .and_then(js_string)
                    .filter(|m| !m.is_empty())
                    .map(|m| format!(" media=\"{}\"", esc(&m)))
                    .unwrap_or_default();
                t.0.push(format!(
                    "<meta name=\"theme-color\" content=\"{}\"{media}>",
                    esc(&color)
                ));
            }
        }
        _ => {}
    }
    t.meta("name", "color-scheme", md.get("colorScheme"));
    match md.get("viewport") {
        Some(Value::Object(v)) => t.meta_str("name", "viewport", &viewport_string(v)),
        Some(v @ Value::String(_)) => t.meta("name", "viewport", Some(v)),
        _ => {}
    }
    t.meta("name", "creator", md.get("creator"));
    t.meta("name", "publisher", md.get("publisher"));
    if let Some(r) = md
        .get("robots")
        .filter(|r| !r.is_null() && r.as_str() != Some(""))
    {
        t.meta_str("name", "robots", &robots_string(r));
        if let Some(g) = r.get("googleBot").filter(|g| !g.is_null()) {
            t.meta_str("name", "googlebot", &robots_string(g));
        }
    }
    if md
        .get("manifest")
        .and_then(js_string)
        .is_some_and(|s| !s.is_empty())
    {
        t.link(&[
            ("rel", Some("manifest".into())),
            ("href", Some(resolve_url(md.get("manifest"), &base))),
        ]);
    }
    if let Some(Value::Object(a)) = md.get("alternates") {
        if a.get("canonical")
            .and_then(js_string)
            .is_some_and(|s| !s.is_empty())
        {
            t.link(&[
                ("rel", Some("canonical".into())),
                ("href", Some(resolve_url(a.get("canonical"), &base))),
            ]);
        }
        for (field, attr) in [
            ("languages", "hreflang"),
            ("media", "media"),
            ("types", "type"),
        ] {
            if let Some(Value::Object(m)) = a.get(field) {
                for (k, url) in m {
                    if js_string(url).is_some_and(|s| !s.is_empty()) {
                        t.link(&[
                            ("rel", Some("alternate".into())),
                            (attr, Some(k.clone())),
                            ("href", Some(resolve_url(Some(url), &base))),
                        ]);
                    }
                }
            }
        }
    }
    for rel in ["archives", "assets", "bookmarks"] {
        for u in to_array(md.get(rel)) {
            t.link(&[
                ("rel", Some(rel.into())),
                ("href", Some(resolve_url(Some(u), &base))),
            ]);
        }
    }
    t.meta("name", "category", md.get("category"));
    if let Some(Value::Object(it)) = md.get("itunes") {
        let id = it.get("appId").and_then(js_string).unwrap_or_default();
        let arg = it
            .get("appArgument")
            .and_then(js_string)
            .filter(|a| !a.is_empty())
            .map(|a| format!(", app-argument={a}"))
            .unwrap_or_default();
        t.meta_str("name", "apple-itunes-app", &format!("app-id={id}{arg}"));
    }
    if let Some(icons) = md.get("icons").filter(|i| !i.is_null()) {
        render_icons(icons, &mut t);
    }
    if let Some(Value::Object(v)) = md.get("verification") {
        for (k, name) in [
            ("google", "google-site-verification"),
            ("yahoo", "y_key"),
            ("yandex", "yandex-verification"),
            ("me", "me"),
        ] {
            for x in to_array(v.get(k)) {
                t.meta("name", name, Some(x));
            }
        }
        if let Some(Value::Object(other)) = v.get("other") {
            for (k, vals) in other {
                for x in to_array(Some(vals)) {
                    t.meta("name", k, Some(x));
                }
            }
        }
    }
    match md.get("appleWebApp") {
        Some(Value::Bool(true)) => t.meta_str("name", "mobile-web-app-capable", "yes"),
        Some(Value::Object(w)) => {
            if w.get("capable") != Some(&Value::Bool(false)) {
                t.meta_str("name", "mobile-web-app-capable", "yes");
            }
            t.meta("name", "apple-mobile-web-app-title", w.get("title"));
            t.meta(
                "name",
                "apple-mobile-web-app-status-bar-style",
                w.get("statusBarStyle"),
            );
            for img in to_array(w.get("startupImage")) {
                t.link(&[
                    ("rel", Some("apple-touch-startup-image".into())),
                    ("href", Some(resolve_url(Some(img), &base))),
                ]);
            }
        }
        _ => {}
    }
    if let Some(Value::Object(f)) = md.get("formatDetection") {
        let parts: Vec<String> = ["telephone", "date", "address", "email", "url"]
            .iter()
            .filter(|k| f.get(**k) == Some(&Value::Bool(false)))
            .map(|k| format!("{k}=no"))
            .collect();
        if !parts.is_empty() {
            t.meta_str("name", "format-detection", &parts.join(", "));
        }
    }
    // An openGraph or twitter object without its own title takes the
    // resolved top-level title; twitter takes openGraph's title and
    // description first.
    let top_title = str_of(md.get("title")).unwrap_or("").to_owned();
    let mut og_title = String::new();
    if let Some(Value::Object(og)) = md.get("openGraph") {
        og_title = title_of(og.get("title"), templates.open_graph.as_deref());
        if og_title.is_empty() {
            og_title = top_title.clone();
        }
        render_open_graph(og, &base, &og_title, &mut t);
    }
    if let Some(Value::Object(tw)) = md.get("twitter") {
        let mut title = title_of(tw.get("title"), templates.twitter.as_deref());
        if title.is_empty() {
            title = if og_title.is_empty() {
                top_title.clone()
            } else {
                og_title.clone()
            };
        }
        let description = tw
            .get("description")
            .filter(|d| js_string(d).is_some_and(|s| !s.is_empty()))
            .or_else(|| md.get("openGraph").and_then(|o| o.get("description")));
        render_twitter(tw, &base, &title, description, &mut t);
    }
    if let Some(Value::Object(links)) = md.get("appLinks") {
        for (platform, entries) in links {
            for entry in to_array(Some(entries)) {
                if let Value::Object(e) = entry {
                    for (k, v) in e {
                        t.meta("property", &format!("al:{platform}:{k}"), Some(v));
                    }
                }
            }
        }
    }
    if let Some(Value::Object(other)) = md.get("other") {
        for (k, vals) in other {
            for x in to_array(Some(vals)) {
                t.meta("name", k, Some(x));
            }
        }
    }
    t.0.join("\n")
}

fn render_icons(icons: &Value, t: &mut Tags) {
    let emit = |t: &mut Tags, list: Option<&Value>, rel: &str| {
        for i in to_array(list) {
            let (url, d) = match i {
                Value::Object(o) => (o.get("url"), Some(o)),
                other => (Some(other), None),
            };
            let field = |k: &str| d.and_then(|o| o.get(k)).and_then(js_string);
            t.link(&[
                (
                    "rel",
                    Some(field("rel").filter(|r| !r.is_empty()).unwrap_or(rel.into())),
                ),
                ("href", url.and_then(js_string)),
                ("type", field("type")),
                ("sizes", field("sizes")),
                ("media", field("media")),
                ("color", field("color")),
                ("fetchpriority", field("fetchPriority")),
            ]);
        }
    };
    match icons {
        Value::Object(o) if o.contains_key("url") && !o.contains_key("icon") => {
            emit(t, Some(icons), "icon");
        }
        Value::Object(o) => {
            emit(t, o.get("icon"), "icon");
            emit(t, o.get("shortcut"), "shortcut icon");
            emit(t, o.get("apple"), "apple-touch-icon");
            emit(t, o.get("other"), "icon");
        }
        other => emit(t, Some(other), "icon"),
    }
}

fn render_open_graph(og: &Map<String, Value>, base: &UrlBase<'_>, title: &str, t: &mut Tags) {
    t.meta_str("property", "og:title", title);
    t.meta("property", "og:description", og.get("description"));
    t.meta_str("property", "og:url", &resolve_url(og.get("url"), base));
    t.meta("property", "og:site_name", og.get("siteName"));
    t.meta("property", "og:locale", og.get("locale"));
    for l in to_array(og.get("alternateLocale")) {
        t.meta("property", "og:locale:alternate", Some(l));
    }
    t.meta("property", "og:determiner", og.get("determiner"));
    for img in image_list(og.get("images"), base) {
        t.meta("property", "og:image", img.get("url"));
        t.meta("property", "og:image:secure_url", img.get("secureUrl"));
        t.meta("property", "og:image:type", img.get("type"));
        t.meta("property", "og:image:width", img.get("width"));
        t.meta("property", "og:image:height", img.get("height"));
        t.meta("property", "og:image:alt", img.get("alt"));
    }
    for v in to_array(og.get("videos")) {
        t.meta_str("property", "og:video", &resolve_url(v.get("url"), base));
        t.meta("property", "og:video:type", v.get("type"));
        t.meta("property", "og:video:width", v.get("width"));
        t.meta("property", "og:video:height", v.get("height"));
    }
    for a in to_array(og.get("audio")) {
        t.meta_str("property", "og:audio", &resolve_url(a.get("url"), base));
        t.meta("property", "og:audio:type", a.get("type"));
    }
    t.meta("property", "og:type", og.get("type"));
    match str_of(og.get("type")) {
        Some("article") => {
            t.meta(
                "property",
                "article:published_time",
                og.get("publishedTime"),
            );
            t.meta("property", "article:modified_time", og.get("modifiedTime"));
            t.meta(
                "property",
                "article:expiration_time",
                og.get("expirationTime"),
            );
            for a in to_array(og.get("authors")) {
                t.meta("property", "article:author", Some(a));
            }
            t.meta("property", "article:section", og.get("section"));
            for tag in to_array(og.get("tags")) {
                t.meta("property", "article:tag", Some(tag));
            }
        }
        Some("profile") => {
            t.meta("property", "profile:first_name", og.get("firstName"));
            t.meta("property", "profile:last_name", og.get("lastName"));
            t.meta("property", "profile:username", og.get("username"));
            t.meta("property", "profile:gender", og.get("gender"));
        }
        _ => {}
    }
}

fn render_twitter(
    tw: &Map<String, Value>,
    base: &UrlBase<'_>,
    title: &str,
    description: Option<&Value>,
    t: &mut Tags,
) {
    let images = image_list(tw.get("images"), base);
    let card = str_of(tw.get("card"))
        .filter(|c| !c.is_empty())
        .unwrap_or(if images.is_empty() {
            "summary"
        } else {
            "summary_large_image"
        });
    t.meta_str("name", "twitter:card", card);
    t.meta("name", "twitter:site", tw.get("site"));
    t.meta("name", "twitter:site:id", tw.get("siteId"));
    t.meta("name", "twitter:creator", tw.get("creator"));
    t.meta("name", "twitter:creator:id", tw.get("creatorId"));
    t.meta_str("name", "twitter:title", title);
    t.meta("name", "twitter:description", description);
    for img in &images {
        t.meta("name", "twitter:image", img.get("url"));
        t.meta("name", "twitter:image:alt", img.get("alt"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    fn resolve(chain: &[Value]) -> Merged {
        let mut m = Merged::default();
        for v in chain {
            m.merge(&obj(v.clone()));
        }
        m
    }

    #[test]
    fn titles_take_the_nearest_layout_template() {
        let root =
            json!({"title": {"default": "Home", "template": "%s - Site"}, "description": "root"});
        let docs = json!({"title": {"template": "%s | Docs"}});
        let page = json!({"title": "Intro", "openGraph": {"title": "OG"}});
        let m = resolve(&[root.clone(), docs, page]);
        assert_eq!(m.md["title"], "Intro | Docs");
        assert_eq!(m.md["description"], "root");
        assert_eq!(
            resolve(&[root.clone(), json!({"title": "About"})]).md["title"],
            "About - Site"
        );
        assert_eq!(resolve(std::slice::from_ref(&root)).md["title"], "Home");
        let alone = resolve(&[root, json!({"title": {"absolute": "Alone"}})]);
        assert_eq!(alone.md["title"], "Alone");
    }

    /// The tags of the runtime's renderMetadataTags, in its order.
    #[test]
    fn renders_every_key_as_the_runtime_does() {
        let md = obj(json!({
            "metadataBase": "https://example.com/docs",
            "title": "A & B",
            "description": "d",
            "applicationName": "App",
            "authors": [{"name": "Ann", "url": "/ann"}],
            "keywords": ["x", "y"],
            "themeColor": [{"media": "(prefers-color-scheme: dark)", "color": "#000"}],
            "viewport": {"width": "device-width", "initialScale": 1},
            "robots": {"index": false, "follow": true, "googleBot": {"index": true, "max-snippet": -1}},
            "manifest": "/manifest.webmanifest",
            "alternates": {"canonical": "./", "languages": {"de": "/de"}},
            "icons": {"icon": [{"url": "/icon.png", "sizes": "32x32"}], "apple": "/apple.png"},
            "verification": {"google": "g", "other": {"me": ["a", "b"]}},
            "appleWebApp": {"title": "T", "statusBarStyle": "black"},
            "formatDetection": {"telephone": false},
            "openGraph": {"images": [{"url": "/og.png", "width": 1200, "alt": "Card"}]},
            "twitter": {"site": "@s"},
            "other": {"custom": 1}
        }));
        let html = render(&md, &Templates::default(), Some("/guide/"));
        let lines: Vec<&str> = html.lines().collect();
        assert_eq!(lines[0], "<title>A &amp; B</title>");
        for want in [
            "<meta name=\"application-name\" content=\"App\">",
            "<meta name=\"author\" content=\"Ann\">",
            "<link rel=\"author\" href=\"https://example.com/docs/ann\">",
            "<meta name=\"keywords\" content=\"x,y\">",
            "<meta name=\"theme-color\" content=\"#000\" media=\"(prefers-color-scheme: dark)\">",
            "<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">",
            "<meta name=\"robots\" content=\"noindex, follow\">",
            "<meta name=\"googlebot\" content=\"index, max-snippet:-1\">",
            "<link rel=\"manifest\" href=\"https://example.com/docs/manifest.webmanifest\">",
            "<link rel=\"canonical\" href=\"https://example.com/docs/guide\">",
            "<link rel=\"alternate\" hreflang=\"de\" href=\"https://example.com/docs/de\">",
            "<link rel=\"icon\" href=\"/icon.png\" sizes=\"32x32\">",
            "<link rel=\"apple-touch-icon\" href=\"/apple.png\">",
            "<meta name=\"google-site-verification\" content=\"g\">",
            "<meta name=\"me\" content=\"b\">",
            "<meta name=\"mobile-web-app-capable\" content=\"yes\">",
            "<meta name=\"apple-mobile-web-app-status-bar-style\" content=\"black\">",
            "<meta name=\"format-detection\" content=\"telephone=no\">",
            "<meta property=\"og:title\" content=\"A &amp; B\">",
            "<meta property=\"og:image\" content=\"https://example.com/docs/og.png\">",
            "<meta property=\"og:image:width\" content=\"1200\">",
            "<meta property=\"og:image:alt\" content=\"Card\">",
            "<meta name=\"twitter:card\" content=\"summary\">",
            "<meta name=\"twitter:title\" content=\"A &amp; B\">",
            "<meta name=\"custom\" content=\"1\">",
        ] {
            assert!(lines.contains(&want), "{want}\n{html}");
        }
        let pos = |s: &str| lines.iter().position(|l| l.contains(s)).unwrap();
        assert!(pos("description") < pos("keywords"));
        assert!(pos("og:title") < pos("twitter:card"));
    }

    #[test]
    fn convention_images_fill_params_and_feed_twitter() {
        let files = obj(json!({
            "openGraph": {"images": [{"url": "/blog/[slug]/opengraph-image.png", "width": 1200}]}
        }));
        let filled = fill_params(&files, &json!({"slug": "alpha"}));
        assert_eq!(
            filled["openGraph"]["images"][0]["url"],
            "/blog/alpha/opengraph-image.png"
        );
        let mut m = resolve(&[json!({"title": "Post"})]);
        m.merge_files(&filled, None);
        m.feed_twitter();
        assert_eq!(m.md["twitter"]["card"], "summary_large_image");
        assert_eq!(
            m.md["twitter"]["images"][0]["url"],
            "/blog/alpha/opengraph-image.png"
        );
        // A segment's own images win over its files.
        let own = obj(json!({"openGraph": {"images": "/own.png"}}));
        let mut m = Merged::default();
        m.merge(&own);
        m.merge_files(&filled, Some(&own));
        assert_eq!(m.md["openGraph"]["images"], "/own.png");
    }

    #[test]
    fn segments_put_files_at_their_level() {
        let pages = PathBuf::from("/p/src/pages");
        let mut files = MetaFiles {
            pages_dir: pages.clone(),
            by_dir: BTreeMap::new(),
        };
        files.by_dir.insert("".into(), obj(json!({"a": 1})));
        files
            .by_dir
            .insert("blog/[slug]".into(), obj(json!({"b": 1})));
        let page = Page {
            route: "/blog/alpha/".into(),
            slug: "x".into(),
            source: pages.join("blog/[slug].tsx"),
            layouts: vec![
                pages.join("_layout.tsx"),
                pages.join("(g)/blog/_layout.tsx"),
            ],
            errors: Vec::new(),
            html_file: "blog/alpha/index.html".into(),
            props: None,
            pattern: Some("/blog/[slug]".into()),
        };
        let segs = segments(&page, Some(&files));
        let shape: Vec<(bool, bool)> = segs
            .iter()
            .map(|s| (s.module.is_some(), s.files.is_some()))
            .collect();
        assert_eq!(shape, [(true, true), (true, false), (true, true)]);
        assert_eq!(url_dir(&pages, &pages.join("(g)/blog")), "blog");
    }

    #[test]
    fn metadata_export_flags_ignore_non_export_mentions() {
        let parse_flags = |src: &str| {
            let info = krate_frontend::graph::parse_module("page.tsx", src).expect("parse");
            MetadataExportFlags::from_info(&info)
        };

        // Mentions of metadata/viewport/generateMetadata in JSX, strings,
        // comments, and local variables must not trigger metadata evaluation.
        let non_exports = parse_flags(
            r#"
            // export const metadata = { title: 'comment' };
            const metadata = { title: 'local' };
            const viewport = 'width=device-width';
            export default function Page() {
                return <meta name="viewport" content="generateMetadata" />;
            }
            "#,
        );
        assert_eq!(non_exports, MetadataExportFlags::default());

        // Real named exports are detected individually.
        let static_meta = parse_flags(
            r#"
            export const metadata = { title: 'Hi' };
            export default function Page() { return <div />; }
            "#,
        );
        assert_eq!(
            static_meta,
            MetadataExportFlags {
                generate_metadata: false,
                metadata: true,
                viewport: false,
            }
        );

        let gen_and_vp = parse_flags(
            r#"
            export async function generateMetadata() { return { title: 'Dyn' }; }
            export const viewport = { width: 'device-width' };
            "#,
        );
        assert_eq!(
            gen_and_vp,
            MetadataExportFlags {
                generate_metadata: true,
                metadata: false,
                viewport: true,
            }
        );

        let reexport_named = parse_flags(r#"export { metadata } from './meta';"#);
        assert!(reexport_named.metadata && !reexport_named.viewport);

        let reexport_all = parse_flags(r#"export * from './meta';"#);
        assert!(reexport_all.generate_metadata && reexport_all.metadata && reexport_all.viewport);
    }
}
