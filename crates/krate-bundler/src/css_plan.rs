//! Per-source CSS chunk splitting (Go `pagecss.go`).
//!
//! Each page's CSS is a sequence of sources in cascade order (syntax
//! highlighting, signal/scope rules, and each imported stylesheet). Sources
//! shared by many pages (such as a theme stylesheet) are emitted once and
//! linked in cascade order so they are not duplicated into every per-page
//! stylesheet.

use std::collections::BTreeMap;

use krate_diag::Diagnostic;
use rustc_hash::FxHashMap;

use crate::app::{AppConfig, CompiledPage, content_hash, full_hash, prefix_css_urls, write_output};
use crate::bundler::BundleOutput;
use crate::client::ClientCompiler;
use crate::fonts::{FontPreload, FontUrls, SheetFonts, page_fonts, with_font_display};
use crate::scope_names::ScopeNames;
use crate::tiers::Tier;

/// Request overhead in raw CSS bytes (~256 B gzip over HTTP/2 multiplexing).
/// Adjacent sources used by different page sets are merged only when
/// duplicating the unshared bytes costs less than one extra stylesheet link.
const CSS_REQUEST_COST_RAW: usize = 1024;

/// Maximum stylesheets a page links (excluding the site-global Tailwind sheet).
const MAX_PAGE_SHEETS: usize = 24;

/// Bitset of page indices that use a CSS source.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct PageSet(Vec<u64>);

impl PageSet {
    pub(crate) fn add(&mut self, i: usize) {
        let word = i / 64;
        if self.0.len() <= word {
            self.0.resize(word + 1, 0);
        }
        self.0[word] |= 1u64 << (i % 64);
    }

    pub(crate) fn and(&self, other: &Self) -> Self {
        let n = self.0.len().min(other.0.len());
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            out.push(self.0[i] & other.0[i]);
        }
        while out.last() == Some(&0) {
            out.pop();
        }
        Self(out)
    }

    pub(crate) fn count(&self) -> usize {
        self.0.iter().map(|w| w.count_ones() as usize).sum()
    }
}

struct CssUnit {
    end: usize,
    size: usize,
    users: PageSet,
}

fn merge_cost(a: &CssUnit, b: &CssUnit) -> isize {
    let both = a.users.and(&b.users).count();
    let only_a = a.users.count().saturating_sub(both);
    let only_b = b.users.count().saturating_sub(both);
    let dup_a = if a.users.count() > 1 {
        a.size.saturating_mul(only_a.max(1))
    } else {
        0
    };
    let dup_b = if b.users.count() > 1 {
        b.size.saturating_mul(only_b.max(1))
    } else {
        0
    };
    dup_a.saturating_add(dup_b) as isize - CSS_REQUEST_COST_RAW as isize
}

/// Groups a page's sources (in cascade order, each with its raw byte size and
/// the set of pages that use it) into stylesheets and returns the exclusive
/// end index of each group.
#[cfg(test)]
pub(crate) fn plan_css_sheets(sizes: &[usize], users: &[PageSet]) -> Vec<usize> {
    let always_adj: Vec<bool> = (0..sizes.len().saturating_sub(1))
        .map(|i| users[i] == users[i + 1])
        .collect();
    plan_css_sheets_with_adj(sizes, users, &always_adj)
}

