//! A project's Tailwind state during one build: the directives each
//! authored stylesheet contributes, `@apply` expansion, and the site-wide
//! sheet of utilities the project's sources use.

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::tailwind::config::{
    TailwindConfig, TailwindOptions, generate_tailwind_directives,
    load_tailwind_config_with_options,
};
use crate::tailwind::{
    TailwindDirectives, TailwindGenerator, scan_tailwind_directives, strip_at_tailwind,
    strip_tailwind_directives, tailwind_directive_use,
};
use crate::tw_shared::with_properties_fallback;

/// What one stylesheet contributes to the shared sheet: its CSS-first
/// directives and the keyframes its `@apply` rules need.
#[derive(Clone, Debug, Default)]
struct SheetInfo {
    dirs: Option<TailwindDirectives>,
    extras: Vec<String>,
}

/// Tailwind for one build of a project. `enabled` false still strips
/// `@tailwind` and reports directives that would need Tailwind.
#[derive(Debug)]
pub struct TailwindProject {
    root: String,
    enabled: bool,
    opts: TailwindOptions,
    config: Mutex<Option<Arc<TailwindConfig>>>,
    scanned: Mutex<Option<Arc<TailwindDirectives>>>,
    /// Every source scanned so far: a dev session's sheet grows with the
    /// pages it built.
    sources: Mutex<BTreeSet<String>>,
    sheets: Mutex<BTreeMap<String, SheetInfo>>,
    sheets_rev: AtomicU64,
    last_global: Mutex<Option<(u64, GlobalSheet)>>,
    warnings: Mutex<BTreeSet<String>>,
    /// The first directive found while Tailwind is off.
    off_use: Mutex<Option<(String, String)>>,
}

/// The site-wide Tailwind sheet and the messages generating it produced.
#[derive(Clone, Debug, Default)]
pub struct GlobalSheet {
    pub css: String,
    pub warnings: Vec<String>,
}

