//! The free-form `checks` block: the parsed check config and its validation
//! (Go internal/check config.go FromMap, DefaultConfig) and the unknown-key
//! report (UnknownKeys). Running the rules belongs to the quality-check port.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::gotype::Any;
use crate::json::go_quote;
use crate::paths;

/// Go's check.Severity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum Severity {
    /// Disables the rule.
    #[default]
    Off,
    Warning,
    Error,
}

impl Severity {
    /// Go's ParseSeverity: unknown text is Off.
    pub fn parse(s: &str) -> Severity {
        match s.trim().to_lowercase().as_str() {
            "error" | "err" => Severity::Error,
            "warning" | "warn" => Severity::Warning,
            _ => Severity::Off,
        }
    }
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Off => "off",
        })
    }
}

/// Go's check.Config: which built-in rules run and how findings are reported.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CheckConfig {
    /// False when checks are disabled entirely.
    pub active: bool,
    /// Category ("a11y", "seo", "perf") to severity. Absent means default.
    pub categories: BTreeMap<String, Severity>,
    /// Full rule id to severity override.
    pub rules: BTreeMap<String, Severity>,
    /// Rule ids to suppress.
    pub ignore: BTreeSet<String>,
    /// Per-route budgets in bytes; 0 disables.
    pub js_budget_bytes: i64,
    pub hydration_budget_bytes: i64,
    pub island_budget_bytes: i64,
    pub route_budget_bytes: i64,
    /// The minimum severity that makes a check run fail.
    pub fail_on: Severity,
    /// Custom rule module paths, relative to root.
    pub custom: Vec<String>,
    pub root: String,
    pub env: Option<BTreeMap<String, String>>,
    /// Known site routes for the broken-link rule; filled by the build.
    pub routes: BTreeSet<String>,
}

impl CheckConfig {
    /// Go's DefaultConfig: active, every category on, failOn=error.
    pub fn default_config() -> CheckConfig {
        CheckConfig {
            active: true,
            fail_on: Severity::Error,
            ..Default::default()
        }
    }

    /// Go's customModules: custom rule paths resolved against root.
    pub fn custom_modules(&self) -> Vec<String> {
        self.custom
            .iter()
            .filter(|m| !m.is_empty())
            .map(|m| {
                if paths::is_abs(m) {
                    m.clone()
                } else {
                    paths::join2(&self.root, m)
                }
            })
            .collect()
    }

    /// Go's rulePolicy: whether a rule runs and its severity override (Off
    /// means none). Applies the ignore list, the rule override, then the
    /// category override.
    pub fn rule_policy(&self, id: &str, category: &str) -> (bool, Severity) {
        if self.ignore.contains(id) {
            return (false, Severity::Off);
        }
        if let Some(&sev) = self.rules.get(id) {
            return (sev != Severity::Off, sev);
        }
        if let Some(&sev) = self.categories.get(category) {
            return (sev != Severity::Off, sev);
        }
        (true, Severity::Off)
    }
}

/// The error from [`from_map`], with the config built up to that point (Go
/// returns both).
#[derive(Debug, Clone, PartialEq)]
pub struct FromMapError {
    pub message: String,
    pub partial: Box<CheckConfig>,
}

impl fmt::Display for FromMapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for FromMapError {}

const CATEGORIES: [&str; 3] = ["a11y", "seo", "perf"];

fn severity_value(v: &Any) -> Result<Severity, String> {
    match v {
        Any::String(s) => {
            let sev = Severity::parse(s);
            if sev == Severity::Off && !s.trim().eq_ignore_ascii_case("off") {
                return Err(format!(
                    "unknown severity {} (expected error|warning|off)",
                    go_quote(s)
                ));
            }
            Ok(sev)
        }
        other => Err(format!(
            "expected severity string, got {}",
            other.go_type_name()
        )),
    }
}

fn parse_fail_on(s: &str) -> Result<Severity, String> {
    match Severity::parse(s) {
        sev @ (Severity::Error | Severity::Warning) => Ok(sev),
        _ if s.trim().eq_ignore_ascii_case("off") => Err("\"off\" is not a valid failOn value (valid values: \"error\", \"warning\"); to run no checks set checks.enabled to false".into()),
        _ => Err(format!(
            "unknown value {} (valid values: \"error\", \"warning\")",
            go_quote(s)
        )),
    }
}

fn number_value(v: &Any) -> Result<f64, String> {
    match v {
        Any::Number(n) => Ok(*n),
        other => Err(format!("expected number, got {}", other.go_type_name())),
    }
}

/// Go's int(float64) on amd64: out of range and NaN give the minimum value.
fn float_to_int(f: f64) -> i64 {
    if f.is_nan() || f >= 2f64.powi(63) || f < -(2f64.powi(63)) {
        i64::MIN
    } else {
        f as i64
    }
}

