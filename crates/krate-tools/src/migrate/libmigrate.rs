//! React library migrations (Go's reactkonva.go, framermotion.go, lenis.go
//! and reactthree.go): react-konva to @krate/konva, framer-motion to
//! @krate/motion, lenis to @krate/scroll and @react-three/fiber with drei to
//! @krate/three. A module that uses an API the Krate package lacks keeps the
//! original library and is reported.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};

use krate_config::json::Json;

use super::gojson::{decode_any, empty_object, get, marshal_package_json, set, string};
use super::is_module_source;
use super::nextroutes::replace_module;
use super::packagedeps::spec_or_latest;
use super::types::{FileKind, ManualItem, PlannedFile, Report, Severity};
use super::util::{fp, go_re, join, quote_meta, re};

re!(
    THREE_IMPORT_STMT,
    r#"(?m)^[ \t]*(import|export)\s+((?:type\s+)?[\w$*{}\s,]*?)\s*from\s*["']([^"'\n]+)["']"#
);
re!(
    KONVA_BARE_IMPORT,
    r#"(?:\bimport\s*\(?|\brequire\s*\()\s*["']([^"'\n]+)["']"#
);

fn file_label(f: &PlannedFile) -> &str {
    if f.source.is_empty() {
        &f.target
    } else {
        &f.source
    }
}

fn plural(n: usize, word: &str) -> String {
    if n == 1 {
        format!("1 {word}")
    } else {
        format!("{n} {word}s")
    }
}