impl TailwindProject {
    pub fn new(root: &str, enabled: bool, opts: TailwindOptions) -> Self {
        TailwindProject {
            root: root.to_owned(),
            enabled,
            opts,
            config: Mutex::default(),
            scanned: Mutex::default(),
            sources: Mutex::default(),
            sheets: Mutex::default(),
            sheets_rev: AtomicU64::new(0),
            last_global: Mutex::default(),
            warnings: Mutex::default(),
            off_use: Mutex::default(),
        }
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    fn config(&self) -> Arc<TailwindConfig> {
        self.config
            .lock()
            .expect("tailwind config")
            .get_or_insert_with(|| {
                Arc::new(load_tailwind_config_with_options(&self.root, &self.opts))
            })
            .clone()
    }

    fn scanned(&self) -> Arc<TailwindDirectives> {
        self.scanned
            .lock()
            .expect("tailwind directives")
            .get_or_insert_with(|| Arc::new(scan_tailwind_directives(&self.root, &self.opts)))
            .clone()
    }

    /// Reads the Tailwind config and the project's CSS directives again
    /// on next use (a dev session calls it before each build: an edit may
    /// have changed them).
    pub fn refresh(&self) {
        *self.config.lock().expect("tailwind config") = None;
        *self.scanned.lock().expect("tailwind directives") = None;
    }

    fn warn(&self, msg: String) {
        self.warnings.lock().expect("warnings").insert(msg);
    }

    /// Messages gathered so far (each once).
    pub fn warnings(&self) -> Vec<String> {
        self.warnings
            .lock()
            .expect("warnings")
            .iter()
            .cloned()
            .collect()
    }

    /// The file and directive of the first Tailwind directive seen while
    /// Tailwind is off.
    pub fn disabled_use(&self) -> Option<(String, String)> {
        self.off_use.lock().expect("off").clone()
    }

    /// The build-time directives of one authored stylesheet (`file` keys
    /// what it contributes): `@tailwind` is removed; with Tailwind on, the
    /// CSS-first directives are collected and removed and `@apply` is
    /// expanded.
    pub fn process(&self, file: &str, css: &str) -> String {
        if !self.enabled {
            let found = tailwind_directive_use(css);
            if !found.is_empty() {
                self.off_use
                    .lock()
                    .expect("off")
                    .get_or_insert((file.to_owned(), found));
            }
            return strip_at_tailwind(css);
        }
        let dirs = (css.contains('@') || css.contains("var(")).then(|| {
            let mut d = TailwindDirectives::new(&self.root);
            d.add(css, &self.root);
            d
        });
        let text = strip_tailwind_directives(css);
        let mut info = SheetInfo {
            dirs,
            extras: Vec::new(),
        };
        let out = if text.contains("@apply") || text.contains("@variant") {
            let mut g = TailwindGenerator::new();
            g.merge_config(Some(&self.config()));
            let mut d = (*self.scanned()).clone();
            d.merge_from(info.dirs.as_ref());
            d.apply_to(&mut g.theme);
            g.theme.live_vars = d.live_vars(&g.theme);
            let (out, unresolved) = g.expand_apply(&text);
            if !unresolved.is_empty() {
                self.warn(format!(
                    "Tailwind @apply: could not expand {} (not a known utility; check the spelling, or define it with @utility)",
                    unresolved.join(", ")
                ));
            }
            if out.contains("@variant") {
                self.warn("Tailwind @variant blocks that apply a variant to authored CSS are not supported and were left in the CSS; use the variant:utility class form (to define a variant, use `@custom-variant name (&:selector);`)".into());
            }
            info.extras = split_top_level_blocks(&g.keyframes_css());
            out
        } else {
            text
        };
        let mut sheets = self.sheets.lock().expect("sheets");
        if info.dirs.is_none() && info.extras.is_empty() {
            if sheets.remove(file).is_some() && file != "\0tailwind" {
                self.sheets_rev.fetch_add(1, Ordering::Relaxed);
            }
        } else {
            sheets.insert(file.to_owned(), info);
            if file != "\0tailwind" {
                self.sheets_rev.fetch_add(1, Ordering::Relaxed);
            }
        }
        out
    }

    /// The utilities the project uses, with the theme and preflight, as
    /// one stylesheet ("" when Tailwind is off or nothing is generated).
    /// `sources` are the project modules the build compiled; they are
    /// scanned for classes unless the config names what to scan.
    pub fn global_sheet(&self, sources: &[String]) -> GlobalSheet {
        let mut out = GlobalSheet::default();
        if !self.enabled {
            return out;
        }
        let mut opts = self.opts.clone();
        {
            let mut seen = self.sources.lock().expect("tailwind sources");
            seen.extend(
                sources
                    .iter()
                    .filter(|f| {
                        Path::new(f).starts_with(&self.root)
                            && !f.replace('\\', "/").contains("/node_modules/")
                    })
                    .cloned(),
            );
            // Sources deleted since stop counting.
            seen.retain(|f| Path::new(f).is_file());
            opts.source_files = seen.iter().cloned().collect();
        }
        let fingerprint = {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            self.sheets_rev.load(Ordering::Relaxed).hash(&mut h);
            opts.source_files.len().hash(&mut h);
            for f in &opts.source_files {
                f.hash(&mut h);
                if let Ok(meta) = std::fs::metadata(f) {
                    meta.len().hash(&mut h);
                    if let Ok(mtime) = meta.modified()
                        && let Ok(dur) = mtime.duration_since(std::time::UNIX_EPOCH)
                    {
                        dur.as_secs().hash(&mut h);
                        dur.subsec_nanos().hash(&mut h);
                    }
                }
            }
            h.finish()
        };
        if let Some((prev, cached)) = self.last_global.lock().expect("tailwind cache").as_ref()
            && *prev == fingerprint
        {
            return cached.clone();
        }
        let mut d = TailwindDirectives::new(&self.root);
        let mut extras = Vec::new();
        for info in self.sheets.lock().expect("sheets").values() {
            d.merge_from(info.dirs.as_ref());
            extras.extend(info.extras.iter().cloned());
        }
        d.merge_from(Some(&self.scanned()));
        let res =
            generate_tailwind_directives(&self.root, Some(&self.config()), &opts, Some(&mut d));
        for w in res.warnings {
            out.warnings.push(format!("Tailwind: {w}"));
        }
        for c in res.dropped {
            out.warnings.push(format!(
                "Tailwind: dropped class {c} (its CSS would have broken the stylesheet)"
            ));
        }
        if opts.strict && !res.unknown.is_empty() {
            out.warnings.push(format!(
                "Tailwind strict: {} class candidate(s) matched no utility: {}",
                res.unknown.len(),
                res.unknown.join(", ")
            ));
        }
        let mut sheet = append_missing_blocks(&res.css, &extras);
        if !extras.is_empty() {
            sheet = with_properties_fallback(&sheet);
        }
        // The generated sheet goes through the directive pass like authored
        // CSS (it may carry @apply from @utility bodies).
        out.css = self.process("\0tailwind", &sheet);
        self.sheets.lock().expect("sheets").remove("\0tailwind");
        out.warnings.extend(self.warnings());
        *self.last_global.lock().expect("tailwind cache") = Some((fingerprint, out.clone()));
        out
    }
}

/// Whether a stylesheet under the project (outside node_modules, .git,
/// .krate and the output directory) uses a Tailwind directive: importing
/// Tailwind turns it on unless the config says otherwise.
pub fn project_uses_tailwind(root: &Path, out_dir: &Path) -> bool {
    fn walk(dir: &Path, out_dir: &Path) -> bool {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return false;
        };
        let mut entries: Vec<_> = rd.filter_map(Result::ok).collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let path = e.path();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                let name = e.file_name();
                if matches!(name.to_str(), Some("node_modules" | ".git" | ".krate"))
                    || path == out_dir
                {
                    continue;
                }
                if walk(&path, out_dir) {
                    return true;
                }
            } else if path.extension().is_some_and(|x| x == "css")
                && let Ok(text) = std::fs::read_to_string(&path)
                && !tailwind_directive_use(&text).is_empty()
            {
                return true;
            }
        }
        false
    }
    walk(root, out_dir)
}

