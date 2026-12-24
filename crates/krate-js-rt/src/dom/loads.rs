//! Links and scripts that a script makes: they load once they are in the
//! document. The scripts of the site are compiled into the program and known
//! by their address, inline ones by their text.

use super::*;
use krate_logic_abi::{script_hash, script_url};

/// A script element as it starts.
struct Script {
    id: NodeId,
    module: bool,
    /// Its address, or none for one with its text inside.
    url: Option<String>,
}

const LINKS: [&str; 3] = ["stylesheet", "preload", "modulepreload"];

/// What `type` makes of a script: whether it is a module; none for data.
fn is_module(kind: &str) -> Option<bool> {
    match kind.trim().to_ascii_lowercase().as_str() {
        "module" => Some(true),
        ""
        | "text/javascript"
        | "application/javascript"
        | "text/ecmascript"
        | "application/ecmascript"
        | "text/jscript" => Some(false),
        _ => None,
    }
}

fn resolved(cx: Cx<'_>, id: NodeId, name: &str) -> Option<String> {
    let v = host(cx).attribute(id, name).filter(|v| !v.is_empty())?;
    let parts = host(cx).parse_url(&v, Some(&host(cx).url()));
    parts.into_iter().next()
}

/// The compiled script at an address of the site.
fn compiled(cx: Cx<'_>, url: &str) -> Option<&'static ModInfo> {
    let parts = host(cx).parse_url(url, None);
    let here = host(cx).parse_url(&host(cx).url(), None);
    // The sixth part is the path, the last the origin.
    if parts.last() != here.last() {
        return None;
    }
    let path = parts.get(5)?;
    let known = dom(cx).known.borrow();
    known.iter().copied().find(|m| m.url == *path)
}

/// An element was made that loads when it gets into the document.
pub(super) fn made(cx: Cx<'_>, id: NodeId, name: &str) {
    if matches!(name, "script" | "link") {
        dom(cx).loads.borrow_mut().push(id);
    }
}

/// A copy of a link loads as the link does, one of a script only when the
/// script has not run.
pub(super) fn copied(cx: Cx<'_>, from: NodeId, to: NodeId) {
    let name = host(cx).local_name(to);
    if name == "link" || (name == "script" && dom(cx).loads.borrow().contains(&from)) {
        made(cx, to, &name);
    }
}

/// Something got into the document, or got an address: starts what waits.
pub(super) fn look(cx: Cx<'_>) {
    if dom(cx).loads.borrow().is_empty() {
        return;
    }
    let all = dom(cx).loads.borrow().clone();
    for id in all.into_iter().filter(|id| host(cx).is_connected(*id)) {
        let starts = match host(cx).local_name(id).as_str() {
            "script" => script(cx, id),
            _ => {
                link(cx, id);
                true
            }
        };
        if starts {
            dom(cx).loads.borrow_mut().retain(|l| *l != id);
        }
    }
}

/// A link that gets an address or another one, and scripts that get theirs.
pub(super) fn changed(cx: Cx<'_>, id: NodeId, name: &str) {
    if !matches!(name, "href" | "rel" | "src") {
        return;
    }
    let waits = dom(cx).loads.borrow().contains(&id);
    if name != "src" && !waits && host(cx).local_name(id) == "link" {
        dom(cx).loads.borrow_mut().push(id);
    }
    look(cx);
}

static LOADED: FnInfo = FnInfo::new(
    "",
    |cx, env, _, _| {
        let id = id_of(cx, env[0])?;
        let name = if env[1].truthy() { "load" } else { "error" };
        if host(cx).is_connected(id) || host(cx).local_name(id) == "script" {
            fire(cx, env[0], H::Event, name, false)?;
        }
        Ok(V::Undef)
    },
    0,
    FnKind::Arrow,
);

/// Tells the element that it loaded, in a task.
fn tell(cx: Cx<'_>, id: NodeId, ok: bool) {
    let f = cx.func(&LOADED, &[node(cx, id), V::Bool(ok)]);
    dom(cx)
        .tasks
        .borrow_mut()
        .push_back((f, V::Undef, Vec::new()));
}

/// Loads a link, when it is one that loads. It does not wait after that: an
/// address it gets later is met by `changed`.
fn link(cx: Cx<'_>, id: NodeId) {
    let rel = host(cx).attribute(id, "rel").unwrap_or_default();
    let loads = rel
        .split_ascii_whitespace()
        .any(|r| LINKS.iter().any(|l| r.eq_ignore_ascii_case(l)));
    let Some(url) = resolved(cx, id, "href").filter(|_| loads) else {
        return;
    };
    let was = dom(cx).loaded.borrow_mut().insert(id, url.clone());
    if was.as_ref() != Some(&url) {
        let there = compiled(cx, &url).is_some() || host(cx).exists(&url);
        tell(cx, id, there);
    }
}

static START: FnInfo = FnInfo::new(
    "",
    |cx, env, _, _| {
        let id = id_of(cx, env[0])?;
        let V::Str(url) = env[1] else {
            return Ok(V::Undef);
        };
        let url = url.utf8();
        let Some(m) = compiled(cx, &url) else {
            // An engine beside the logic runs it, and says when it did.
            if host(cx).exists(&url) {
                dom(cx).beside.borrow_mut().push((id, url.to_string()));
                host(cx).run_beside(&url);
            } else {
                cx.log(format!("error: Failed to load resource: {url}"));
                tell(cx, id, false);
            }
            return Ok(V::Undef);
        };
        let ok = run(cx, id, m, env[2].truthy());
        fire(
            cx,
            env[0],
            H::Event,
            if ok { "load" } else { "error" },
            false,
        )?;
        Ok(V::Undef)
    },
    0,
    FnKind::Arrow,
);

/// Runs a compiled script. A module runs once, a classic script each time.
fn run<'g>(cx: Cx<'g>, id: NodeId, m: &'static ModInfo, module: bool) -> bool {
    let d = dom(cx);
    let was = d
        .script
        .replace(if module { V::Null } else { node(cx, id) });
    if !module {
        cx.register(m);
        cx.module(m).state.set(0);
    }
    let r = cx.run_module(m);
    d.script.set(was);
    // What a classic script throws goes to the window; it has loaded.
    if r.is_err() {
        cx.report();
        return !module;
    }
    true
}

