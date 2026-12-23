//! The menus every app of macOS has, before AppKit gets them.

use std::ffi::CStr;

/// What a menu is to AppKit, which adds items of its own to some.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    Plain,
    /// AppKit lists the windows in it.
    Windows,
    /// AppKit puts a field at its top that searches all menus.
    Help,
    /// What other programs offer for a selection.
    Services,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Entry {
    Separator,
    Item {
        title: String,
        /// The selector that is sent when it is chosen.
        action: &'static CStr,
        /// An accelerator, or nothing.
        key: &'static str,
    },
    Menu(Top),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Top {
    pub title: String,
    pub role: Role,
    pub entries: Vec<Entry>,
}

pub(crate) const QUIT: &CStr = c"krateQuit:";

/// Whether the delegate of the app does it, and not what has the keyboard.
pub(crate) fn is_of_app(action: &CStr) -> bool {
    action.to_bytes().starts_with(b"krate")
}

fn item(title: impl Into<String>, action: &'static CStr, key: &'static str) -> Entry {
    Entry::Item {
        title: title.into(),
        action,
        key,
    }
}

fn top(title: &str, role: Role, entries: Vec<Entry>) -> Top {
    Top {
        title: title.into(),
        role,
        entries,
    }
}

fn edit(more: bool) -> Top {
    let mut all = vec![
        item("Undo", c"undo:", "Cmd+Z"),
        item("Redo", c"redo:", "Cmd+Shift+Z"),
        Entry::Separator,
        item("Cut", c"cut:", "Cmd+X"),
        item("Copy", c"copy:", "Cmd+C"),
        item("Paste", c"paste:", "Cmd+V"),
    ];
    if more {
        all.push(item("Delete", c"delete:", ""));
    }
    all.push(item("Select All", c"selectAll:", "Cmd+A"));
    top("Edit", Role::Plain, all)
}

fn view() -> Top {
    let zoom = vec![
        item("Zoom In", c"krateZoomIn:", "Cmd+="),
        // What Shift makes of that key.
        item("Zoom In", c"krateZoomIn:", "Cmd+Shift+="),
        item("Zoom Out", c"krateZoomOut:", "Cmd+-"),
        item("Actual Size", c"krateZoomReset:", "Cmd+0"),
    ];
    top("View", Role::Plain, zoom)
}

fn window(more: bool) -> Top {
    let mut all = vec![
        item("Minimize", c"performMiniaturize:", "Cmd+M"),
        item("Zoom", c"performZoom:", ""),
        item("Close", c"performClose:", "Cmd+W"),
    ];
    if more {
        all.push(Entry::Separator);
        all.push(item("Bring All to Front", c"arrangeInFront:", ""));
    }
    top("Window", Role::Windows, all)
}

/// Those of an app in webviews. Without "Edit" the keys for copying and pasting
/// never reach one.
pub(crate) fn of_webview(name: &str) -> Vec<Top> {
    let quit = item(format!("Quit {name}"), QUIT, "Cmd+Q");
    vec![
        top(name, Role::Plain, vec![quit]),
        edit(false),
        view(),
        window(false),
    ]
}

/// Those of an app that another renderer shows.
#[cfg_attr(test, allow(dead_code))]
pub(crate) fn standard(name: &str) -> Vec<Top> {
    let app = vec![
        item(
            format!("About {name}"),
            c"orderFrontStandardAboutPanel:",
            "",
        ),
        Entry::Separator,
        Entry::Menu(top("Services", Role::Services, Vec::new())),
        Entry::Separator,
        item(format!("Hide {name}"), c"hide:", "Cmd+H"),
        item("Hide Others", c"hideOtherApplications:", "Cmd+Option+H"),
        item("Show All", c"unhideAllApplications:", ""),
        Entry::Separator,
        item(format!("Quit {name}"), QUIT, "Cmd+Q"),
    ];
    vec![
        top(name, Role::Plain, app),
        edit(true),
        view(),
        window(true),
        top("Help", Role::Help, Vec::new()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::Accelerator;

    fn all(of: &[Top]) -> Vec<(String, &'static CStr, &'static str)> {
        let entries = of.iter().flat_map(|t| &t.entries);
        entries
            .filter_map(|e| match e {
                Entry::Item { title, action, key } => Some((title.clone(), *action, *key)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn every_key_is_there_once_and_can_be_shown() {
        for menus in [of_webview("App"), standard("App")] {
            let mut seen = Vec::new();
            for (title, _, key) in all(&menus) {
                if key.is_empty() {
                    continue;
                }
                let key = Accelerator::parse(key).expect("a key");
                assert!(key.command && key.key_equivalent().is_some(), "{title}");
                assert!(!seen.contains(&key), "{title} has the key of another");
                seen.push(key);
            }
        }
    }

    #[test]
    fn the_app_does_its_own_and_the_page_the_rest() {
        let of_app = |menus: Vec<Top>| -> Vec<String> {
            let all = all(&menus);
            let own = all.into_iter().filter(|(_, a, _)| is_of_app(a));
            own.map(|(t, ..)| t).collect()
        };
        let want = [
            "Quit My App",
            "Zoom In",
            "Zoom In",
            "Zoom Out",
            "Actual Size",
        ];
        assert_eq!(of_app(of_webview("My App")), want);
        assert_eq!(of_app(standard("My App")), want);
        let roles: Vec<Role> = standard("x").iter().map(|t| t.role).collect();
        assert_eq!(roles[3..], [Role::Windows, Role::Help]);
    }

    #[test]
    fn the_menus_of_the_webview_are_what_they_were() {
        let titles: Vec<String> = all(&of_webview("A")).into_iter().map(|i| i.0).collect();
        let want = "Quit A,Undo,Redo,Cut,Copy,Paste,Select All,Zoom In,Zoom In,Zoom Out,Actual Size,Minimize,Zoom,Close";
        assert_eq!(titles.join(","), want);
    }
}