fn unique_sorted(v: &[String]) -> Vec<String> {
    v.iter()
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// The package a bare specifier names ("" for relative or URL specifiers).
fn bare_specifier_package(spec: &str) -> String {
    if spec.is_empty()
        || spec.starts_with('.')
        || spec.starts_with('/')
        || spec.starts_with('~')
        || spec.contains(':')
    {
        return String::new();
    }
    let parts: Vec<&str> = spec.split('/').collect();
    if spec.starts_with('@') {
        if parts.len() < 2 || parts[0] == "@" {
            return String::new();
        }
        return format!("{}/{}", parts[0], parts[1]);
    }
    parts[0].to_string()
}

/// Parsed import/re-export entry used by library migrations.
struct ParsedImport {
    specifier: String,
    names: Vec<String>,
    all: bool,
}

/// Extracts imports and re-exports using Oxc AST, falling back to regex only
/// when the file does not parse cleanly.
fn parsed_imports(src: &str, path_hint: &str) -> Vec<ParsedImport> {
    if let Some(imports) = super::ast::collect_module_imports(src, path_hint) {
        return imports
            .into_iter()
            .map(|imp| {
                let mut names = imp.names;
                if let Some(ns) = imp.namespace {
                    let member =
                        go_re(&format!(r"\b{}\s*\.\s*([A-Za-z_$][\w$]*)", quote_meta(&ns)));
                    for m in member.captures_iter(src) {
                        let n = m[1].to_string();
                        if !names.contains(&n) {
                            names.push(n);
                        }
                    }
                }
                ParsedImport {
                    specifier: imp.specifier,
                    names,
                    all: imp.is_star,
                }
            })
            .collect();
    }
    let mut out = Vec::new();
    for m in THREE_IMPORT_STMT.captures_iter(src) {
        let (kind, clause, spec) = (&m[1], &m[2], &m[3]);
        if kind == "export" && !clause.contains('{') && !clause.contains('*') {
            continue;
        }
        let (names, all) = three_clause_names(src, clause);
        out.push(ParsedImport {
            specifier: spec.to_string(),
            names,
            all,
        });
    }
    out
}

/// The names an import or export clause brings in, or all for `*`.
fn three_clause_names(src: &str, clause: &str) -> (Vec<String>, bool) {
    let clause = clause.trim();
    if clause.starts_with("type ") || clause.starts_with("type{") {
        return (Vec::new(), false);
    }
    if clause == "*" {
        return (Vec::new(), true);
    }
    let mut names: Vec<String> = Vec::new();
    if let Some(i) = clause.find("* as ") {
        let mut ns = clause[i + 5..].trim().trim_matches(',').trim();
        if let Some(j) = ns.find([' ', ',', '{']) {
            ns = &ns[..j];
        }
        let member = go_re(&format!(r"\b{}\s*\.\s*([A-Za-z_$][\w$]*)", quote_meta(ns)));
        for m in member.captures_iter(src) {
            let n = m[1].to_string();
            if !names.contains(&n) {
                names.push(n);
            }
        }
        return (names, false);
    }
    let (open, close) = (clause.find('{'), clause.rfind('}'));
    let (Some(open), Some(close)) = (open, close) else {
        if !clause.is_empty() {
            names.push("default".into());
        }
        return (names, false);
    };
    if close < open {
        if !clause.is_empty() {
            names.push("default".into());
        }
        return (names, false);
    }
    let head = clause[..open].trim();
    if !head.strip_suffix(',').unwrap_or(head).trim().is_empty() {
        names.push("default".into());
    }
    for spec in clause[open + 1..close].split(',') {
        let spec = spec.trim();
        if spec.is_empty() || spec.starts_with("type ") {
            continue;
        }
        names.push(
            spec.split_once(" as ")
                .map_or(spec, |(a, _)| a.trim())
                .to_string(),
        );
    }
    (names, false)
}

/// Whether an installed package depends (or peer-depends) on module.
fn based_on(root: &str, module: &'static str) -> impl Fn(&str) -> bool {
    let root = root.to_string();
    let cache: RefCell<HashMap<String, bool>> = RefCell::new(HashMap::new());
    move |pkg: &str| {
        if let Some(v) = cache.borrow().get(pkg) {
            return *v;
        }
        let mut found = false;
        let mut dir = root.clone();
        loop {
            if let Ok(data) = std::fs::read(fp::join(&[&dir, "node_modules", pkg, "package.json"]))
            {
                if let Ok(m) = krate_config::json::parse(&data) {
                    let has = |k: &str| matches!(m.get(k), Some(Json::Object(o)) if o.iter().any(|(n, _)| n == module));
                    found = has("dependencies") || has("peerDependencies");
                }
                break;
            }
            let parent = fp::dir(&dir);
            if parent == dir {
                break;
            }
            dir = parent;
        }
        cache.borrow_mut().insert(pkg.to_string(), found);
        found
    }
}

/// Adds module to the planned package.json, or a manual item when the plan
/// does not update package.json and the project lacks it.
fn add_krate_dependency(rep: &mut Report, root: &str, module: &str, replaces: &str, reason: &str) {
    let specs = rep.specs.clone();
    for f in rep.files.iter_mut() {
        if f.kind != FileKind::Package || f.content.is_empty() {
            continue;
        }
        let Some(mut pkg) = decode_any(&f.content) else {
            break;
        };
        let mut deps = match pkg.get("dependencies") {
            Some(d @ Json::Object(_)) => d.clone(),
            _ => empty_object(),
        };
        if get(&deps, module).is_some() {
            return;
        }
        let spec = spec_or_latest(specs.as_ref(), module);
        set(&mut deps, module, string(&spec));
        set(&mut pkg, "dependencies", deps);
        let out = marshal_package_json(&f.content, &pkg);
        f.content = out.into_bytes();
        f.rewrites.push(format!(
            "dependencies added: {module}@{spec} (replaces {replaces})"
        ));
        return;
    }
    if std::fs::read_to_string(join(root, "package.json"))
        .is_ok_and(|d| d.contains(&format!("\"{module}\"")))
    {
        return;
    }
    rep.manual(
        "package.json",
        reason,
        format!("pnpm add {module} (or re-run without --no-update-package)"),
    );
}

struct Scan {
    idx: usize,
    names: Vec<String>,
    blockers: Vec<String>,
}

fn kept_items(
    rep: &mut Report,
    scans: &[Scan],
    blocked: &[usize],
    lib: &str,
    krate: &str,
    reason_head: &str,
    hint: &str,
) {
    for &b in blocked {
        let s = &scans[b];
        let label = file_label(&rep.files[s.idx]).to_string();
        for bl in &s.blockers {
            rep.manual.push(ManualItem {
                source: label.clone(),
                reason: format!("{reason_head}: this module {bl}"),
                hint: hint.to_string(),
                severity: Severity::Advisory,
            });
        }
    }
    rep.warn(format!(
        "kept {lib} in {}: {} use APIs {krate} does not provide (listed under manual items)",
        plural(scans.len(), "module"),
        plural(blocked.len(), "module")
    ));
}

const REACT_KONVA: &str = "react-konva";
const KRATE_KONVA: &str = "@krate/konva";
const REACT_KONVA_CORE: [&str; 4] = [
    "react-konva/lib/ReactKonvaCore",
    "react-konva/es/ReactKonvaCore",
    "react-konva/lib/ReactKonvaCore.js",
    "react-konva/es/ReactKonvaCore.js",
];

fn krate_konva_name(n: &str) -> bool {
    matches!(
        n,
        "Stage"
            | "Layer"
            | "FastLayer"
            | "Group"
            | "Label"
            | "Rect"
            | "Circle"
            | "Ellipse"
            | "Wedge"
            | "Line"
            | "Sprite"
            | "Image"
            | "Text"
            | "TextPath"
            | "Star"
            | "Ring"
            | "Arc"
            | "Tag"
            | "Path"
            | "RegularPolygon"
            | "Arrow"
            | "Shape"
            | "Transformer"
            | "useStrictMode"
            | "useContextBridge"
            | "version"
            | "KonvaNodeEvents"
            | "KonvaNodeComponent"
            | "StageProps"
    )
}

fn is_react_konva(spec: &str) -> bool {
    spec == REACT_KONVA || REACT_KONVA_CORE.contains(&spec)
}

/// Moves react-konva canvas modules to @krate/konva when every API they use
/// exists there.
pub(crate) fn migrate_react_konva(rep: &mut Report, root: &str) {
    let konva_based = based_on(root, REACT_KONVA);
    let mut scans: Vec<Scan> = Vec::new();
    for (idx, f) in rep.files.iter().enumerate() {
        if f.content.is_empty()
            || f.kind.is(&[FileKind::Public, FileKind::Package])
            || !is_module_source(file_label(f))
        {
            continue;
        }
        let src = f.text();
        let imports = parsed_imports(&src, file_label(f));
        let mentions = imports.iter().any(|imp| {
            let pkg = bare_specifier_package(&imp.specifier);
            !pkg.is_empty() && pkg != "konva" && konva_based(&pkg)
        });
        if !src.contains(REACT_KONVA) && !mentions {
            continue;
        }
        let mut scan = Scan {
            idx,
            names: Vec::new(),
            blockers: Vec::new(),
        };
        let mut uses = false;
        for imp in &imports {
            let spec = imp.specifier.as_str();
            if is_react_konva(spec) {
                uses = true;
                if !imp.all {
                    scan.names.extend(imp.names.clone());
                }
            } else if spec.starts_with("react-konva/") {
                uses = true;
                scan.blockers.push(format!(
                    "imports {spec}; @krate/konva provides the react-konva package root"
                ));
            } else {
                let pkg = bare_specifier_package(spec);
                if !pkg.is_empty() && pkg != REACT_KONVA && konva_based(&pkg) {
                    scan.blockers
                        .push(format!("imports {pkg}, which is built on react-konva"));
                }
            }
        }
        if KONVA_BARE_IMPORT
            .captures_iter(&src)
            .any(|m| is_react_konva(&m[1]))
        {
            uses = true;
        }
        for n in scan.names.clone() {
            if krate_konva_name(&n) {
                continue;
            }
            let reason = if n == "KonvaRenderer" {
                "@krate/konva has no React reconciler"
            } else {
                "@krate/konva does not export it"
            };
            scan.blockers
                .push(format!("uses {n} from react-konva: {reason}"));
        }
        if !uses && scan.blockers.is_empty() {
            continue;
        }
        scans.push(scan);
    }
    let uses_react_konva = scans
        .iter()
        .any(|s| !s.names.is_empty() || rep.files[s.idx].text().contains(REACT_KONVA));
    if !uses_react_konva {
        return;
    }
    let blocked: Vec<usize> = (0..scans.len())
        .filter(|&i| !scans[i].blockers.is_empty())
        .collect();
    if !blocked.is_empty() {
        kept_items(
            rep,
            &scans,
            &blocked,
            "react-konva",
            KRATE_KONVA,
            "react-konva stays (a real-React island that ships React and react-dom)",
            "replace that API (konva's own classes work through refs in @krate/konva), then re-run the migration to move the canvas modules to @krate/konva; see https://krate.js.org/docs/features/konva/",
        );
        return;
    }
    let mut all = Vec::new();
    for s in &scans {
        let f = &mut rep.files[s.idx];
        let mut src = replace_module(&f.text(), REACT_KONVA, KRATE_KONVA);
        for m in REACT_KONVA_CORE {
            src = replace_module(&src, m, KRATE_KONVA);
        }
        f.set_text(src);
        let names = unique_sorted(&s.names);
        all.extend(names.iter().cloned());
        let mut note = "rewrote react-konva imports to @krate/konva".to_string();
        if !names.is_empty() {
            note.push_str(&format!(" ({})", names.join(", ")));
        }
        f.rewrites.push(format!("{note}: the canvas renders without React (as a Preact island in a \"use client\" component) instead of running in a real-React island"));
    }
    let all = unique_sorted(&all);
    let mut msg = format!(
        "moved {} from react-konva to @krate/konva",
        plural(scans.len(), "module")
    );
    if !all.is_empty() {
        msg.push_str(&format!(" ({})", all.join(", ")));
    }
    rep.warn(format!("{msg}; konva stays a dependency, and keep react-konva installed while a real-React island renders a canvas module: the build runs @krate/konva there as react-konva"));
    add_krate_dependency(
        rep,
        root,
        KRATE_KONVA,
        "react-konva",
        "the canvas modules now import @krate/konva, which is not a dependency yet",
    );
}

const KRATE_MOTION: &str = "@krate/motion";
const MOTION_MODULES: [&str; 6] = [
    "framer-motion",
    "motion/react",
    "framer-motion/dom",
    "motion",
    "motion/react-m",
    "framer-motion/m",
];

fn krate_motion_name(n: &str) -> bool {
    const NAMES: &str = "motion m AnimatePresence MotionConfig LayoutGroup LazyMotion Reorder domAnimation domMax domMin useMotionValue useTransform useSpring useVelocity useScroll useInView useAnimate useAnimation useAnimationControls useMotionValueEvent useMotionTemplate useReducedMotion useTime useAnimationFrame useCycle useDragControls usePresence useIsPresent useWillChange animate stagger scroll scrollInfo inView hover press motionValue MotionValue isMotionValue transform interpolate mix wrap clamp progress frame cancelFrame frameData frameSteps spring inertia keyframes animationControls easeIn easeOut easeInOut circIn circOut circInOut backIn backOut backInOut anticipate cubicBezier steps linear mirrorEasing reverseEasing animateValue MotionGlobalConfig DragControls transformValue delay distance distance2D pipe noop isValidMotionProp isDragActive Variants Variant Transition TargetAndTransition MotionProps MotionStyle HTMLMotionProps SVGMotionProps PanInfo AnimationPlaybackControls AnimationScope Easing EasingDefinition MotionComponent VariantLabels LegacyAnimationControls Point EventInfo SpringOptions ScrollOffset ScrollInfo";
    NAMES.split(' ').any(|x| x == n)
}

fn framer_unsupported(n: &str) -> Option<&'static str> {
    Some(match n {
        "useAnimatedState" => "it is not a public Motion API",
        "useInstantLayoutTransition" => "@krate/motion has no instant layout transitions",
        "useResetProjection" => "@krate/motion has no projection reset",
        "MotionConfigContext" | "PresenceContext" | "LayoutGroupContext" | "MotionContext" => {
            "@krate/motion has no React contexts in Krate pages"
        }
        "useDomEvent" => "use addEventListener in an effect",
        "useAnimateMini" => "use useAnimate",
        "animateMini" => "use animate",
        "AnimateSharedLayout" => "use LayoutGroup",
        _ => return None,
    })
}