fn script(cx: Cx<'_>, id: NodeId) -> bool {
    let kind = host(cx).attribute(id, "type").unwrap_or_default();
    let Some(module) = is_module(&kind) else {
        return true;
    };
    let s = Script {
        id,
        module,
        url: resolved(cx, id, "src"),
    };
    let Some(url) = &s.url else {
        return inline(cx, &s);
    };
    let start = cx.func(&START, &[node(cx, s.id), cx.str(url), V::Bool(s.module)]);
    // All files of the site are there at once, so scripts run in the order
    // they came, also those that are `async`.
    let task = (start, V::Undef, Vec::new());
    dom(cx).tasks.borrow_mut().push_back(task);
    true
}

/// One with its text inside runs at once when it is a classic script.
fn inline(cx: Cx<'_>, s: &Script) -> bool {
    let text = host(cx).text(s.id);
    if text.trim().is_empty() {
        return false;
    }
    let hash = script_hash(&text);
    let site = dom(cx).site.get();
    let known = site.and_then(|s| s.inline.iter().find(|m| m.0 == hash));
    match known {
        Some((_, m)) => {
            run(cx, s.id, m, s.module);
        }
        None => {
            beside(cx, s, &text);
        }
    }
    true
}

/// Names in a script that compiled code of the page has put on the window: an
/// engine beside the logic has a window of its own.
fn shared_names(cx: Cx<'_>, text: &str) -> Vec<String> {
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let own = dom(cx).platform.borrow();
    let mut out: Vec<String> = Vec::new();
    let mut at = 0;
    while let Some(i) = text[at..].find(word) {
        let start = at + i;
        let rest = &text[start..];
        let name = &rest[..rest.find(|c| !word(c)).unwrap_or(rest.len())];
        at = start + name.len();
        let before = text[..start].trim_end();
        // A member of something else, or a name the script declares itself.
        let window = ["globalThis.", "window.", "self."];
        if before.ends_with('.') && !window.iter().any(|w| before.ends_with(w)) {
            continue;
        }
        let a = cx.atom(name);
        if own.contains(&a.0) || cx.global().shape().find(a).is_none() {
            continue;
        }
        let declared = ["const ", "let ", "var ", "function ", "class "]
            .iter()
            .any(|d| text.contains(&format!("{d}{name}")));
        if !declared && !out.iter().any(|n| n == name) {
            out.push(name.to_string());
        }
    }
    out
}

