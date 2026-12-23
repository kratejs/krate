//! Toasts of Windows as text, without calling Windows.

use krate_native_proto::toast::Click;

use crate::notify::Notification;

/// Above this time a toast is one of the long ones. There are two lengths, 7
/// and 25 seconds.
const LONG_FROM_MS: i64 = 10_000;
/// Windows shows no more buttons.
const MAX_ACTIONS: usize = 5;

/// Text for an attribute or an element. A character XML cannot hold becomes
/// the replacement character.
fn text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&#34;"),
            '\'' => out.push_str("&#39;"),
            '\t' => out.push_str("&#x9;"),
            '\n' => out.push_str("&#xA;"),
            '\r' => out.push_str("&#xD;"),
            c if c < ' ' || matches!(c, '\u{fffe}' | '\u{ffff}') => out.push('\u{fffd}'),
            c => out.push(c),
        }
    }
    out
}

/// The document of a toast whose clicks launch an address of `scheme`. `icon`
/// is an address too, or empty. Without a scheme the clicks only reach the
/// app while it runs.
pub(crate) fn document(n: &Notification, icon: &str, scheme: Option<&str>) -> String {
    let click = |action: &str| {
        let click = Click {
            id: n.id.clone(),
            action: action.into(),
        };
        // An app that runs is told the same address.
        let (scheme, kind) = scheme.map_or((LOCAL, "foreground"), |s| (s, "protocol"));
        (text(&click.uri(scheme)), kind)
    };
    let (launch, kind) = click("");
    let mut out = format!(r#"<toast launch="{launch}" activationType="{kind}""#);
    let stays = n.timeout_ms < 0 || n.urgency >= 2;
    if stays && !n.actions.is_empty() {
        // Stays until it is dismissed, which Windows allows only with a
        // button.
        out.push_str(r#" scenario="reminder""#);
    } else if stays || n.timeout_ms > LONG_FROM_MS {
        out.push_str(r#" duration="long""#);
    }
    out.push_str(r#"><visual><binding template="ToastGeneric">"#);
    for line in [&n.title, &n.body] {
        if !line.is_empty() {
            out.push_str(&format!("<text>{}</text>", text(line)));
        }
    }
    if !icon.is_empty() {
        let icon = text(icon);
        out.push_str(&format!(
            r#"<image placement="appLogoOverride" src="{icon}"/>"#
        ));
    }
    out.push_str("</binding></visual>");
    if !n.actions.is_empty() {
        out.push_str("<actions>");
        for a in n.actions.iter().take(MAX_ACTIONS) {
            let (launch, kind) = click(&a.id);
            let label = text(&a.label);
            out.push_str(&format!(
                r#"<action content="{label}" arguments="{launch}" activationType="{kind}"/>"#
            ));
        }
        out.push_str("</actions>");
    }
    if n.silent {
        out.push_str(r#"<audio silent="true"/>"#);
    }
    out.push_str("</toast>");
    out
}

/// Stands for the scheme when there is none.
pub(crate) const LOCAL: &str = "krate-toast-local";

/// Why Windows shows no toasts of the app, for a value of
/// `NotificationSetting`.
pub(crate) fn blocked(setting: i32) -> Option<String> {
    let by = match setting {
        0 => return None,
        1 => "for this app in the Windows settings",
        2 => "for this user in the Windows settings",
        3 => "by group policy",
        4 => "by the manifest of the app",
        other => return Some(format!("notifications are turned off (setting {other})")),
    };
    Some(format!("notifications are turned off {by}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notify::Action;

    fn toast() -> Notification {
        Notification {
            id: "a&b".into(),
            title: "Mail <1>".into(),
            urgency: 1,
            ..Notification::default()
        }
    }

    #[test]
    fn a_plain_toast() {
        assert_eq!(
            document(&toast(), "", Some("s")),
            "<toast launch=\"s://activate?action=&amp;id=a%26b&amp;krate=1\" \
             activationType=\"protocol\"><visual><binding template=\"ToastGeneric\">\
             <text>Mail &lt;1&gt;</text></binding></visual></toast>"
        );
        let local = document(&toast(), "", None);
        assert!(local.contains("krate-toast-local://") && local.contains("\"foreground\""));
    }

    #[test]
    fn everything_a_toast_can_have() {
        let mut n = toast();
        n.body = "line\n\u{1}\"q\"".into();
        n.silent = true;
        for i in 0..7 {
            n.actions.push(Action {
                id: format!("a{i}"),
                label: format!("<{i}>"),
            });
        }
        let xml = document(&n, "file:///C:/a%20b.png", Some("s"));
        for part in [
            "<text>line&#xA;\u{fffd}&#34;q&#34;</text>",
            "<image placement=\"appLogoOverride\" src=\"file:///C:/a%20b.png\"/>",
            "<action content=\"&lt;4&gt;\" \
             arguments=\"s://activate?action=a4&amp;id=a%26b&amp;krate=1\" \
             activationType=\"protocol\"/></actions><audio silent=\"true\"/></toast>",
        ] {
            assert!(xml.contains(part), "{part} in {xml}");
        }
        assert!(!xml.contains("a5"), "five buttons at most");
    }

    #[test]
    fn how_long_a_toast_stays() {
        let kind = |timeout_ms, urgency, button: bool| {
            let mut n = toast();
            (n.timeout_ms, n.urgency) = (timeout_ms, urgency);
            if button {
                n.actions.push(Action::default());
            }
            let xml = document(&n, "", Some("s"));
            match (xml.contains("reminder"), xml.contains("duration=\"long\"")) {
                (true, false) => "reminder",
                (false, true) => "long",
                (false, false) => "short",
                (true, true) => "both",
            }
        };
        assert_eq!(kind(0, 1, true), "short");
        assert_eq!(kind(10_000, 0, false), "short");
        assert_eq!(kind(10_001, 1, true), "long");
        assert_eq!(kind(-1, 1, false), "long");
        assert_eq!(kind(-1, 1, true), "reminder");
        assert_eq!(kind(0, 2, false), "long");
        assert_eq!(kind(0, 2, true), "reminder");
    }

    #[test]
    fn a_setting_that_blocks_says_why() {
        assert_eq!(blocked(0), None);
        for n in 1..6 {
            assert!(blocked(n).expect("a reason").contains("turned off"));
        }
    }
}