/// Moves framer-motion modules to @krate/motion when every API they use
/// exists there.
pub(crate) fn migrate_framer_motion(rep: &mut Report, root: &str) {
    let mut scans: Vec<Scan> = Vec::new();
    for (idx, f) in rep.files.iter().enumerate() {
        if f.content.is_empty()
            || f.kind.is(&[FileKind::Public, FileKind::Package])
            || !is_module_source(file_label(f))
        {
            continue;
        }
        let src = f.text();
        if !(src.contains("framer-motion") || src.contains("\"motion") || src.contains("'motion")) {
            continue;
        }
        let mut scan = Scan {
            idx,
            names: Vec::new(),
            blockers: Vec::new(),
        };
        let mut uses = false;
        for imp in parsed_imports(&src, file_label(f)) {
            let spec = imp.specifier.as_str();
            if MOTION_MODULES.contains(&spec) {
                uses = true;
                if !imp.all {
                    scan.names.extend(imp.names);
                }
            } else if spec.starts_with("framer-motion/") || spec.starts_with("motion/") {
                uses = true;
                scan.blockers.push(format!("imports {spec}; @krate/motion provides framer-motion, motion/react and the vanilla motion entry"));
            }
        }
        if KONVA_BARE_IMPORT
            .captures_iter(&src)
            .any(|m| MOTION_MODULES.contains(&&m[1]))
        {
            uses = true;
        }
        for n in scan.names.clone() {
            if krate_motion_name(&n) {
                continue;
            }
            let reason = framer_unsupported(&n).unwrap_or("@krate/motion does not export it");
            scan.blockers
                .push(format!("uses {n} from framer-motion: {reason}"));
        }
        if uses {
            scans.push(scan);
        }
    }
    if scans.is_empty() {
        return;
    }
    let blocked: Vec<usize> = (0..scans.len())
        .filter(|&i| !scans[i].blockers.is_empty())
        .collect();
    if !blocked.is_empty() {
        kept_items(
            rep,
            &scans,
            &blocked,
            "framer-motion",
            KRATE_MOTION,
            "framer-motion stays (its components run as islands with motion's React code)",
            "replace that API, then re-run the migration to move the animated modules to @krate/motion; see https://krate.js.org/docs/features/motion/",
        );
        return;
    }
    let mut all = Vec::new();
    for s in &scans {
        let f = &mut rep.files[s.idx];
        let mut src = f.text();
        for m in MOTION_MODULES {
            src = replace_module(&src, m, KRATE_MOTION);
        }
        f.set_text(src);
        let names = unique_sorted(&s.names);
        all.extend(names.iter().cloned());
        let mut note = "rewrote framer-motion imports to @krate/motion".to_string();
        if !names.is_empty() {
            note.push_str(&format!(" ({})", names.join(", ")));
        }
        f.rewrites.push(format!("{note}: motion elements compile to plain elements in Krate pages (a Preact island in a \"use client\" component) instead of running motion's React code"));
    }
    let all = unique_sorted(&all);
    let mut msg = format!(
        "moved {} from framer-motion to @krate/motion",
        plural(scans.len(), "module")
    );
    if !all.is_empty() {
        msg.push_str(&format!(" ({})", all.join(", ")));
    }
    rep.warn(format!("{msg}; remove framer-motion and motion from the dependencies once nothing else imports them"));
    add_krate_dependency(
        rep,
        root,
        KRATE_MOTION,
        "framer-motion",
        "the animated modules now import @krate/motion, which is not a dependency yet",
    );
}

