//! Which functions of a chunk have a port in Rust (`krate_js_rt::direct`).
//!
//! The bundler wrote which name of the chunk is which function of the runtime
//! (`krate-bundler/src/names.rs`). A port takes the place of its function
//! only when everything it shares with others is where it expects it; then
//! the JavaScript of that function is not compiled at all.

use std::collections::{BTreeMap, BTreeSet};

/// The names of one chunk.
#[derive(Clone, Debug, Default)]
pub struct Names {
    /// By the name in the chunk.
    pub is: BTreeMap<String, String>,
    /// Code of other functions that the minifier put into a function.
    pub has: Vec<(String, String)>,
    /// Hashes of the sources of the functions, by module and name.
    pub src: BTreeMap<String, String>,
}

impl Names {
    pub fn parse(text: &str) -> Names {
        let mut out = Names::default();
        for l in text.lines() {
            match l.split(' ').collect::<Vec<_>>()[..] {
                ["is", name, what] => {
                    out.is.insert(name.to_string(), what.to_string());
                }
                ["has", name, what] => out.has.push((name.to_string(), what.to_string())),
                ["src", what, hash] => {
                    out.src.insert(what.to_string(), hash.to_string());
                }
                _ => {}
            }
        }
        out
    }
}

/// The sources the ports were written against: the part of the direct code
/// that follows it, the function, its hash. The names are kept by hand, the
/// hashes by the test `the_ports_follow_their_sources` of `krate-bundler`.
pub const SOURCES: &str = include_str!("direct_sources.txt");

/// The parts of the direct code. Each needs the ones before the colon.
const PARTS: &[(&str, &[&str])] = &[
    ("signals", &[]),
    ("events", &["signals"]),
    ("nodes", &["signals"]),
    ("region", &["signals", "nodes"]),
    ("elements", &["signals", "nodes", "region"]),
    ("list", &["signals", "nodes", "region", "elements"]),
];

/// Parts whose sources are not those of this build, with the reason.
fn stale(names: &Names, callers: &BTreeMap<String, BTreeSet<String>>) -> BTreeMap<&'static str, String> {
    let mut out: BTreeMap<&'static str, String> = BTreeMap::new();
    let mut known = BTreeSet::new();
    for l in SOURCES.lines() {
        let [part, what, hash] = l.split(' ').collect::<Vec<_>>()[..] else {
            continue;
        };
        known.insert(what);
        let Some(part) = PARTS.iter().map(|p| p.0).find(|p| *p == part) else {
            continue;
        };
        if names.src.get(what).is_some_and(|h| h != hash) {
            let why = format!("{what} is not the source its Rust version follows");
            out.entry(part).or_insert(why);
        }
    }
    // Everything in the module of the signals may touch what they share.
    for what in names.src.keys().filter(|w| w.starts_with("signal#")) {
        if !known.contains(what.as_str()) {
            out.entry("signals").or_insert(format!("{what} is not known"));
        }
    }
    // What is tied to nodes is not in the table of the runtime any more.
    for (name, what) in &names.is {
        if what != "dom#effectsByNode" {
            continue;
        }
        for by in callers.get(name).into_iter().flatten() {
            let of = names.is.get(by).map_or("the module", String::as_str);
            if !PORTS.iter().any(|p| p.0 == of) {
                out.entry("nodes").or_insert(format!("{of} uses {what}"));
            }
        }
    }
    for (part, needs) in PARTS {
        let missing = needs.iter().find_map(|n| out.get(n)).cloned();
        if let Some(why) = missing {
            out.entry(part).or_insert(why);
        }
    }
    out
}