/// Like [`plan_css_sheets`], but only pre-merges adjacent sources when
/// `always_adj[i]` is true (meaning every page that uses either source has
/// `i` immediately followed by `i + 1`, so merging them causes zero
/// site-wide duplication).
pub(crate) fn plan_css_sheets_with_adj(
    sizes: &[usize],
    users: &[PageSet],
    always_adj: &[bool],
) -> Vec<usize> {
    if sizes.is_empty() {
        return Vec::new();
    }
    let mut units: Vec<CssUnit> = Vec::with_capacity(sizes.len());
    for i in 0..sizes.len() {
        if i > 0
            && always_adj[i - 1]
            && let Some(last) = units.last_mut()
        {
            last.end = i + 1;
            last.size = last.size.saturating_add(sizes[i]);
            continue;
        }
        units.push(CssUnit {
            end: i + 1,
            size: sizes[i],
            users: users[i].clone(),
        });
    }
    while units.len() > 1 {
        let mut best_idx = 0usize;
        let mut best_cost = isize::MAX;
        for i in 0..units.len() - 1 {
            let c = merge_cost(&units[i], &units[i + 1]);
            if c < best_cost {
                best_cost = c;
                best_idx = i;
            }
        }
        if best_cost >= 0 && units.len() <= MAX_PAGE_SHEETS {
            break;
        }
        let merged_size = units[best_idx]
            .size
            .saturating_add(units[best_idx + 1].size);
        let merged_users = units[best_idx].users.and(&units[best_idx + 1].users);
        units[best_idx + 1].size = merged_size;
        units[best_idx + 1].users = merged_users;
        units.remove(best_idx);
    }
    units.into_iter().map(|u| u.end).collect()
}

/// Planned stylesheets for one page.
pub(crate) struct PlannedPageCss {
    pub(crate) files: Vec<String>,
    pub(crate) variant_sheets: Option<(Vec<String>, Vec<String>)>,
    pub(crate) nojs: String,
    pub(crate) has_signals: bool,
    /// The web fonts of its stylesheets that the site serves.
    pub(crate) fonts: Vec<FontPreload>,
}

/// The stylesheets, their modern and legacy variants, and the fonts of the
/// pages with the same parts.
type SheetPlan = (
    Vec<String>,
    Option<(Vec<String>, Vec<String>)>,
    Vec<FontPreload>,
);

struct PartData {
    raw: String,
    processed: String,
    fonts: SheetFonts,
    users: PageSet,
}

