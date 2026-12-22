//! What a page can be asked for besides showing itself: printing, finding
//! text, zoom and a picture.

use serde::{Deserialize, Serialize};

use crate::ViewRef;

pub const MIN_ZOOM: f64 = 0.25;
pub const MAX_ZOOM: f64 = 5.0;

/// What the plus and minus keys step through.
const ZOOM_STEPS: [f64; 17] = [
    0.25, 0.33, 0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0, 4.0, 5.0,
];

/// Paper sizes in inches, upright.
const PAPER: [(&str, f64, f64); 6] = [
    ("A3", 11.69, 16.54),
    ("A4", 8.27, 11.69),
    ("A5", 5.83, 8.27),
    ("Letter", 8.5, 11.0),
    ("Legal", 8.5, 14.0),
    ("Tabloid", 11.0, 17.0),
];

const MAX_PAPER: f64 = 200.0;

/// A key that changes the zoom.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(windows, allow(dead_code))]
pub(crate) enum ZoomKey {
    In,
    Out,
    Reset,
}

#[cfg_attr(windows, allow(dead_code))]
impl ZoomKey {
    /// The zoom after this key.
    pub fn from(self, now: f64) -> f64 {
        const NEAR: f64 = 1e-6;
        match self {
            Self::In => ZOOM_STEPS
                .into_iter()
                .find(|s| *s > now + NEAR)
                .unwrap_or(MAX_ZOOM),
            Self::Out => {
                let mut down = ZOOM_STEPS.into_iter().rev();
                down.find(|s| *s < now - NEAR).unwrap_or(MIN_ZOOM)
            }
            Self::Reset => 1.0,
        }
    }
}

/// In inches.
#[derive(Debug, Clone, Copy, PartialEq, Default, Deserialize)]
#[serde(default)]
pub struct Margins {
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
    pub left: f64,
}

/// How a page is put on paper. Sizes are in inches.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PdfOptions {
    pub landscape: bool,
    pub backgrounds: bool,
    /// The paper held upright; `landscape` turns it.
    pub width: f64,
    pub height: f64,
    pub margins: Margins,
}

impl Default for PdfOptions {
    fn default() -> Self {
        let (width, height) = paper_size("A4").unwrap_or_default();
        let m = 0.4;
        Self {
            landscape: false,
            backgrounds: false,
            width,
            height,
            margins: Margins {
                top: m,
                right: m,
                bottom: m,
                left: m,
            },
        }
    }
}

/// The width and height of a paper with a name.
pub fn paper_size(name: &str) -> Option<(f64, f64)> {
    let found = PAPER.iter().find(|(n, ..)| n.eq_ignore_ascii_case(name));
    found.map(|(_, width, height)| (*width, *height))
}

impl PdfOptions {
    pub fn validate(&self) -> Result<(), String> {
        let (w, h, m) = (self.width, self.height, self.margins);
        // Written so that not-a-number is refused too.
        let fits = |v: f64| v > 0.0 && v <= MAX_PAPER;
        if !fits(w) || !fits(h) {
            return Err(format!("page size {w}x{h} inches is not valid"));
        }
        let mut all = [m.top, m.right, m.bottom, m.left].into_iter();
        if !all.all(|v| v >= 0.0 && v.is_finite()) {
            return Err("margins cannot be negative".into());
        }
        let (w, h) = self.sheet();
        if m.left + m.right >= w || m.top + m.bottom >= h {
            return Err("margins leave no room for content on the page".into());
        }
        Ok(())
    }

