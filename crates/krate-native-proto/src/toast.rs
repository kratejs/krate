//! What a click on a Windows notification starts.
//!
//! A toast carries an address of a scheme that belongs to the app. Windows
//! runs the program registered for the scheme with the address as its
//! argument, whether the app runs or not. The shell, the installer and the
//! package manifest derive the scheme here, so they agree, also with an app
//! made by the Go tools.

const PREFIX: &str = "krate-toast-";

/// The scheme of an app.
pub fn scheme(app_id: &str) -> String {
    let digest = sha1_smol::Sha1::from(app_id.to_lowercase())
        .digest()
        .to_string();
    format!("{PREFIX}{}", &digest[..12])
}

/// A click on a notification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Click {
    pub id: String,
    /// Empty for the notification itself.
    pub action: String,
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(char::from(b));
            }
            b => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn unescape(text: &str) -> Option<String> {
    let mut out = Vec::with_capacity(text.len());
    let mut bytes = text.bytes();
    while let Some(b) = bytes.next() {
        out.push(match b {
            b'+' => b' ',
            b'%' => {
                let mut digit = || char::from(bytes.next()?).to_digit(16);
                let (high, low) = (digit()?, digit()?);
                u8::try_from(high * 16 + low).ok()?
            }
            b => b,
        });
    }
    String::from_utf8(out).ok()
}

impl Click {
    /// The address a toast launches for this click.
    pub fn uri(&self, scheme: &str) -> String {
        let (id, action) = (escape(&self.id), escape(&self.action));
        format!("{scheme}://activate?action={action}&id={id}&krate=1")
    }

    /// Reads an address of the scheme. Windows may put a slash behind the
    /// host.
    pub fn parse(scheme: &str, uri: &str) -> Option<Self> {
        let rest = uri.strip_prefix(scheme)?.strip_prefix("://")?;
        let rest = rest.strip_prefix("activate").unwrap_or(rest);
        let query = rest.strip_prefix('/').unwrap_or(rest).strip_prefix('?')?;
        let (mut id, mut action, mut ours) = (String::new(), String::new(), false);
        for part in query.split('&') {
            let (name, value) = part.split_once('=').unwrap_or((part, ""));
            let value = unescape(value)?;
            match name {
                "id" => id = value,
                "action" => action = value,
                "krate" => ours = value == "1",
                _ => {}
            }
        }
        ours.then_some(Self { id, action })
    }

    /// The click a program was started with.
    pub fn in_args(scheme: &str, args: &[String]) -> Option<Self> {
        args.iter().find_map(|a| Self::parse(scheme, a))
    }
}

/// One value of the registry; the empty name is the default value of a key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryValue {
    /// Below the root.
    pub key: String,
    pub name: &'static str,
    pub value: String,
}

/// What registers the scheme, under `HKEY_CURRENT_USER` for an app that runs.
pub fn registry_values(scheme: &str, product: &str, exe: &str) -> [RegistryValue; 4] {
    let base = format!(r"Software\Classes\{scheme}");
    let value = |below: &str, name, value| RegistryValue {
        key: format!("{base}{below}"),
        name,
        value,
    };
    [
        value("", "", format!("URL:{product} notification")),
        value("", "URL Protocol", String::new()),
        value(r"\DefaultIcon", "", format!("{exe},0")),
        value(r"\shell\open\command", "", format!(r#""{exe}" "%1""#)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scheme_belongs_to_one_app() {
        let s = scheme("dev.krate.app");
        assert_eq!(s, scheme("Dev.Krate.App"));
        assert_ne!(s, scheme("dev.krate.app2"));
        assert!(s.len() == PREFIX.len() + 12 && s.starts_with(PREFIX));
        // The scheme the Go tools derive.
        assert_eq!(scheme("com.example.app"), "krate-toast-a003f1da1799");
    }

    #[test]
    fn a_click_survives_the_address() {
        let s = scheme("a.b");
        for (id, action) in [
            ("", ""),
            ("mail-7", "open"),
            ("a&b=c d+e%20", "caf\u{e9} \u{1f514}?#/"),
        ] {
            let click = Click {
                id: id.into(),
                action: action.into(),
            };
            let uri = click.uri(&s);
            assert!(uri.is_ascii() && !uri.contains(' '), "{uri}");
            assert_eq!(Click::parse(&s, &uri), Some(click.clone()));
            let slash = uri.replace("activate?", "activate/?");
            assert_eq!(Click::parse(&s, &slash), Some(click.clone()));
            let args = ["--flag".to_owned(), uri];
            assert_eq!(Click::in_args(&s, &args), Some(click));
        }
        // The way the Go shell writes them.
        let go = format!("{s}://activate?action=open&id=a+b&krate=1");
        let click = Click::parse(&s, &go).expect("a click");
        assert_eq!((&*click.id, &*click.action), ("a b", "open"));
        let body = Click::parse(&s, &format!("{s}://activate?id=x&krate=1"));
        assert_eq!(body.expect("a click").action, "");
    }

    #[test]
    fn other_addresses_are_no_click() {
        let s = scheme("a.b");
        for bad in [
            String::new(),
            "https://activate?id=1&krate=1".into(),
            format!("{}://activate?id=1&krate=1", scheme("b.c")),
            format!("{s}://activate"),
            format!("{s}://activate?id=1"),
            format!("{s}://activate?id=%zz&krate=1"),
            format!("{s}://activate?id=%ff&krate=1"),
        ] {
            assert_eq!(Click::parse(&s, &bad), None, "{bad}");
        }
    }

    #[test]
    fn the_scheme_runs_the_program() {
        let all = registry_values("s", "Notes", r"C:\My Apps\n.exe");
        assert_eq!(all[0].key, r"Software\Classes\s");
        assert_eq!(all[1].name, "URL Protocol");
        assert_eq!(all[3].key, r"Software\Classes\s\shell\open\command");
        assert_eq!(all[3].value, r#""C:\My Apps\n.exe" "%1""#);
    }
}
