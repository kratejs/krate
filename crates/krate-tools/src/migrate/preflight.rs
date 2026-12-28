//! Route readiness, file counts and ranked manual groups (Go's
//! preflight.go).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::Serialize;

use super::types::{ManualItem, Report, Severity};
use super::util::fp;

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreflightSummary {
    pub routes: RouteSummary,
    pub files: FileSummary,
    pub manual_total: usize,
    pub blocker_count: usize,
    pub advisory_count: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub blockers: Vec<ManualGroup>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub advisories: Vec<ManualGroup>,
    pub warnings: usize,
    pub info: usize,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteSummary {
    pub total: usize,
    pub auto: usize,
    pub manual: usize,
    pub conflict: usize,
    pub auto_percent: usize,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct FileSummary {
    pub total: usize,
    pub create: usize,
    pub overwrite: usize,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ManualGroup {
    pub kind: String,
    pub severity: Severity,
    pub count: usize,
    #[serde(skip_serializing_if = "is_zero")]
    pub route_count: usize,
    pub file_count: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// An unset severity is a blocker.
pub(crate) fn effective_severity(s: Severity) -> Severity {
    if s == Severity::Advisory {
        Severity::Advisory
    } else {
        Severity::Blocker
    }
}

/// Summarizes a migration report.
pub fn compute_preflight(rep: &Report) -> PreflightSummary {
    let mut out = PreflightSummary::default();
    let mut routes_by_source: HashMap<&str, usize> = HashMap::new();
    for r in &rep.routes {
        out.routes.total += 1;
        match r.status.as_str() {
            "auto" => out.routes.auto += 1,
            "manual" => out.routes.manual += 1,
            "conflict" => out.routes.conflict += 1,
            _ => {}
        }
        if !r.source.is_empty() {
            *routes_by_source.entry(&r.source).or_default() += 1;
        }
    }
    out.routes.auto_percent = auto_percent(out.routes.auto, out.routes.total);
    out.files.total = rep.files.len();
    out.files.overwrite = rep.files.iter().filter(|f| f.overwrites).count();
    out.files.create = out.files.total - out.files.overwrite;
    out.warnings = rep.warnings.len();
    out.info = rep.info.len();
    out.manual_total = rep.manual.len();
    let mut groups: BTreeMap<(bool, String), (usize, BTreeSet<String>)> = BTreeMap::new();
    for m in &rep.manual {
        let sev = effective_severity(m.severity);
        let advisory = sev == Severity::Advisory;
        if advisory {
            out.advisory_count += 1;
        } else {
            out.blocker_count += 1;
        }
        let a = groups
            .entry((advisory, classify_manual_kind(m)))
            .or_default();
        a.0 += 1;
        if !m.source.is_empty() {
            a.1.insert(m.source.clone());
        }
    }
    for ((advisory, kind), (count, files)) in groups {
        let files: Vec<String> = files.into_iter().collect();
        let route_count = files
            .iter()
            .map(|f| routes_by_source.get(f.as_str()).copied().unwrap_or(0))
            .sum();
        let g = ManualGroup {
            kind,
            severity: if advisory {
                Severity::Advisory
            } else {
                Severity::Blocker
            },
            count,
            route_count,
            file_count: files.len(),
            files,
        };
        if advisory {
            out.advisories.push(g);
        } else {
            out.blockers.push(g);
        }
    }
    rank_manual_groups(&mut out.blockers);
    rank_manual_groups(&mut out.advisories);
    out
}

fn auto_percent(auto: usize, total: usize) -> usize {
    if total == 0 || auto == 0 {
        return 0;
    }
    if auto >= total {
        return 100;
    }
    let pct = (auto * 200 + total) / (2 * total);
    pct.clamp(1, 99)
}

fn rank_manual_groups(groups: &mut [ManualGroup]) {
    groups.sort_by(|a, b| {
        b.file_count
            .cmp(&a.file_count)
            .then(b.route_count.cmp(&a.route_count))
            .then(b.count.cmp(&a.count))
            .then(a.kind.cmp(&b.kind))
    });
}

/// A short, stable label for a manual item so repeated findings group.
pub(crate) fn classify_manual_kind(m: &ManualItem) -> String {
    let r = m.reason.as_str();
    let base = fp::base(&m.source);
    let has = |s: &str| r.contains(s);
    let pre = |s: &str| r.starts_with(s);
    let k = if has("next-intl") || has("<NextIntlClientProvider>") {
        "next-intl"
    } else if has("next-auth") || has("NextAuth(") || has("NextAuth config") {
        "next-auth"
    } else if pre("getStaticProps ") {
        "getStaticProps"
    } else if pre("getServerSideProps ") {
        "getServerSideProps"
    } else if pre("Pages Router _document") {
        "Pages Router _document"
    } else if pre("Pages Router _app") {
        "Pages Router _app"
    } else if pre("special Pages Router file") {
        "Pages Router special file"
    } else if has("gets a src that is not a literal string") {
        "dynamic <Image> src"
    } else if has("next/legacy/image") {
        "next/legacy/image"
    } else if has("from next/image")
        || pre("StaticImageData")
        || pre("getImageProps")
        || pre("custom image loaders")
    {
        "next/image unsupported API"
    } else if has("an SVG import is the file URL in Krate") {
        "SVG component import"
    } else if pre("inline \"use server\" function") {
        "inline \"use server\" in \"use client\""
    } else if pre("\"use cache\" is not supported") {
        "\"use cache\" directive"
    } else if has("next/cache") {
        "next/cache unsupported import"
    } else if has("next/navigation")
        || pre("RedirectType ")
        || pre("unstable_rethrow ")
        || pre("useServerInsertedHTML ")
        || pre("useLinkStatus ")
        || pre("ReadonlyURLSearchParams ")
    {
        "next/navigation unsupported import"
    } else if has("next/headers") {
        "next/headers unsupported import"
    } else if has("next/server") {
        "next/server helpers"
    } else if has("next/dynamic") {
        "next/dynamic"
    } else if has("next/script") {
        "next/script"
    } else if has("next/router") || has("next/error") || pre("withRouter(") {
        "next/router / next/error"
    } else if has("next/root-params") {
        "next/root-params"
    } else if pre("next/font adds a metric-adjusted fallback face") {
        "next/font fallback metrics"
    } else if has("next/font") {
        "next/font"
    } else if pre("Tailwind v3 project") {
        "Tailwind v3 to v4 differences"
    } else if pre("Tailwind @plugin") {
        "Tailwind JS @plugin"
    } else if pre("contentlayer generates") {
        "contentlayer build step"
    } else if r == "dependencies changed in package.json and are not installed yet" {
        "install updated dependencies"
    } else if r == "Next.js dependencies and scripts are still present" {
        "package.json not updated"
    } else if has("when preact is not installed") {
        "missing preact dependency"
    } else if has("which is not a dependency yet") {
        "missing @krate package dependency"
    } else if pre("framer-motion stays") {
        "framer-motion kept as island"
    } else if pre("react-konva stays") {
        "react-konva kept as island"
    } else if pre("@react-three/fiber stays") {
        "@react-three/fiber kept as island"
    } else if pre("lenis:") {
        "lenis smooth scroll"
    } else if pre("security headers (CSP, HSTS") {
        "next.config security headers"
    } else if pre("next.config env ")
        || pre("env is not a static string map")
        || pre("loadEnvConfig(")
    {
        "next.config env"
    } else if pre("redirects[") || pre("rewrites[") || pre("rewrites.") || pre("headers[") {
        "next.config redirects/rewrites/headers"
    } else if pre("transpilePackages lists ") {
        "next.config transpilePackages"
    } else if has("remote images from those hosts will fail the build") || has("images.loader") {
        "next.config images"
    } else if base.starts_with("next.config.")
        || pre("next.config ")
        || pre("Next.js configuration ")
        || m.source == "krate.config.ts"
    {
        "next.config untranslated options"
    } else if has("middleware") || has("proxy.ts and ") {
        "middleware"
    } else if has("which is not migrated and moves to the backup")
        || has("inside a Next route tree that moves to the backup")
        || pre("relative import ")
    {
        "unmigrated local import"
    } else if pre("workspace package ") || pre("tsconfig path alias for ") {
        "external workspace import"
    } else if has("from outside this project")
        || has("outside this project and moves to the backup")
    {
        "outside project reference"
    } else if has("parallel-route slot") {
        "parallel-route special file"
    } else if pre("global-error.tsx") {
        "global-error.tsx"
    } else if pre("route handler at the app root") || has("output: \"static\"") {
        "route handler"
    } else if pre("root layout document shell") {
        "root layout document shell"
    } else if pre("route segment config ") || pre("export const maxDuration") {
        "route segment config"
    } else if pre("generateViewport ") {
        "generateViewport"
    } else if has("instrumentation-client") || pre("onRequestError ") {
        "instrumentation"
    } else if has("alt text file is not read") {
        "metadata alt text file"
    } else if m.source == "tsconfig.json" {
        "tsconfig.json"
    } else {
        r
    };
    k.to_string()
}

const MAX_DISPLAY_BLOCKERS: usize = 8;
const MAX_DISPLAY_ADVISORIES: usize = 5;
const MAX_DISPLAY_FILES: usize = 3;

/// The plain-text summary block at the top of the dry-run output.
pub fn format_preflight(p: &PreflightSummary) -> String {
    let mut b = String::from("\nPreflight:\n");
    if p.routes.total == 0 {
        b.push_str("  routes: 0\n");
    } else {
        b.push_str(&format!(
            "  routes: {} total, {} auto ({}%)",
            p.routes.total, p.routes.auto, p.routes.auto_percent
        ));
        if p.routes.manual > 0 {
            b.push_str(&format!(", {} manual", p.routes.manual));
        }
        if p.routes.conflict > 0 {
            b.push_str(&format!(", {} conflict", p.routes.conflict));
        }
        b.push('\n');
    }
    b.push_str(&format!(
        "  files: {} planned ({} create, {} overwrite)\n",
        p.files.total, p.files.create, p.files.overwrite
    ));
    if p.manual_total == 0 {
        b.push_str("  manual: 0 item(s)\n");
    } else {
        b.push_str(&format!(
            "  manual: {} item(s) ({} blocker, {} advisory)\n",
            p.manual_total, p.blocker_count, p.advisory_count
        ));
    }
    write_group_list(&mut b, "blockers", &p.blockers, MAX_DISPLAY_BLOCKERS);
    write_group_list(&mut b, "advisory", &p.advisories, MAX_DISPLAY_ADVISORIES);
    b
}

fn write_group_list(b: &mut String, label: &str, groups: &[ManualGroup], limit: usize) {
    if groups.is_empty() {
        return;
    }
    b.push_str(&format!("  {label}:\n"));
    let shown = groups.len().min(limit);
    for (i, g) in groups[..shown].iter().enumerate() {
        b.push_str(&format!(
            "    {}. {} - {}\n",
            i + 1,
            g.kind,
            format_group_reach(g)
        ));
    }
    if groups.len() > shown {
        b.push_str(&format!(
            "    ... and {} more (see Manual follow-up or --json)\n",
            groups.len() - shown
        ));
    }
}

fn format_group_reach(g: &ManualGroup) -> String {
    let mut parts = Vec::new();
    if g.file_count > 0 {
        parts.push(count_word(g.file_count, "file"));
    }
    if g.route_count > 0 {
        parts.push(count_word(g.route_count, "route"));
    }
    if g.count > g.file_count || g.file_count == 0 {
        parts.push(count_word(g.count, "item"));
    }
    let reach = parts.join(", ");
    if g.files.is_empty() {
        return reach;
    }
    let (sample, suffix) = if g.files.len() > MAX_DISPLAY_FILES {
        (
            &g.files[..MAX_DISPLAY_FILES],
            format!(", +{} more", g.files.len() - MAX_DISPLAY_FILES),
        )
    } else {
        (&g.files[..], String::new())
    };
    format!("{reach} ({}{suffix})", sample.join(", "))
}

fn count_word(n: usize, singular: &str) -> String {
    if n == 1 {
        format!("1 {singular}")
    } else {
        format!("{n} {singular}s")
    }
}