const KRATE_SCROLL: &str = "@krate/scroll";

re!(
    LENIS_IMPORT_STMT,
    r#"(?m)^([ \t]*import\s+)((?:type\s+)?[\w$*{}\s,]*?)(\s*from\s*["'])(lenis(?:/[\w./-]+)?|@studio-freight/(?:react-)?lenis(?:/[\w./-]+)?)(["'])"#
);
re!(
    LENIS_SIDE_EFFECT_IMPORT,
    r#"(?m)^([ \t]*import\s*["'])(lenis/dist/lenis\.css|@studio-freight/lenis/dist/lenis\.css)(["'])"#
);

fn lenis_target(spec: &str) -> Option<&'static str> {
    match spec {
        "lenis/snap" => Some("@krate/scroll/snap"),
        "lenis/dist/lenis.css" | "@studio-freight/lenis/dist/lenis.css" => {
            Some("@krate/scroll/style.css")
        }
        _ => None,
    }
}

fn krate_scroll_name(n: &str) -> bool {
    matches!(
        n,
        "Lenis"
            | "default"
            | "LenisOptions"
            | "ScrollToOptions"
            | "ScrollCallback"
            | "VirtualScrollCallback"
            | "VirtualScrollData"
            | "EasingFunction"
            | "Orientation"
            | "GestureOrientation"
            | "LenisEvent"
            | "Scrolling"
            | "UserData"
            | "ReactLenis"
            | "useLenis"
            | "LenisContext"
            | "LenisProps"
            | "LenisRef"
            | "LenisContextValue"
    )
}