/// Go's check.FromMap: builds the config from the raw `checks` object. A
/// missing map leaves the gates inactive. Unknown keys are ignored. Go
/// ranges over maps, so which error comes first among several bad entries
/// is random there; this walks them in key order.
pub fn from_map(
    m: Option<&BTreeMap<String, Any>>,
    root: &str,
    env: Option<BTreeMap<String, String>>,
) -> Result<CheckConfig, FromMapError> {
    let mut cfg = CheckConfig::default_config();
    cfg.active = m.is_some();
    cfg.root = root.to_string();
    cfg.env = env;
    let Some(m) = m else {
        return Ok(cfg);
    };
    if let Some(Any::Bool(false)) = m.get("enabled") {
        return Ok(CheckConfig::default());
    }
    let fail = |cfg: CheckConfig, message: String| FromMapError {
        message,
        partial: Box::new(cfg),
    };

    for cat in CATEGORIES {
        let Some(v) = m.get(cat) else { continue };
        if let Any::Bool(b) = v {
            if !*b {
                cfg.categories.insert(cat.to_string(), Severity::Off);
            }
            continue;
        }
        match severity_value(v) {
            Ok(sev) => {
                cfg.categories.insert(cat.to_string(), sev);
            }
            Err(e) => return Err(fail(cfg, format!("checks.{cat}: {e}"))),
        }
    }

    if let Some(raw) = m.get("rules") {
        let Any::Object(rules) = raw else {
            let msg = format!("checks.rules: expected object, got {}", raw.go_type_name());
            return Err(fail(cfg, msg));
        };
        for (id, v) in rules {
            if let Any::Bool(b) = v {
                if *b {
                    cfg.rules.remove(id);
                } else {
                    cfg.rules.insert(id.clone(), Severity::Off);
                }
                continue;
            }
            match severity_value(v) {
                Ok(sev) => {
                    cfg.rules.insert(id.clone(), sev);
                }
                Err(e) => return Err(fail(cfg, format!("checks.rules.{id}: {e}"))),
            }
        }
    }

    if let Some(raw) = m.get("ignore") {
        let Any::Array(arr) = raw else {
            let msg = format!("checks.ignore: expected array, got {}", raw.go_type_name());
            return Err(fail(cfg, msg));
        };
        for (i, item) in arr.iter().enumerate() {
            let Any::String(s) = item else {
                let msg = format!(
                    "checks.ignore[{i}]: expected string, got {}",
                    item.go_type_name()
                );
                return Err(fail(cfg, msg));
            };
            cfg.ignore.insert(s.clone());
        }
    }

    if let Some(raw) = m.get("budget") {
        let Any::Object(budget) = raw else {
            let msg = format!("checks.budget: expected object, got {}", raw.go_type_name());
            return Err(fail(cfg, msg));
        };
        for key in ["hydration", "islandJS", "js", "route"] {
            let Some(v) = budget.get(key) else { continue };
            match number_value(v) {
                Ok(kb) => {
                    let bytes = float_to_int(kb * 1024.0);
                    match key {
                        "js" => cfg.js_budget_bytes = bytes,
                        "hydration" => cfg.hydration_budget_bytes = bytes,
                        "islandJS" => cfg.island_budget_bytes = bytes,
                        _ => cfg.route_budget_bytes = bytes,
                    }
                }
                Err(e) => return Err(fail(cfg, format!("checks.budget.{key}: {e}"))),
            }
        }
    }

    if let Some(v) = m.get("failOn") {
        let Any::String(s) = v else {
            let msg = format!("checks.failOn: expected string, got {}", v.go_type_name());
            return Err(fail(cfg, msg));
        };
        match parse_fail_on(s) {
            Ok(sev) => cfg.fail_on = sev,
            Err(e) => return Err(fail(cfg, format!("checks.failOn: {e}"))),
        }
    }

    if let Some(raw) = m.get("custom") {
        let Any::Array(arr) = raw else {
            let msg = format!("checks.custom: expected array, got {}", raw.go_type_name());
            return Err(fail(cfg, msg));
        };
        for (i, item) in arr.iter().enumerate() {
            let Any::String(s) = item else {
                let msg = format!(
                    "checks.custom[{i}]: expected string, got {}",
                    item.go_type_name()
                );
                return Err(fail(cfg, msg));
            };
            if !s.trim().is_empty() {
                cfg.custom.push(s.clone());
            }
        }
    }

    Ok(cfg)
}

const KNOWN_CHECKS_KEYS: &[&str] = &[
    "enabled", "a11y", "seo", "perf", "rules", "ignore", "budget", "failOn", "custom",
];
const KNOWN_BUDGET_KEYS: &[&str] = &["js", "hydration", "islandJS", "route"];

/// The built-in rule ids, sorted.
pub const KNOWN_RULE_IDS: &[&str] = &[
    "a11y/accessible-name",
    "a11y/aria-role",
    "a11y/broken-anchor",
    "a11y/color-contrast",
    "a11y/duplicate-id",
    "a11y/form-label",
    "a11y/heading-order",
    "a11y/img-alt",
    "a11y/landmark",
    "a11y/tabindex",
    "perf/hydration-budget",
    "perf/image-dims",
    "perf/island-budget",
    "perf/js-budget",
    "perf/route-budget",
    "seo/canonical",
    "seo/description",
    "seo/duplicate-meta",
    "seo/lang",
    "seo/og",
    "seo/og-image",
    "seo/broken-link",
    "seo/title",
];

