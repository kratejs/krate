//! What a window that gave up its webviews remembers of its pages, so that
//! showing it again brings them back where they were.

use serde::Deserialize;

/// Tells a page that its window was hidden, so that it can drop caches.
pub const MEMORY_PRESSURE: &str =
    r#"try{window.dispatchEvent(new Event("krate:memory-pressure"))}catch(e){}"#;

/// Evaluates to the page's state as JSON text, for [`PageState::parse`].
pub const READ_STATE: &str = r#"(function(){var s="";try{s=sessionStorage.getItem("__krate_win")||""}catch(e){}return JSON.stringify({r:location.pathname+location.search+location.hash,x:window.scrollX||0,y:window.scrollY||0,w:s})})()"#;

/// A scroll offset beyond this is nonsense.
const MAX_SCROLL: f64 = 1e7;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PageState {
    /// Path, query and fragment on the app origin.
    pub route: String,
    pub x: f64,
    pub y: f64,
}

/// Makes a path on the app origin.
pub fn clean_route(path: &str) -> String {
    if path.starts_with('/') {
        path.into()
    } else {
        format!("/{path}")
    }
}

impl PageState {
    /// Reads what [`READ_STATE`] returned. When the page did not answer, or
    /// not with a path of the app, `fallback` is the route.
    pub fn parse(answer: &str, fallback: &str) -> Self {
        #[derive(Deserialize)]
        struct Answer {
            r: String,
            x: f64,
            y: f64,
            w: String,
        }
        let Some(a) = serde_json::from_str::<Answer>(answer)
            .ok()
            .filter(|a| a.r.starts_with('/') && !a.r.starts_with("//"))
        else {
            return Self {
                route: clean_route(fallback),
                ..Self::default()
            };
        };
        let offset = |v: f64| {
            if v > 0.0 && v < MAX_SCROLL { v } else { 0.0 }
        };
        Self {
            route: with_window_id(&a.r, &a.w),
            x: offset(a.x),
            y: offset(a.y),
        }
    }

    /// Scrolls back. A page that was just loaded is often still growing, so
    /// this tries for about a second.
    pub fn scroll_script(&self) -> Option<String> {
        if self.x == 0.0 && self.y == 0.0 {
            return None;
        }
        Some(format!(
            "(function(x,y){{var n=0;function t(){{window.scrollTo(x,y);if((Math.abs(window.scrollX-x)>1||Math.abs(window.scrollY-y)>1)&&n++<20)setTimeout(t,50)}}t()}})({},{})",
            self.x, self.y
        ))
    }
}

/// Puts the window's id back into a route that lost it in a navigation: the
/// new webview starts with an empty session storage.
fn with_window_id(route: &str, id: &str) -> String {
    let (page, fragment) = route.split_at(route.find('#').unwrap_or(route.len()));
    let has_id = page.split_once('?').is_some_and(|(_, q)| {
        q.split('&')
            .any(|p| p.split('=').next() == Some("__krate_win"))
    });
    // Ids are plain words; anything else came from the page.
    let plain = !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-".contains(c));
    if has_id || !plain {
        return route.into();
    }
    let sep = if page.contains('?') { '&' } else { '?' };
    format!("{page}{sep}__krate_win={id}{fragment}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_comes_back_where_it_was() {
        let s = PageState::parse(r##"{"r":"/a?b=1#c","x":0,"y":120.5,"w":"w2"}"##, "/old");
        assert_eq!(
            s,
            PageState {
                route: "/a?b=1&__krate_win=w2#c".into(),
                x: 0.0,
                y: 120.5
            }
        );
        assert!(s.scroll_script().expect("scrolled").ends_with("(0,120.5)"));
        let s = PageState::parse(r#"{"r":"/a?__krate_win=w2","x":0,"y":0,"w":"w2"}"#, "/old");
        assert_eq!(s.route, "/a?__krate_win=w2");
        assert_eq!(s.scroll_script(), None);
    }

    #[test]
    fn nonsense_from_a_page_is_ignored() {
        for answer in [
            "",
            "null",
            r#"{"r":"//evil.example","x":0,"y":0,"w":""}"#,
            r#"{"r":"https://x","x":0,"y":0,"w":""}"#,
        ] {
            assert_eq!(PageState::parse(answer, "old").route, "/old", "{answer}");
        }
        let s = PageState::parse(r##"{"r":"/","x":-5,"y":1e300,"w":"a&b=#"}"##, "/old");
        assert_eq!(
            s,
            PageState {
                route: "/".into(),
                x: 0.0,
                y: 0.0
            }
        );
    }
}