/// Plans, deduplicates, and writes CSS stylesheets for all pages in `compiled`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn plan_and_write_all(
    cfg: &AppConfig,
    compiled: &[CompiledPage],
    entry_of: &BTreeMap<String, String>,
    client: &BundleOutput,
    islands: Option<&BundleOutput>,
    compiler: &ClientCompiler,
    global_css: Option<(&str, &SheetFonts)>,
    names: &ScopeNames,
    diagnostics: &mut Vec<Diagnostic>,
) -> Result<Vec<PlannedPageCss>, Vec<Diagnostic>> {
    let generated_map = compiler.signal_css.lock().expect("signal styles").clone();
    let fallback_map = compiler.signal_nojs.lock().expect("signal styles").clone();

    let mut parts: Vec<PartData> = Vec::new();
    let mut by_raw_hash: FxHashMap<String, Option<usize>> = FxHashMap::default();
    let mut by_processed_hash: FxHashMap<String, usize> = FxHashMap::default();

    let mut intern_part = |raw: String| -> Option<usize> {
        if raw.trim().is_empty() {
            return None;
        }
        let rh = full_hash(raw.as_bytes());
        if let Some(existing) = by_raw_hash.get(&rh) {
            return *existing;
        }
        let raw = with_font_display(cfg, raw);
        let processed = if cfg.minify {
            krate_css::minify(&raw)
        } else {
            raw.clone()
        };
        if processed.trim().is_empty() {
            by_raw_hash.insert(rh, None);
            return None;
        }
        let processed = prefix_css_urls(cfg, &processed);
        let ph = full_hash(processed.as_bytes());
        let id = if let Some(&id) = by_processed_hash.get(&ph) {
            id
        } else {
            let id = parts.len();
            parts.push(PartData {
                fonts: SheetFonts::read(&raw),
                raw,
                processed,
                users: PageSet::default(),
            });
            by_processed_hash.insert(ph, id);
            id
        };
        by_raw_hash.insert(rh, Some(id));
        Some(id)
    };

    // Pass 1: collect each page's ordered CSS parts and record which pages use each part.
    struct PageInput {
        part_ids: Vec<usize>,
        nojs: String,
        has_signals: bool,
        ua_variants: bool,
    }
    let mut code_part: Option<Option<usize>> = None;
    let mut page_inputs: Vec<PageInput> = Vec::with_capacity(compiled.len());

    for c in compiled {
        let entry_name = entry_of
            .get(&c.page.slug)
            .map_or(c.page.slug.as_str(), String::as_str);
        let entry = client.entry(entry_name);
        let scripts: Vec<String> = entry
            .map(|e| client.static_closure(&e.path))
            .unwrap_or_default();

        // A helper can import global CSS even when all its JavaScript
        // exports disappear from the final bundle (e.g. an inlined font).
        let mut sheets = c.stylesheets.clone();
        let mut add_css = |out: &BundleOutput, files: &[String]| {
            for f in files {
                if let Some(file) = out.file(f) {
                    for m in &file.modules {
                        if m.ends_with(".css") && !sheets.contains(m) {
                            sheets.push(m.clone());
                        }
                    }
                }
            }
        };
        add_css(client, &scripts);
        for tier in [Tier::Preact, Tier::React] {
            let Some(out) = islands else { break };
            if let Some(f) = out.entry(&format!("islands-{}-{}", tier.as_str(), c.page.slug)) {
                add_css(out, &out.static_closure(&f.path));
            }
        }

        let mut signal_parts: Vec<String> = Vec::new();
        let mut nojs = String::new();
        let mut has_signals = false;
        for path in c.kept_modules() {
            if let Some(sheet) = generated_map.get(path) {
                signal_parts.push(names.apply(sheet).into_owned());
                has_signals = true;
            }
            if let Some(n) = fallback_map.get(path) {
                nojs.push_str(n);
            }
        }
        let ua_variants =
            cfg.ua_documents && has_signals && c.page.html_file.ends_with("index.html");
        let scope_css = names.apply(&c.scope_css).into_owned();

        let mut part_ids: Vec<usize> = Vec::new();
        // Cascade order matches write_page: code_css, generated (signals + scope), imported sheets.
        if let Some(code_css) = &cfg.code_css
            && c.body.contains("class=\"chroma")
        {
            // One stylesheet for the whole site: hash it once.
            part_ids.extend(*code_part.get_or_insert_with(|| intern_part(code_css.clone())));
        }
        for sp in signal_parts {
            if let Some(id) = intern_part(sp) {
                part_ids.push(id);
            }
        }
        if let Some(id) = intern_part(scope_css) {
            part_ids.push(id);
        }
        for s in &sheets {
            if let Some(sheet) = compiler.stylesheet(s)
                && let Some(id) = intern_part(sheet.css.clone())
            {
                part_ids.push(id);
            }
        }
        page_inputs.push(PageInput {
            part_ids,
            nojs,
            has_signals,
            ua_variants,
        });
    }
    drop(intern_part);
    for (page_idx, input) in page_inputs.iter().enumerate() {
        for &id in &input.part_ids {
            parts[id].users.add(page_idx);
        }
    }

    // Track whether every page containing `a` has `b` immediately after `a`
    // (and every page containing `b` has `a` immediately before `b`). Only
    // such pairs can be pre-merged with zero site-wide duplication.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Neighbor {
        Unseen,
        Unique(Option<usize>),
        Mixed,
    }
    let mut unique_next = vec![Neighbor::Unseen; parts.len()];
    let mut unique_prev = vec![Neighbor::Unseen; parts.len()];
    for input in &page_inputs {
        let ids = &input.part_ids;
        for (pos, &id) in ids.iter().enumerate() {
            let next = ids.get(pos + 1).copied();
            unique_next[id] = match unique_next[id] {
                Neighbor::Unseen => Neighbor::Unique(next),
                Neighbor::Unique(prev) if prev == next => Neighbor::Unique(next),
                _ => Neighbor::Mixed,
            };
            let prev = pos.checked_sub(1).and_then(|p| ids.get(p).copied());
            unique_prev[id] = match unique_prev[id] {
                Neighbor::Unseen => Neighbor::Unique(prev),
                Neighbor::Unique(old) if old == prev => Neighbor::Unique(prev),
                _ => Neighbor::Mixed,
            };
        }
    }

    // Pass 2: plan stylesheet groups per distinct part list and write each file once.
    let mut written_files: FxHashMap<String, String> = FxHashMap::default();
    let mut write_sheet = |css: &str| -> Result<Option<String>, Vec<Diagnostic>> {
        if css.trim().is_empty() {
            return Ok(None);
        }
        let h = full_hash(css.as_bytes());
        if let Some(name) = written_files.get(&h) {
            return Ok(Some(name.clone()));
        }
        let name = format!("assets/styles-{}.css", &h[..16]);
        write_output(cfg, &name, css.as_bytes())?;
        written_files.insert(h, name.clone());
        Ok(Some(name))
    };

    let mut plan_cache: FxHashMap<(Vec<usize>, bool), SheetPlan> = FxHashMap::default();
    let mut font_urls = FontUrls::new(cfg, compiler);

    let mut out = Vec::with_capacity(page_inputs.len());
    for input in page_inputs {
        let key = (input.part_ids.clone(), input.ua_variants);
        let (files, variant_sheets, fonts) = if let Some(cached) = plan_cache.get(&key) {
            cached.clone()
        } else {
            let mut files: Vec<String> = global_css.iter().map(|(s, _)| (*s).to_owned()).collect();
            let mut modern_files = if input.ua_variants {
                Some(files.clone())
            } else {
                None
            };
            let mut legacy_files = if input.ua_variants {
                Some(files.clone())
            } else {
                None
            };

            if !input.part_ids.is_empty() {
                let sizes: Vec<usize> = input
                    .part_ids
                    .iter()
                    .map(|&id| parts[id].processed.len())
                    .collect();
                let users: Vec<PageSet> = input
                    .part_ids
                    .iter()
                    .map(|&id| parts[id].users.clone())
                    .collect();
                let always_adj: Vec<bool> = input
                    .part_ids
                    .windows(2)
                    .map(|w| {
                        let (a, b) = (w[0], w[1]);
                        parts[a].users == parts[b].users
                            && unique_next[a] == Neighbor::Unique(Some(b))
                            && unique_prev[b] == Neighbor::Unique(Some(a))
                    })
                    .collect();
                let ends = plan_css_sheets_with_adj(&sizes, &users, &always_adj);
                let mut start = 0usize;
                for end in ends {
                    let group = &input.part_ids[start..end];
                    start = end;
                    let combined = join_parts(group.iter().map(|&id| parts[id].processed.as_str()));
                    let default_name = write_sheet(&combined)?;
                    if let Some(name) = &default_name {
                        files.push(name.clone());
                    }
                    if input.ua_variants {
                        use krate_css::compat::{remove_at_rule_block, unwrap_at_rule_block};
                        use krate_css::signals::{COMPAT_LEGACY_PREFIX, COMPAT_MODERN_PREFIX};
                        let raw_combined =
                            join_parts(group.iter().map(|&id| parts[id].raw.as_str()));
                        let modern_raw = unwrap_at_rule_block(
                            &remove_at_rule_block(&raw_combined, COMPAT_LEGACY_PREFIX),
                            COMPAT_MODERN_PREFIX,
                        );
                        let legacy_raw = unwrap_at_rule_block(
                            &remove_at_rule_block(&raw_combined, COMPAT_MODERN_PREFIX),
                            COMPAT_LEGACY_PREFIX,
                        );
                        for (vraw, target) in [
                            (modern_raw, modern_files.as_mut().unwrap()),
                            (legacy_raw, legacy_files.as_mut().unwrap()),
                        ] {
                            let vproc = if cfg.minify {
                                krate_css::minify(&vraw)
                            } else {
                                vraw
                            };
                            let vproc = prefix_css_urls(cfg, &vproc);
                            if vproc == combined {
                                if let Some(name) = &default_name {
                                    target.push(name.clone());
                                }
                            } else if let Some(name) = write_sheet(&vproc)? {
                                target.push(name);
                            }
                        }
                    }
                }
            }
            let variant = modern_files.zip(legacy_files);
            let fonts = if cfg.fonts.preload {
                let sheets: Vec<&SheetFonts> = (global_css.iter().map(|(_, fonts)| *fonts))
                    .chain(input.part_ids.iter().map(|&id| &parts[id].fonts))
                    .collect();
                page_fonts(&sheets, |url| font_urls.resolve(url))
            } else {
                Vec::new()
            };
            let res = (files, variant, fonts);
            plan_cache.insert(key, res.clone());
            res
        };
        let _ = content_hash;
        out.push(PlannedPageCss {
            files,
            variant_sheets,
            nojs: input.nojs,
            has_signals: input.has_signals,
            fonts,
        });
    }
    for warning in font_urls.warnings {
        if !diagnostics.contains(&warning) {
            diagnostics.push(warning);
        }
    }
    Ok(out)
}