/// Functions a port replaces, and the port.
const PORTS: &[(&str, &str)] = &[
    ("signal#createMemo", "signals::create_memo"),
    ("signal#krateDerived", "signals::derived"),
    ("signal#newEffectState", "signals::new_effect_state"),
    ("signal#krateCurrentScope", "signals::krate_current_scope"),
    ("signal#disposeEffect", "signals::dispose"),
    ("signal#disposeEffectQuietly", "signals::dispose_quietly"),
    ("signal#krateDisposeOwner", "signals::dispose_owner"),
    ("signal#createEffect", "signals::create_effect"),
    ("signal#addOwnerCleanup", "signals::add_owner_cleanup"),
    ("signal#onCleanup", "signals::on_cleanup"),
    ("signal#routeOwnerError", "signals::route_owner_error"),
    ("signal#createRoot", "signals::create_root"),
    ("signal#onMount", "signals::on_mount"),
    ("signal#flushMounts", "signals::flush_mounts"),
    ("signal#scheduleFlush", "signals::schedule_flush"),
    ("signal#flushEffects", "signals::flush_effects"),
    ("signal#flushEffectsInner", "signals::flush_effects_inner"),
    ("signal#abortUpdateLoop", "signals::abort_update_loop"),
    ("signal#runAfterFlush", "signals::run_after_flush"),
    ("signal#krateFlushSync", "signals::flush_sync"),
    ("signal#krateRunEvent", "signals::run_event"),
    ("signal#untrack", "signals::untrack"),
    ("events#onRootCapture", "events::on_root_capture"),
    ("events#onRootBubble", "events::on_root_bubble"),
    ("events#dispatchRoot", "events::dispatch_both"),
    ("dom#krateTrackNode", "nodes::track"),
    ("dom#trackEffect", "nodes::track"),
    ("dom#disposeNode", "nodes::dispose"),
    ("dom#retrack", "nodes::retrack"),
    ("client#dropStale", "nodes::stale"),
    ("list#update", "list::update"),
    ("list#keyOf", "list::key"),
    ("list#renderInRoot", "list::render_in_root"),
    ("list#createRow", "list::create_row"),
    ("list#removeRow", "list::remove_row"),
    ("client#dispatch", "events::handler"),
    ("client#region", "region::region"),
    ("client#dyn", "region::dynamic"),
];

/// Ports of the usual case, which leave the others to the function.
const FIRST: &[(&str, &str)] = &[
    ("signal#createSignal", "signals::create_signal"),
    ("dom#appendChild", "elements::append"),
    ("dom#setAttr", "elements::set_attribute"),
    ("dom#applyProps", "elements::apply"),
    ("dom#buildElement", "elements::build"),
    ("dom#h", "elements::h"),
    ("events#krateSetControl", "events::set_control"),
];

/// Functions that only ports may contain: they look into signals, effects
/// or lists of subscribers, which are not JavaScript objects then.
const INSIDE: &[&str] = &[
    "createMemo",
    "krateDerived",
    "newEffectState",
    "disposeEffect",
    "createEffect",
    "addOwnerCleanup",
    "createRoot",
    "onCleanup",
    "onMount",
    "flushMounts",
    "scheduleFlush",
    "flushEffectsInner",
    "abortUpdateLoop",
    "routeOwnerError",
];

/// The same, without a port: only ports call them, and those have their own.
const HELPERS: &[&str] = &["runCleanups", "runEffect", "settleSources", "unsubscribe"];

/// What a build that leaves persistence out has in `createSignal`.
const NO_PERSIST: &str = "signal persistence was left out of this build";

