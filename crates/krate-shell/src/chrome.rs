//! The page side of window chrome: the script that finds the drag regions of
//! a page, and the endpoint it talks to.

use std::sync::{Arc, LazyLock};

use http::{HeaderValue, Method, StatusCode, header};
use krate_native_platform::chrome::{ChromeChange, ChromeState, Edge, TitleBar};
use krate_native_platform::{Request, Response, WindowState};
use serde::{Deserialize, Serialize};

use crate::sdk::desk::Desk;

pub const PATH: &str = "/__krate/chrome";
/// The largest request of the script.
const MAX_BODY: usize = 1024;

pub static SCRIPT: LazyLock<String> =
    LazyLock::new(|| format!("<script>{}</script>", include_str!("chrome.js")));

/// Whether a page marks regions. One whose style is all in another file does
/// not tell, so an app with a title bar of its own gets the script always.
pub fn wanted(page: &[u8]) -> bool {
    let has = |mark: &[u8]| page.windows(mark.len()).any(|w| w == mark);
    has(b"data-krate-drag") || has(b"app-region")
}

/// What the script asks for.
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
enum Op {
    Drag,
    ToggleMaximize,
    Resize { edge: Edge },
}

impl Op {
    fn change(self) -> ChromeChange {
        match self {
            Self::Drag => ChromeChange::StartDrag,
            Self::ToggleMaximize => ChromeChange::DoubleClick,
            Self::Resize { edge } => ChromeChange::StartResize(edge),
        }
    }
}

/// What the script has to know about its window.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Info {
    decorated: bool,
    resizable: bool,
    maximized: bool,
    fullscreen: bool,
    title_bar: TitleBar,
    native_regions: bool,
    /// The page draws edges that resize the window.
    edges: bool,
}

impl Info {
    fn new(chrome: &ChromeState, window: &WindowState) -> Self {
        Self {
            decorated: window.decorated,
            resizable: chrome.resizable,
            maximized: window.maximized,
            fullscreen: window.fullscreen,
            title_bar: chrome.title_bar,
            native_regions: chrome.native_regions,
            edges: chrome.page_edges
                && chrome.resizable
                && !window.decorated
                && !window.maximized
                && !window.fullscreen,
        }
    }
}

/// Answers the script. The window is that of the webview the request came
/// from, whatever the page says.
pub async fn serve(desk: &Arc<Desk>, r: &Request) -> Response {
    let of_view = |v| desk.windows.views().into_iter().find(|i| i.view == v);
    let Some(window) = r.view.and_then(of_view).map(|i| i.on) else {
        return Response::text(StatusCode::NOT_FOUND, "no chrome for this window\n");
    };
    let done = match r.method {
        Method::GET => {
            let info = desk.on_main(move |d| {
                let (chrome, state) = (d.chrome(window)?, d.window_state(window)?);
                Ok(Info::new(&chrome, &state))
            });
            info.await.map(|info| {
                let json = serde_json::to_vec(&info).unwrap_or_default();
                Response::full(StatusCode::OK, "application/json", json)
                    .header(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))
            })
        }
        Method::POST => {
            let op = (r.body.len() <= MAX_BODY)
                .then(|| serde_json::from_slice::<Op>(&r.body).ok())
                .flatten();
            let Some(op) = op else {
                return Response::text(StatusCode::BAD_REQUEST, "bad request\n");
            };
            let change = op.change();
            desk.on_main(move |d| d.change_chrome(window, change))
                .await
                .map(|()| Response::new(StatusCode::NO_CONTENT))
        }
        _ => {
            return Response::text(StatusCode::METHOD_NOT_ALLOWED, "method not allowed\n")
                .header(header::ALLOW, HeaderValue::from_static("GET, POST"));
        }
    };
    done.unwrap_or_else(|e| Response::text(StatusCode::NOT_IMPLEMENTED, format!("{}\n", e.message)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_script_goes_where_regions_are() {
        assert!(wanted(b"<div data-krate-drag>"));
        assert!(wanted(b"<style>a{-webkit-app-region:drag}</style>"));
        assert!(!wanted(b"<p>drag</p>") && !wanted(b""));
        assert!(!SCRIPT[8..SCRIPT.len() - 9].contains("</script"));
    }

    #[test]
    fn requests_of_the_script() {
        let read = |json: &str| serde_json::from_str::<Op>(json).ok().map(Op::change);
        assert_eq!(read(r#"{"op":"drag"}"#), Some(ChromeChange::StartDrag));
        assert_eq!(
            read(r#"{"op":"toggleMaximize"}"#),
            Some(ChromeChange::DoubleClick)
        );
        assert_eq!(
            read(r#"{"op":"resize","edge":"bottomRight"}"#),
            Some(ChromeChange::StartResize(Edge::BottomRight))
        );
        for bad in [
            r#"{"op":"close"}"#,
            r#"{"op":"resize","edge":"middle"}"#,
            r#"{"op":"resize"}"#,
            "{}",
            "",
        ] {
            assert_eq!(read(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_page_draws_edges_only_on_a_bare_window() {
        let chrome = ChromeState {
            page_edges: true,
            resizable: true,
            ..ChromeState::default()
        };
        let edges = |c: &ChromeState, w: &WindowState| Info::new(c, w).edges;
        let bare = WindowState::default();
        assert!(edges(&chrome, &bare));
        for (chrome, window) in [
            (
                chrome.clone(),
                WindowState {
                    decorated: true,
                    ..bare.clone()
                },
            ),
            (
                chrome.clone(),
                WindowState {
                    maximized: true,
                    ..bare.clone()
                },
            ),
            (
                chrome.clone(),
                WindowState {
                    fullscreen: true,
                    ..bare.clone()
                },
            ),
            (
                ChromeState {
                    resizable: false,
                    ..chrome.clone()
                },
                bare.clone(),
            ),
            (
                ChromeState {
                    page_edges: false,
                    ..chrome.clone()
                },
                bare.clone(),
            ),
        ] {
            assert!(!edges(&chrome, &window), "{chrome:?} {window:?}");
        }
        let json = serde_json::to_value(Info::new(&chrome, &bare)).expect("json");
        assert_eq!(json["titleBar"], "native");
        assert_eq!(json["nativeRegions"], false);
    }
}