/// The @krate/scroll clause of a lenis/react import and the names it uses.
fn rewrite_lenis_react_clause(clause: &str) -> (String, Vec<String>) {
    let mut clause = clause.trim().to_string();
    let type_only = clause.starts_with("type ");
    if type_only {
        clause = clause["type ".len()..].trim().to_string();
    }
    let (def, named) = match clause.find('{') {
        Some(i) => (
            clause[..i].trim().trim_end_matches(',').trim().to_string(),
            clause[i..].to_string(),
        ),
        None => (clause.trim().to_string(), String::new()),
    };
    let (mut specs, mut names) = (Vec::new(), Vec::new());
    if !def.is_empty() && !def.starts_with('*') {
        specs.push(format!("ReactLenis as {def}"));
        names.push("default".to_string());
    } else if !def.is_empty() {
        return (clause, Vec::new());
    }
    if !named.is_empty() {
        let inner = named.trim().trim_start_matches('{').trim_end_matches('}');
        for part in inner.split(',') {
            let mut part = part.trim();
            if part.is_empty() {
                continue;
            }
            let mut prefix = "";
            if let Some(rest) = part.strip_prefix("type ") {
                prefix = "type ";
                part = rest.trim();
            }
            let fields: Vec<&str> = part.split_whitespace().collect();
            let imported = fields[0];
            let local = if fields.len() == 3 && fields[1] == "as" {
                fields[2]
            } else {
                imported
            };
            names.push(imported.to_string());
            if imported == "Lenis" || imported == "default" {
                specs.push(format!("{prefix}ReactLenis as {local}"));
            } else if imported == local {
                specs.push(format!("{prefix}{imported}"));
            } else {
                specs.push(format!("{prefix}{imported} as {local}"));
            }
        }
    }
    let mut out = format!("{{ {} }}", specs.join(", "));
    if type_only {
        out = format!("type {out}");
    }
    (out, names)
}