fn split_top_level_blocks(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let (mut depth, mut start) = (0usize, 0);
    for (i, b) in text.bytes().enumerate() {
        match b {
            b'{' => depth += 1,
            b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    let blk = text[start..=i].trim();
                    if !blk.is_empty() {
                        out.push(blk.to_owned());
                    }
                    start = i + 1;
                }
            }
            _ => {}
        }
    }
    out
}

/// Appends the at-rule blocks whose header the sheet does not have yet.
fn append_missing_blocks(sheet: &str, blocks: &[String]) -> String {
    let mut sheet = sheet.to_owned();
    let mut seen = BTreeSet::new();
    let compact: String = sheet.split_whitespace().collect();
    for blk in blocks {
        let head = &blk[..blk.find('{').map_or(0, |i| i + 1)];
        let key: String = head.split_whitespace().collect();
        if compact.contains(&key) || !seen.insert(key) {
            continue;
        }
        if !sheet.is_empty() && !sheet.ends_with('\n') {
            sheet.push('\n');
        }
        sheet.push_str(blk);
        sheet.push('\n');
    }
    sheet
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(files: &[(&str, &str)]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "krate-css-project-{}-{}",
            std::process::id(),
            files.len()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        for (p, text) in files {
            let f = dir.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, text).unwrap();
        }
        dir
    }

    #[test]
    fn apply_and_theme_expand_and_utilities_are_generated() {
        let dir = project(&[
            (
                "src/pages/index.tsx",
                "export default () => <div class=\"p-4 bg-brandy\"/>;",
            ),
            (
                "src/app.css",
                "@import \"tailwindcss\";\n@theme { --color-brandy: #ff6600; }\n.btn { @apply font-bold; }",
            ),
        ]);
        let root = dir.to_string_lossy().into_owned();
        assert!(project_uses_tailwind(&dir, &dir.join("dist")));
        let tw = TailwindProject::new(&root, true, TailwindOptions::default());
        let css = tw.process(
            &format!("{root}/src/app.css"),
            &std::fs::read_to_string(dir.join("src/app.css")).unwrap(),
        );
        assert!(!css.contains("@import"), "{css}");
        assert!(!css.contains("@theme"), "{css}");
        assert!(
            css.contains("font-weight: 700") || css.contains("font-weight:700"),
            "{css}"
        );
        let sheet = tw.global_sheet(&[format!("{root}/src/pages/index.tsx")]);
        assert!(sheet.css.contains(".p-4"), "{}", sheet.css);
        assert!(sheet.css.contains(".bg-brandy"), "{}", sheet.css);
        assert!(
            sheet.css.contains("#ff6600") || sheet.css.contains("#f60"),
            "{}",
            sheet.css
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn disabled_strips_at_tailwind_and_records_the_use() {
        let tw = TailwindProject::new("/p", false, TailwindOptions::default());
        let css = tw.process("/p/a.css", "@tailwind base;\n.a { color: red; }");
        assert!(!css.contains("@tailwind"));
        assert!(tw.disabled_use().is_some());
        assert!(tw.global_sheet(&[]).css.is_empty());
    }
}