/// A script the build has not seen, made at run time or from HTML that came
/// from a server: the engine beside the logic runs it.
fn beside(cx: Cx<'_>, s: &Script, text: &str) {
    let names = shared_names(cx, text);
    if !names.is_empty() {
        cx.exc.set(cx.error(
            P::Error,
            &format!(
                "an inline script that is not in the built site was not run: it uses `{}`, which only the compiled code of the page has",
                names.join("`, `")
            ),
        ));
        cx.report();
        return;
    }
    cx.log("info: an inline script that is not in the built site runs on the script engine".into());
    host(cx).run_beside(&script_url(text, s.module));
}

pub(crate) fn window_names(cx: Cx<'_>) -> HashSet<u32> {
    let mut out = HashSet::new();
    cx.global().shape().each_name(|a| {
        out.insert(a.0);
    });
    out
}

/// What came on the window since `before` is the platform's, not the page's.
pub(crate) fn platform(cx: Cx<'_>, before: &HashSet<u32>) {
    if cx.dom.get().is_some() {
        let now = window_names(cx);
        let mut own = dom(cx).platform.borrow_mut();
        own.extend(now.difference(before));
    }
}

/// The page shows another address without a load.
pub(super) fn enter(cx: Cx<'_>, url: &str) {
    dom(cx).at.replace(url.to_string());
    parts(cx, url);
}

/// Runs the parts of the platform that a page needs, before its scripts: each
/// page names its own.
fn parts(cx: Cx<'_>, url: &str) {
    let Some(site) = dom(cx).site.get() else {
        return;
    };
    let path = host(cx).parse_url(url, None).into_iter().nth(5);
    let path = path.unwrap_or_default();
    let path = path.trim_start_matches('/');
    let dir = path.trim_end_matches('/');
    let names = [
        path.to_string(),
        if dir.is_empty() {
            "index.html".into()
        } else {
            format!("{dir}/index.html")
        },
        format!("{dir}.html"),
    ];
    let page = site.pages.iter().find(|p| names.iter().any(|n| n == p.0));
    let scripts = page.into_iter().flat_map(|p| p.1.iter());
    for m in scripts.filter(|m| m.url.starts_with("/krate:") || m.url.starts_with("krate:")) {
        if cx.run_module(m).is_err() {
            cx.report();
        }
    }
}

/// The engine beside the logic ran a script.
pub(super) fn ran_beside(cx: Cx<'_>, url: &str) {
    let all = std::mem::take(&mut *dom(cx).beside.borrow_mut());
    for (id, of) in all {
        if of == url {
            tell(cx, id, true);
        } else {
            dom(cx).beside.borrow_mut().push((id, of));
        }
    }
}

impl<'g> Ctx<'g> {
    /// What the library of the app has, for the pages the router goes to.
    pub fn know(&'g self, site: &'static crate::page::Site) {
        dom(self).site.set(Some(site));
    }

    /// The session went to another entry of this document.
    pub fn traversed(&'g self, url: &str, state: &str) {
        let old = dom(self).at.replace(url.to_string());
        parts(self, url);
        let state = crate::builtins::json_parse(self, state).unwrap_or_else(|_| {
            self.caught();
            V::Null
        });
        dom(self).state.set(state);
        let window = V::Obj(self.global());
        let event = |name: &str, all: &[(&str, V<'g>)]| {
            let e = make_event(self, H::Event, self.atom(name), false, false, V::Undef);
            let sent = e.and_then(|e| {
                if let V::Obj(o) = e {
                    all.iter()
                        .for_each(|(n, v)| self.define(o, self.atom(n), *v, 7));
                }
                dispatch(self, window, e)
            });
            if sent.is_err() {
                self.report();
            }
            self.run_jobs();
        };
        event("popstate", &[("state", state)]);
        let part = |u: &str| match u.split_once('#') {
            Some((a, b)) => (a.to_string(), b.to_string()),
            None => (u.to_string(), String::new()),
        };
        let ((a, was), (b, now)) = (part(&old), part(url));
        if a == b && was != now {
            let all = [("oldURL", self.str(&old)), ("newURL", self.str(url))];
            event("hashchange", &all);
        }
    }
}