/// Rewrites lenis imports to @krate/scroll.
pub(crate) fn migrate_lenis(rep: &mut Report, root: &str) {
    let mut moved = 0;
    let mut used: Vec<String> = Vec::new();
    let mut items = Vec::new();
    for f in rep.files.iter_mut() {
        if f.content.is_empty()
            || f.kind.is(&[FileKind::Public, FileKind::Package])
            || !is_module_source(file_label(f))
        {
            continue;
        }
        let src = f.text();
        if !src.contains("lenis") {
            continue;
        }
        let mut changed = false;
        let mut blockers = Vec::new();
        let out = LENIS_IMPORT_STMT
            .replace_all(&src, |m: &regex::Captures| {
                let (head, clause, from, spec, close) = (&m[1], &m[2], &m[3], &m[4], &m[5]);
                if spec == "lenis" || spec == "@studio-freight/lenis" {
                    changed = true;
                    used.extend(three_clause_names(&src, clause).0);
                    return format!("{head}{clause}{from}{KRATE_SCROLL}{close}");
                }
                if spec == "lenis/react" || spec == "@studio-freight/react-lenis" {
                    changed = true;
                    let (nc, names) = rewrite_lenis_react_clause(clause);
                    used.extend(names);
                    if nc.contains('*') {
                        blockers.push(format!("imports {spec} as a namespace: its Lenis component is ReactLenis in @krate/scroll"));
                    }
                    return format!("{head}{nc}{from}{KRATE_SCROLL}{close}");
                }
                if let Some(target) = lenis_target(spec) {
                    changed = true;
                    return format!("{head}{clause}{from}{target}{close}");
                }
                blockers.push(format!("imports {spec}, which @krate/scroll does not provide (it has lenis, lenis/react and lenis/snap)"));
                m[0].to_string()
            })
            .into_owned();
        let out = LENIS_SIDE_EFFECT_IMPORT
            .replace_all(&out, |m: &regex::Captures| {
                changed = true;
                format!("{}{}{}", &m[1], lenis_target(&m[2]).unwrap_or(""), &m[3])
            })
            .into_owned();
        let label = file_label(f).to_string();
        for b in blockers {
            items.push(ManualItem::new(
                &label,
                format!("lenis: this module {b}"),
                "use the @krate/scroll API; see https://krate.js.org/docs/features/smooth-scroll/",
            ));
        }
        if !changed {
            continue;
        }
        f.set_text(out);
        f.rewrites.push("rewrote lenis imports to @krate/scroll: smooth scrolling without React, through the SPA router".into());
        moved += 1;
    }
    rep.manual.extend(items);
    if moved == 0 {
        return;
    }
    for n in unique_sorted(&used) {
        if !krate_scroll_name(&n) {
            rep.warn(format!(
                "lenis: {n} is imported from lenis but @krate/scroll does not export it"
            ));
        }
    }
    rep.warn(format!("moved {} from lenis to @krate/scroll; remove lenis from package.json once nothing else imports it", plural(moved, "module")));
    add_krate_dependency(
        rep,
        root,
        KRATE_SCROLL,
        "lenis",
        "the smooth scroll modules now import @krate/scroll, which is not a dependency yet",
    );
}

