//! Router hooks at build time.
//!
//! `usePathname()`, `useParams()` and the other router hooks of
//! @krate/runtime read the page's own route, which the build knows for a
//! static page: its URL and, for a page expanded from a dynamic route, its
//! params. The hooks return those values so the static HTML is right before
//! any script runs (an active nav link, a breadcrumb); in the browser the
//! real hooks follow the URL. Without a route (a dynamic route's template,
//! a status page, a page rendered per request) a hook declines, and what
//! reads it is left to the browser.

use krate_eval::{Abort, HostCall, Value};

use super::{Getter, Inert, arg};
use crate::analysis::RouteHook;
use std::rc::Rc;

/// The route a page is built for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PageRoute {
    /// The URL path below the base path ("/docs/intro/", "/").
    pub pathname: String,
    /// The route params of a page expanded from a dynamic route; a
    /// catch-all param is a list.
    pub params: Vec<(String, RouteParam)>,
    /// Whether the HTML is made now, where no variable of the environment is
    /// known but those the defines replaced, not per request.
    pub prerendered: bool,
}

/// The start of a param's placeholder in a fallback template
/// (`__KRATE_PARAM_id__`), which the server fills per request.
pub const PARAM_PLACEHOLDER: &str = "__KRATE_PARAM_";

impl PageRoute {
    /// Whether the page is a dynamic route's fallback template: its params
    /// are placeholders.
    pub fn is_template(&self) -> bool {
        self.params.iter().any(|(_, v)| match v {
            RouteParam::One(s) => s.starts_with(PARAM_PLACEHOLDER),
            RouteParam::Many(list) => list.iter().any(|s| s.starts_with(PARAM_PLACEHOLDER)),
        })
    }
}

/// One route param value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RouteParam {
    One(String),
    Many(Vec<String>),
}

/// Whether a layout gets a `params` prop: always on a page of a dynamic
/// route; elsewhere (`{}`) only when its source names it, so a layout
/// that reads `params.locale` also renders on the pages without one.
pub fn layout_takes_params(dynamic: bool, source: &str) -> bool {
    dynamic || source.contains("params")
}

/// The `params` prop of a layout, which gets what the page's has: a
/// catch-all is its segments joined with `/`.
pub(crate) fn params_prop<'a>(
    route: Option<&PageRoute>,
    source: &str,
) -> Option<Vec<(String, Value<'a>)>> {
    let params = route.map_or(&[][..], |r| &r.params);
    layout_takes_params(!params.is_empty(), source).then(|| {
        params
            .iter()
            .map(|(k, v)| {
                let v = match v {
                    RouteParam::One(s) => s.clone(),
                    RouteParam::Many(list) => list.join("/"),
                };
                (k.clone(), Value::str(v))
            })
            .collect()
    })
}

/// The path without a trailing slash, as Next.js reports it ("/" stays).
fn clean(pathname: &str) -> &str {
    let t = pathname.trim_end_matches('/');
    if t.is_empty() { "/" } else { t }
}

/// The decoded segments of the path from `depth` on.
fn segments(pathname: &str, depth: usize) -> Vec<String> {
    pathname
        .split('/')
        .filter(|s| !s.is_empty())
        .skip(depth)
        .map(decode)
        .collect()
}

/// decodeURIComponent, keeping a malformed segment as it is (the
/// runtime's safeDecode).
fn decode(segment: &str) -> String {
    let bytes = segment.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = segment.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok());
            match hex {
                Some(b) => {
                    out.push(b);
                    i += 3;
                    continue;
                }
                None => return segment.to_owned(),
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| segment.to_owned())
}

fn params_object<'a>(cx: &mut HostCall<'a, '_, '_>, route: &PageRoute) -> Result<Value<'a>, Abort<'a>> {
    let mut entries = Vec::new();
    for (k, v) in &route.params {
        let value = match v {
            RouteParam::One(s) => Value::str(s.clone()),
            RouteParam::Many(list) => cx.array(list.iter().map(|s| Value::str(s.clone())).collect())?,
        };
        entries.push((k.clone(), value));
    }
    Ok(cx.object(entries))
}

/// The value a router hook returns on the page.
pub(super) fn value<'a>(
    hook: RouteHook,
    route: Option<&PageRoute>,
    cx: &mut HostCall<'a, '_, '_>,
    args: &[Value<'a>],
) -> Result<Value<'a>, Abort<'a>> {
    if hook == RouteHook::Router {
        // Navigation methods do nothing while the page renders.
        let mut entries = Vec::new();
        for m in ["push", "replace", "back", "forward", "refresh", "prefetch"] {
            entries.push((m.to_owned(), cx.host_function(Rc::new(Inert { name: m }))));
        }
        return Ok(cx.object(entries));
    }
    let Some(route) = route else {
        return Err(cx.decline("route unknown at build time"));
    };
    let path = clean(&route.pathname);
    let depth = || match arg(args, 1) {
        Value::Number(n) if n >= 0.0 => n as usize,
        _ => 0,
    };
    Ok(match hook {
        RouteHook::Pathname => Value::str(path.to_owned()),
        RouteHook::Params => params_object(cx, route)?,
        RouteHook::SearchParams => {
            // The query is a request value: a static page has none.
            let get = cx.host_function(Rc::new(Getter { value: Value::Null, signal: None }));
            let all = cx.array(Vec::new())?;
            let get_all = cx.host_function(Rc::new(Getter { value: all, signal: None }));
            let has = cx.host_function(Rc::new(Getter {
                value: Value::Bool(false),
                signal: None,
            }));
            let to_string = cx.host_function(Rc::new(Getter {
                value: Value::str(""),
                signal: None,
            }));
            cx.object(vec![
                ("get".into(), get),
                ("getAll".into(), get_all),
                ("has".into(), has),
                ("toString".into(), to_string),
                ("size".into(), Value::Number(0.0)),
            ])
        }
        RouteHook::CurrentRoute => {
            let params = params_object(cx, route)?;
            cx.object(vec![
                ("pathname".into(), Value::str(path.to_owned())),
                ("search".into(), Value::str("")),
                ("params".into(), params),
            ])
        }
        RouteHook::LayoutSegments => {
            let segs = segments(path, depth());
            cx.array(segs.into_iter().map(Value::str).collect())?
        }
        RouteHook::LayoutSegment => match segments(path, depth()).into_iter().next() {
            Some(s) => Value::str(s),
            None => Value::Null,
        },
        RouteHook::Router => unreachable!("handled above"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_and_segments() {
        assert_eq!(clean("/docs/intro/"), "/docs/intro");
        assert_eq!(clean("/"), "/");
        assert_eq!(segments("/a/b%20c/d", 1), vec!["b c", "d"]);
        assert_eq!(decode("100%"), "100%");
    }
}