/// Compiled functions a port calls, and which ports need them.
pub const FUNS: &[(&str, &str)] = &[
    ("signal#krateCommitSnapshot", ""),
    ("events#changePlugin", "events::on_root"),
    ("events#beforeInputPlugin", "events::on_root"),
    ("client#safeInsertAt", "region::"),
    ("client#inScene", "region::"),
    ("client#mountFields", "region::"),
    ("client#isSuspend", "region::"),
    ("dom#adoptValue", "region::"),
    ("dom#adoptRange", "region::"),
    ("effects#krateLookup", "region::"),
    ("refs#krateRefsBatch", ""),
    ("effects#newOwner", "list::"),
    ("effects#krateUnmount", "list::"),
    ("dom#appendChild", "list::"),
    ("dom#appendChild", "elements::"),
    ("dom#applyProps", "elements::"),
    ("dom#setAttr", "elements::"),
    ("events#krateOn", "elements::"),
    ("dom#krateRemoveNode", "list::"),
    ("list#captureFocus", "list::"),
    ("list#adoptRow", "list::"),
    ("use-id#__krate_useId", ""),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Port {
    /// In place of the function.
    Whole(&'static str),
    /// Before it, for the cases it takes.
    First(&'static str),
}

/// What is direct in a chunk, by the names in it.
#[derive(Clone, Debug, Default)]
pub struct Chosen {
    pub ports: BTreeMap<String, Port>,
    /// Why ports were left out, for the report of a build.
    pub without: BTreeSet<String>,
}

/// `callers` has the functions that name each function of the chunk, `text`
/// the code of a function.
pub fn choose<'t>(
    names: &Names,
    callers: &BTreeMap<String, BTreeSet<String>>,
    text: impl Fn(&str) -> &'t str,
) -> Chosen {
    let mut out = Chosen::default();
    let all: BTreeSet<&str> = names.is.values().map(String::as_str).collect();
    if !all.contains("signal#createSignal") {
        return out;
    }
    let stale = stale(names, callers);
    out.without.extend(stale.values().cloned());
    if stale.contains_key("signals") {
        return out;
    }
    let left = |port: &str| {
        let part = port.split("::").next().unwrap_or("");
        stale.contains_key(part)
    };
    let whole = |what: &str| PORTS.iter().find(|p| p.0 == what).map(|p| p.1);
    let mut fatal = false;
    for (name, what) in &names.has {
        let inside = what
            .strip_prefix("signal#")
            .is_some_and(|f| INSIDE.contains(&f) || HELPERS.contains(&f));
        let of = names.is.get(name).map_or("the module", String::as_str);
        let helper = of
            .strip_prefix("signal#")
            .is_some_and(|f| HELPERS.contains(&f));
        if inside && whole(of).is_none() && !helper {
            out.without.insert(format!("{what} is in {of}"));
            fatal = true;
        }
    }
    for what in &all {
        let f = what.strip_prefix("signal#").unwrap_or("");
        if INSIDE.contains(&f) && whole(what).is_none() {
            out.without.insert(format!("{what} has no port"));
            fatal = true;
        }
    }
    for (name, what) in &names.is {
        let helper = |w: &str| w.strip_prefix("signal#").is_some_and(|f| HELPERS.contains(&f));
        if !helper(what) {
            continue;
        }
        for by in callers.get(name).into_iter().flatten() {
            let by = names.is.get(by).map_or("the module", String::as_str);
            if whole(by).is_none() && !helper(by) {
                out.without.insert(format!("{by} calls {what}"));
                fatal = true;
            }
        }
    }
    if fatal {
        return out;
    }
    let missing: Vec<&(&str, &str)> = FUNS
        .iter()
        .filter(|f| !f.1.is_empty() && !all.contains(f.0))
        .collect();
    for (name, what) in &names.is {
        if let Some(port) = whole(what) {
            if left(port) {
                continue;
            }
            if let Some(m) = missing.iter().find(|m| port.starts_with(m.1)) {
                out.without.insert(format!("{what} needs {}", m.0));
                continue;
            }
            out.ports.insert(name.clone(), Port::Whole(port));
        } else if let Some(p) = FIRST.iter().find(|p| p.0 == what && !left(p.1)) {
            if let Some(m) = missing.iter().find(|m| p.1.starts_with(m.1)) {
                out.without.insert(format!("{what} needs {}", m.0));
                continue;
            }
            let only = p.0 == "signal#createSignal" && text(name).contains(NO_PERSIST);
            let port = if only {
                Port::Whole("signals::create_plain_signal")
            } else {
                Port::First(p.1)
            };
            out.ports.insert(name.clone(), port);
        }
    }
    out
}