    /// The paper as it comes out of the printer.
    pub fn sheet(&self) -> (f64, f64) {
        if self.landscape {
            (self.height, self.width)
        } else {
            (self.width, self.height)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FindOptions {
    pub backward: bool,
    pub match_case: bool,
    /// Stops at the end of the page.
    pub no_wrap: bool,
    /// Goes to the next match of the search that is running.
    #[serde(rename = "continue")]
    pub go_on: bool,
}

/// What a search has found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FindEvent {
    #[serde(skip)]
    pub view: ViewRef,
    pub text: String,
    pub matches: u32,
    /// The highlighted one, from 1 on. 0 without any.
    pub active: u32,
    /// The number of matches will not change.
    #[serde(rename = "final")]
    pub last: bool,
}

/// Follows the search of one view. The engines tell how many matches there are
/// and not which one is highlighted.
#[derive(Debug, Default)]
pub(crate) struct Search {
    text: String,
    match_case: bool,
    total: u32,
    active: u32,
    backward: bool,
    going_on: bool,
}

impl Search {
    /// Starts a search, or goes on with the one that is running. Whether it
    /// goes on.
    pub fn start(&mut self, text: &str, o: FindOptions) -> bool {
        let same = self.text == text && self.match_case == o.match_case && self.total > 0;
        if o.go_on && same {
            (self.going_on, self.backward) = (true, o.backward);
            return true;
        }
        *self = Self {
            text: text.to_owned(),
            match_case: o.match_case,
            backward: o.backward,
            ..Self::default()
        };
        false
    }

    /// Takes the number of matches the engine has found.
    pub fn found(&mut self, view: ViewRef, total: u32) -> FindEvent {
        // One that goes on may tell only of the match it has reached.
        let total = if self.going_on && self.total > 0 {
            self.total
        } else {
            total
        };
        self.total = total;
        self.active = match (self.active, self.going_on, self.backward) {
            _ if total == 0 => 0,
            (0, _, false) => 1,
            (0, _, true) => total,
            (at, true, true) => (at + total - 2) % total + 1,
            (at, true, false) => at % total + 1,
            (at, false, _) => at.min(total),
        };
        self.going_on = false;
        FindEvent {
            view,
            text: self.text.clone(),
            matches: total,
            active: self.active,
            last: true,
        }
    }
}

fn quoted(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_default()
}

/// JavaScript that counts a text in what the page shows, and tells the number
/// as text.
#[cfg_attr(target_os = "linux", allow(dead_code))]
pub(crate) fn count_script(text: &str, match_case: bool) -> String {
    let text = quoted(text);
    format!(
        "(() => {{ let q = {text}, t = document.body ? document.body.innerText : ''; \
         if (!q) return 0; \
         if (!{match_case}) {{ q = q.toLowerCase(); t = t.toLowerCase(); }} \
         let n = 0, i = 0; \
         while ((i = t.indexOf(q, i)) >= 0) {{ n++; i += q.length; }} \
         return String(n); }})()"
    )
}

/// JavaScript that finds a text and tells how often it is there.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn find_script(text: &str, o: FindOptions, fresh: bool) -> String {
    // The first match is searched from the selection on.
    let clear = if fresh {
        "try { getSelection().removeAllRanges(); } catch {}"
    } else {
        ""
    };
    let count = count_script(text, o.match_case);
    let (text, case, back, wrap) = (quoted(text), o.match_case, o.backward, !o.no_wrap);
    format!(
        "(() => {{ {clear} window.find({text}, {case}, {back}, {wrap}, false, false, false); \
         return {count}; }})()"
    )
}

/// JavaScript that takes the highlight away.
#[cfg_attr(target_os = "linux", allow(dead_code))]
pub(crate) const STOP_FIND: &str = "try { getSelection().removeAllRanges(); } catch {}";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_steps_like_a_browser() {
        for (key, now, next) in [
            (ZoomKey::In, 1.0, 1.1),
            (ZoomKey::In, 1.05, 1.1),
            (ZoomKey::In, 5.0, 5.0),
            (ZoomKey::Out, 1.0, 0.9),
            (ZoomKey::Out, 0.25, 0.25),
            (ZoomKey::Out, 0.3, 0.25),
            (ZoomKey::Reset, 3.0, 1.0),
        ] {
            assert_eq!(key.from(now), next, "{key:?} at {now}");
        }
    }

    #[test]
    fn paper_has_room_for_the_page() {
        let a4 = PdfOptions::default();
        assert_eq!(a4.validate(), Ok(()));
        assert_eq!((a4.sheet(), a4.margins.left), ((8.27, 11.69), 0.4));
        assert_eq!(paper_size("letter"), Some((8.5, 11.0)));
        assert_eq!(paper_size("A9"), None);
        let turned = PdfOptions {
            landscape: true,
            ..a4
        };
        assert_eq!(turned.sheet(), (11.69, 8.27));
        let size = |width, height| PdfOptions {
            width,
            height,
            ..a4
        };
        let margins = |top, left| PdfOptions {
            margins: Margins {
                top,
                left,
                ..Margins::default()
            },
            ..a4
        };
        for bad in [
            size(0.0, 5.0),
            size(-1.0, 5.0),
            size(f64::NAN, 5.0),
            size(5.0, 201.0),
            margins(-0.1, 0.0),
            margins(0.0, f64::NAN),
            margins(0.0, f64::INFINITY),
            margins(0.0, 8.27),
            margins(11.69, 0.0),
        ] {
            assert!(bad.validate().is_err(), "{bad:?}");
        }
        assert_eq!(margins(0.0, 8.0).validate(), Ok(()));
    }

    #[test]
    fn a_search_knows_which_match_is_highlighted() {
        let mut s = Search::default();
        let view = ViewRef(3);
        let next = FindOptions {
            go_on: true,
            ..FindOptions::default()
        };
        let back = FindOptions {
            backward: true,
            ..next
        };
        assert!(!s.start("cat", next), "nothing to go on with");
        let first = s.found(view, 3);
        assert_eq!((first.matches, first.active, &*first.text), (3, 1, "cat"));
        for (options, told, active) in [(next, 1, 2), (next, 3, 3), (next, 1, 1), (back, 1, 3)] {
            assert!(s.start("cat", options));
            let event = s.found(view, told);
            assert_eq!((event.matches, event.active), (3, active));
        }
        let cased = FindOptions {
            match_case: true,
            ..next
        };
        assert!(!s.start("cat", cased), "another search");
        assert_eq!(s.found(view, 0).active, 0);
        assert!(
            !s.start("cat", cased),
            "without a match there is no next one"
        );
        let backward = FindOptions {
            go_on: false,
            ..back
        };
        assert!(!s.start("dog", backward));
        assert_eq!(s.found(view, 5).active, 5, "from the end");
    }

    #[test]
    fn scripts_quote_the_text() {
        let script = find_script("a\"b\\", FindOptions::default(), true);
        assert!(
            script.contains(r#"window.find("a\"b\\", false, false, true,"#),
            "{script}"
        );
        assert!(script.contains("removeAllRanges") && script.contains("indexOf"));
        assert!(!find_script("a", FindOptions::default(), false).contains("removeAllRanges"));
    }
}