fn join_parts<'a>(parts: impl Iterator<Item = &'a str>) -> String {
    let mut out = String::new();
    for p in parts {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(p);
    }
    out
}

#[cfg(test)]
mod w4c_tests {
    use super::*;

    fn set(pages: &[usize]) -> PageSet {
        let mut s = PageSet::default();
        for &p in pages {
            s.add(p);
        }
        s
    }

    #[test]
    fn w4c_shared_theme_splits_from_page_css() {
        // 19 pages share a 105 KB theme; page 0 also has a 10 KB page sheet.
        let all: Vec<usize> = (0..19).collect();
        let sizes = vec![105_000, 10_000];
        let users = vec![set(&all), set(&[0])];
        let ends = plan_css_sheets(&sizes, &users);
        assert_eq!(ends, vec![1, 2], "shared theme must stay in its own file");
    }

    #[test]
    fn w4c_same_users_merge_into_one_sheet() {
        let all = set(&[0, 1, 2, 3]);
        let sizes = vec![50_000, 30_000, 20_000];
        let users = vec![all.clone(), all.clone(), all];
        let ends = plan_css_sheets(&sizes, &users);
        assert_eq!(ends, vec![3], "adjacent sources with identical users merge");
    }

    #[test]
    fn w4c_caps_at_max_page_sheets() {
        let sizes = vec![20_000; MAX_PAGE_SHEETS + 4];
        let users: Vec<PageSet> = (0..MAX_PAGE_SHEETS + 4).map(|i| set(&[0, i + 1])).collect();
        let ends = plan_css_sheets(&sizes, &users);
        assert!(ends.len() <= MAX_PAGE_SHEETS);
        assert_eq!(*ends.last().unwrap(), MAX_PAGE_SHEETS + 4);
    }