/// An entry in `checks` that nothing reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownKey {
    pub path: String,
    pub suggestion: String,
}

/// Go's check.UnknownKeys.
pub fn unknown_keys(m: &BTreeMap<String, Any>) -> Vec<UnknownKey> {
    let mut out = Vec::new();
    for k in m.keys() {
        if !KNOWN_CHECKS_KEYS.contains(&k.as_str()) {
            out.push(UnknownKey {
                path: format!("checks.{k}"),
                suggestion: closest(k, KNOWN_CHECKS_KEYS),
            });
        }
    }
    if let Some(Any::Object(budget)) = m.get("budget") {
        for k in budget.keys() {
            if !KNOWN_BUDGET_KEYS.contains(&k.as_str()) {
                out.push(UnknownKey {
                    path: format!("checks.budget.{k}"),
                    suggestion: closest(k, KNOWN_BUDGET_KEYS),
                });
            }
        }
    }
    let mut check_id = |path: &str, id: &str| {
        let prefix = id.split('/').next().unwrap_or("");
        if matches!(prefix, "a11y" | "seo" | "perf") && !KNOWN_RULE_IDS.contains(&id) {
            out.push(UnknownKey {
                path: format!("{path}.{id}"),
                suggestion: closest(id, KNOWN_RULE_IDS),
            });
        }
    };
    if let Some(Any::Object(rules)) = m.get("rules") {
        for id in rules.keys() {
            check_id("checks.rules", id);
        }
    }
    if let Some(Any::Array(ignore)) = m.get("ignore") {
        for item in ignore {
            if let Any::String(id) = item {
                check_id("checks.ignore", id);
            }
        }
    }
    // Go uses sort.Slice (not stable); paths that tie keep insertion order here.
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

/// The member of set nearest to name (case-insensitive edit distance), or ""
/// when nothing is within two edits.
fn closest(name: &str, set: &[&str]) -> String {
    let mut best = String::new();
    let mut best_dist = 3;
    let lname = name.to_lowercase();
    for cand in set {
        let d = edit_distance(lname.as_bytes(), cand.to_lowercase().as_bytes());
        if d < best_dist || (d == best_dist && *cand < best.as_str()) {
            best = cand.to_string();
            best_dist = d;
        }
    }
    best
}

fn edit_distance(a: &[u8], b: &[u8]) -> usize {
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0; b.len() + 1];
    for i in 1..=a.len() {
        cur[0] = i;
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(src: &str) -> BTreeMap<String, Any> {
        let j = crate::json::parse(src.as_bytes()).unwrap();
        Any::from_json_lossy(&j).as_object().cloned().unwrap()
    }

    #[test]
    fn parses_a_full_block() {
        let m = map(
            r#"{"a11y":"warn","seo":false,"rules":{"a11y/img-alt":"off","x":true},
            "ignore":["seo/title"],"budget":{"js":1.5,"route":2},"failOn":"Warning",
            "custom":["a.ts"," "]}"#,
        );
        let c = from_map(Some(&m), "/p", None).unwrap();
        assert!(c.active);
        assert_eq!(c.categories["a11y"], Severity::Warning);
        assert_eq!(c.categories["seo"], Severity::Off);
        assert_eq!(c.rules["a11y/img-alt"], Severity::Off);
        assert!(!c.rules.contains_key("x"));
        assert_eq!(c.js_budget_bytes, 1536);
        assert_eq!(c.route_budget_bytes, 2048);
        assert_eq!(c.fail_on, Severity::Warning);
        assert_eq!(c.custom_modules(), vec!["/p/a.ts".to_string()]);
        assert_eq!(c.rule_policy("seo/title", "seo"), (false, Severity::Off));
        assert_eq!(c.rule_policy("seo/lang", "seo"), (false, Severity::Off));
        assert_eq!(c.rule_policy("perf/x", "perf"), (true, Severity::Off));
    }

    #[test]
    fn enabled_false_and_nil() {
        let m = map(r#"{"enabled":false,"failOn":"bogus"}"#);
        assert_eq!(
            from_map(Some(&m), "/p", None).unwrap(),
            CheckConfig::default()
        );
        assert!(!from_map(None, "/p", None).unwrap().active);
    }

    #[test]
    fn errors_keep_the_partial_config() {
        let m = map(r#"{"a11y":"error","failOn":"nope"}"#);
        let e = from_map(Some(&m), "/p", None).unwrap_err();
        assert_eq!(
            e.message,
            "checks.failOn: unknown value \"nope\" (valid values: \"error\", \"warning\")"
        );
        assert_eq!(e.partial.categories["a11y"], Severity::Error);
    }

    #[test]
    fn suggests_close_keys() {
        let mut m = BTreeMap::new();
        m.insert("failon".to_string(), Any::String("error".into()));
        let u = unknown_keys(&m);
        assert_eq!(u[0].path, "checks.failon");
        assert_eq!(u[0].suggestion, "failOn");
    }
}