const FIBER: &str = "@react-three/fiber";
const DREI: &str = "@react-three/drei";
const KRATE_THREE: &str = "@krate/three";
const KRATE_DREI: &str = "@krate/three/drei";

fn krate_fiber_name(n: &str) -> bool {
    const NAMES: &str = "Canvas useThree useFrame useLoader useGraph useStore useInstanceHandle extend createPortal createRoot unmountComponentAtNode applyProps getRootState dispose buildGraph flushSync act context _roots invalidate advance addEffect addAfterEffect addTail flushGlobalEffects events createEvents createPointerEvents ReactThreeFiber ThreeElements ThreeElement ThreeToJSXElements ThreeEvent CanvasProps Intersection DomEvent Events EventHandlers FilterFunction ComputeFunction EventManager GlobalRenderCallback GlobalEffectType AttachFnType AttachType Args InstanceProps Instance ConstructorRepresentation Catalogue GLProps CameraProps RenderProps ReconcilerRoot Subscription Dpr Size Viewport RenderCallback Frameloop Performance Renderer XRManager RootState RootStore ObjectMap Camera Disposable TrackedPromise LoaderResult Extensions MathRepresentation VectorRepresentation MathTypes MathType MathProps Vector2 Vector3 Vector4 Color Layers Quaternion Euler Matrix3 Matrix4 RaycastableRepresentation EventProps ReactProps ElementProps";
    NAMES.split(' ').any(|x| x == n)
}

const KRATE_DREI_NAMES: [&str; 7] = [
    "OrbitControls",
    "Environment",
    "Lightformer",
    "useGLTF",
    "OrbitControlsProps",
    "EnvironmentProps",
    "LightformerProps",
];

fn drei_value_names() -> String {
    let mut v: Vec<&str> = KRATE_DREI_NAMES
        .iter()
        .copied()
        .filter(|n| !n.ends_with("Props"))
        .collect();
    v.sort();
    v.join(", ")
}

re!(
    DREI_ENVIRONMENT_UNSUPPORTED,
    r"<Environment\b[^>]*?\s(preset|files|ground|path|extensions)\s*="
);