    #[test]
    fn w5b_non_always_adjacent_shared_sheets_stay_split() {
        // Three sheets all used by all 15 pages, where sheet 0 (64 KB) is
        // always followed by sheet 1 (646 B), but sheet 2 (4 KB) is separated
        // by a page-specific sheet on other pages.
        let all: Vec<usize> = (0..15).collect();
        let sizes = vec![63_761, 646, 4_002];
        let users = vec![set(&all), set(&all), set(&all)];
        let always_adj = vec![true, false];
        let ends = plan_css_sheets_with_adj(&sizes, &users, &always_adj);
        assert_eq!(
            ends,
            vec![2, 3],
            "only always-adjacent shared sheets pre-merge; sheet 2 stays separate"
        );
    }

    #[test]
    fn w5b_large_shared_sheet_not_merged_with_narrower_subset() {
        // 64 KB base theme used by 20 pages next to a 653 B component sheet
        // used by 19 pages must not merge (would duplicate 64 KB on disk).
        let all: Vec<usize> = (0..20).collect();
        let almost_all: Vec<usize> = (0..19).collect();
        let sizes = vec![63_761, 653];
        let users = vec![set(&all), set(&almost_all)];
        let always_adj = vec![false];
        let ends = plan_css_sheets_with_adj(&sizes, &users, &always_adj);
        assert_eq!(ends, vec![1, 2]);
    }
}
