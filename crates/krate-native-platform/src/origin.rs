//! Where the pages of an app may go.

use crate::ORIGIN;

fn on_origin(url: &str) -> bool {
    url.strip_prefix(ORIGIN)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '?', '#']))
}

/// Whether a page of the app may load `url`: the app origin itself, documents
/// the page made, and the blank page.
pub(crate) fn allowed(url: &str) -> bool {
    url == "about:blank" || on_origin(url) || url.strip_prefix("blob:").is_some_and(on_origin)
}

/// The same for a frame inside a page, which may also have its text in its
/// own attribute.
#[cfg_attr(target_os = "linux", allow(dead_code))]
pub(crate) fn allowed_in_frame(url: &str) -> bool {
    url == "about:srcdoc" || allowed(url)
}

/// The path, query and fragment of an address on the app origin.
pub(crate) fn route(url: &str) -> Option<&str> {
    url.strip_prefix(ORIGIN).filter(|r| r.starts_with('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_app_origin_loads() {
        for good in ["", "/", "/tasks?x=1#y"] {
            assert!(allowed(&format!("{ORIGIN}{good}")), "{good}");
        }
        assert!(allowed("about:blank"));
        assert!(allowed(&format!("blob:{ORIGIN}/123")));
        for bad in ["lication/", ".evil/", ":80/", "@evil/"] {
            assert!(!allowed(&format!("{ORIGIN}{bad}")), "{bad}");
        }
        for bad in [
            "",
            "https://example.com/",
            "krate://other/",
            "http://app.localhost/",
            "blob:https://example.com/1",
            "about:srcdoc",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "data:text/html,x",
        ] {
            assert!(!allowed(bad), "{bad}");
        }
        assert!(allowed_in_frame("about:srcdoc"));
        assert!(!allowed_in_frame("https://example.com/"));
    }

    #[test]
    fn a_route_is_what_follows_the_origin() {
        assert_eq!(route(&format!("{ORIGIN}/a?b#c")), Some("/a?b#c"));
        assert_eq!(route("about:blank"), None);
        assert_eq!(route(&format!("{ORIGIN}.evil/a")), None);
    }
}