struct ThreeScan {
    idx: usize,
    uses: Vec<(&'static str, String)>,
    blockers: Vec<String>,
}

/// Moves @react-three/fiber and drei modules to @krate/three when every
/// API they use exists there.
pub(crate) fn migrate_react_three(rep: &mut Report, root: &str) {
    let fiber_based = based_on(root, FIBER);
    let mut scans: Vec<ThreeScan> = Vec::new();
    for (idx, f) in rep.files.iter().enumerate() {
        if f.content.is_empty()
            || f.kind.is(&[FileKind::Public, FileKind::Package])
            || !is_module_source(file_label(f))
        {
            continue;
        }
        let src = f.text();
        let imports = parsed_imports(&src, file_label(f));
        let mentions = imports.iter().any(|imp| {
            let pkg = bare_specifier_package(&imp.specifier);
            !pkg.is_empty() && fiber_based(&pkg)
        });
        if !src.contains("@react-three/") && !mentions {
            continue;
        }
        let mut scan = ThreeScan {
            idx,
            uses: Vec::new(),
            blockers: Vec::new(),
        };
        for imp in imports {
            let spec = imp.specifier.as_str();
            if spec == FIBER || spec == DREI {
                if imp.all {
                    if spec == DREI {
                        scan.blockers.push(format!(
                            "re-exports all of @react-three/drei; @krate/three/drei has only {}",
                            drei_value_names()
                        ));
                    }
                    continue;
                }
                let module: &'static str = if spec == FIBER { FIBER } else { DREI };
                scan.uses.extend(imp.names.into_iter().map(|n| (module, n)));
            } else {
                let pkg = bare_specifier_package(spec);
                if !pkg.is_empty()
                    && pkg != FIBER
                    && pkg != DREI
                    && (pkg.starts_with("@react-three/") || fiber_based(&pkg))
                {
                    scan.blockers.push(format!(
                        "imports {pkg}, which is built on @react-three/fiber"
                    ));
                }
            }
        }
        if go_re(&format!(r#"["']{}/"#, quote_meta(DREI))).is_match(&src) {
            scan.blockers.push("imports a @react-three/drei subpath; @krate/three/drei provides only the package root".into());
        }
        for (module, name) in scan.uses.clone() {
            if module == FIBER {
                if !krate_fiber_name(&name) {
                    let reason = if name == "reconciler" {
                        "@krate/three has no React reconciler"
                    } else {
                        "@krate/three does not export it"
                    };
                    scan.blockers
                        .push(format!("uses {name} from @react-three/fiber: {reason}"));
                }
            } else if !KRATE_DREI_NAMES.contains(&name.as_str()) {
                scan.blockers.push(format!("uses {name} from @react-three/drei, which @krate/three/drei does not provide (it has {})", drei_value_names()));
            } else if name == "Environment"
                && let Some(m) = DREI_ENVIRONMENT_UNSUPPORTED.captures(&src)
            {
                scan.blockers.push(format!("uses <Environment {}>; @krate/three/drei's Environment renders children (Lightformers) or a map, without HDR files, presets or ground projection", &m[1]));
            }
        }
        if scan.uses.is_empty() && scan.blockers.is_empty() {
            continue;
        }
        scans.push(scan);
    }
    if scans.is_empty() || !scans.iter().any(|s| !s.uses.is_empty()) {
        return;
    }
    let blocked: Vec<usize> = (0..scans.len())
        .filter(|&i| !scans[i].blockers.is_empty())
        .collect();
    if !blocked.is_empty() {
        for &b in &blocked {
            let s = &scans[b];
            let label = file_label(&rep.files[s.idx]).to_string();
            for bl in &s.blockers {
                rep.manual.push(ManualItem {
                    source: label.clone(),
                    reason: format!("@react-three/fiber stays (a real-React island that ships React and react-dom): this module {bl}"),
                    hint: "replace that API (three.js classes work with extend() in @krate/three), then re-run the migration to move the 3D modules to @krate/three; see https://krate.js.org/docs/features/three/".into(),
                    severity: Severity::Advisory,
                });
            }
        }
        rep.warn(format!("kept @react-three/fiber in {}: {} use APIs @krate/three does not provide (listed under manual items)", plural(scans.len(), "module"), plural(blocked.len(), "module")));
        return;
    }
    let mut drei_used: Vec<String> = Vec::new();
    for s in &scans {
        let mut names = Vec::new();
        for (module, name) in &s.uses {
            if *module == DREI && !drei_used.contains(name) {
                drei_used.push(name.clone());
            }
            names.push(name.clone());
        }
        let f = &mut rep.files[s.idx];
        let src = replace_module(
            &replace_module(&f.text(), FIBER, KRATE_THREE),
            DREI,
            KRATE_DREI,
        );
        f.set_text(src);
        f.rewrites.push(format!("rewrote @react-three/fiber and @react-three/drei imports to @krate/three ({}): the scene compiles with the page instead of running in a real-React island", unique_sorted(&names).join(", ")));
    }
    drei_used.sort();
    let mut msg = format!(
        "moved {} from @react-three/fiber to @krate/three",
        plural(scans.len(), "module")
    );
    if !drei_used.is_empty() {
        msg.push_str(&format!(
            " and {} from @react-three/drei to @krate/three/drei",
            drei_used.join(", ")
        ));
    }
    rep.warn(format!("{msg}; keep @react-three/fiber and @react-three/drei installed while a real-React island renders a 3D module: the build runs @krate/three there as fiber"));
    add_krate_dependency(
        rep,
        root,
        KRATE_THREE,
        "@react-three/fiber and @react-three/drei",
        "the 3D modules now import @krate/three, which is not a dependency yet",
    );
}
