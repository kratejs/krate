//! Starting an app when the user logs in: an autostart entry on Linux, a login
//! item or a launch agent on macOS, and the `Run` key of Windows.
//!
//! The calls here block for a moment and need no main thread.

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct LoginItem {
    pub enabled: bool,
    /// How the system knows of it; empty when it does not.
    pub method: &'static str,
}

impl LoginItem {
    fn by(method: &'static str) -> Self {
        Self {
            enabled: true,
            method,
        }
    }
}

/// The entry of one app.
#[derive(Debug, Clone)]
pub struct Login {
    pub app_id: String,
    pub name: String,
}

/// The program to start. The one inside an AppImage is gone when that ends.
fn program() -> Result<PathBuf> {
    let own = std::env::current_exe().map_err(|e| Error::failed(format!("the program: {e}")))?;
    let set = |name| std::env::var_os(name).filter(|v| !v.is_empty());
    Ok(match (set("APPIMAGE"), set("APPDIR")) {
        (Some(image), Some(dir)) if cfg!(target_os = "linux") && own.starts_with(&dir) => {
            image.into()
        }
        _ => own,
    })
}

/// Writes the whole file or nothing.
#[cfg_attr(windows, allow(dead_code))]
fn write(to: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut new = to.as_os_str().to_owned();
    new.push(".tmp");
    std::fs::write(&new, text)?;
    std::fs::rename(&new, to)
}

#[cfg_attr(windows, allow(dead_code))]
fn remove(file: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(file) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

impl Login {
    pub fn get(&self) -> Result<LoginItem> {
        self.known()?;
        os::get(self)
    }

    /// Lets the system start this program with these arguments, or no more.
    pub fn set(&self, enabled: bool, args: &[String]) -> Result<()> {
        self.known()?;
        if enabled {
            os::add(self, &program()?, args)
        } else {
            os::remove(self)
        }
    }

    fn known(&self) -> Result<()> {
        // The id names a file or a value.
        if self.app_id.is_empty() || self.app_id.contains(['/', '\\', '\0']) {
            return Err(Error::Unsupported(
                "starting at login without an app id".into(),
            ));
        }
        Ok(())
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod os {
    use super::*;

    fn failed(e: std::io::Error) -> Error {
        Error::failed(format!("the autostart entry: {e}"))
    }

    fn file(login: &Login) -> Result<PathBuf> {
        let set = |name| std::env::var_os(name).filter(|v| !v.is_empty());
        let config = set("XDG_CONFIG_HOME").map(PathBuf::from);
        let config = config.or_else(|| Some(PathBuf::from(set("HOME")?).join(".config")));
        let config = config.ok_or_else(|| Error::failed("neither XDG_CONFIG_HOME nor HOME"))?;
        Ok(config.join(format!("autostart/{}.desktop", login.app_id)))
    }

    pub fn get(login: &Login) -> Result<LoginItem> {
        match std::fs::read(file(login)?) {
            Ok(text) if desktop::enabled(&String::from_utf8_lossy(&text)) => {
                Ok(LoginItem::by("autostart"))
            }
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(failed(e)),
            _ => Ok(LoginItem::default()),
        }
    }

    pub fn add(login: &Login, program: &Path, args: &[String]) -> Result<()> {
        let name = if login.name.is_empty() {
            &login.app_id
        } else {
            &login.name
        };
        let entry = desktop::entry(name, &program.to_string_lossy(), args);
        write(&file(login)?, &entry).map_err(failed)
    }

    pub fn remove(login: &Login) -> Result<()> {
        super::remove(&file(login)?).map_err(failed)
    }
}

/// Entries of the freedesktop specification.
#[cfg(any(not(any(windows, target_os = "macos")), test))]
#[cfg_attr(test, allow(dead_code))]
mod desktop {
    /// An argument of `Exec`, before it is escaped as any value is.
    fn quote(arg: &str) -> String {
        if !arg.is_empty() && !arg.contains(|c| " \t\n\"'\\><~|&;$*?#()`%".contains(c)) {
            return arg.to_owned();
        }
        let mut out = String::from("\"");
        for c in arg.chars() {
            match c {
                '"' | '`' | '$' | '\\' => out.extend(['\\', c]),
                '%' => out.push_str("%%"),
                _ => out.push(c),
            }
        }
        out + "\""
    }

    fn value(text: &str) -> String {
        let text = text.replace('\\', r"\\").replace('\n', r"\n");
        text.replace('\r', r"\r").replace('\t', r"\t")
    }

    pub fn entry(name: &str, program: &str, args: &[String]) -> String {
        let words = std::iter::once(program).chain(args.iter().map(String::as_str));
        let exec: Vec<String> = words.map(quote).collect();
        format!(
            "[Desktop Entry]\nType=Application\nName={}\nExec={}\nTerminal=false\n\
             X-GNOME-Autostart-enabled=true\n",
            value(name),
            value(&exec.join(" "))
        )
    }

    /// Whether the user has not turned it off.
    pub fn enabled(entry: &str) -> bool {
        !entry.lines().any(|line| {
            let (key, value) = line.split_once('=').unwrap_or_default();
            let is = |text| value.trim().eq_ignore_ascii_case(text);
            match key.trim() {
                "Hidden" => is("true"),
                "X-GNOME-Autostart-enabled" => is("false"),
                _ => false,
            }
        })
    }
}

#[cfg(target_os = "macos")]
mod os {
    use super::*;
    use crate::mac::login as service;

    fn failed(e: std::io::Error) -> Error {
        Error::failed(format!("the launch agent: {e}"))
    }

    fn file(login: &Login) -> Result<PathBuf> {
        let home = std::env::home_dir().ok_or_else(|| Error::failed("no home directory"))?;
        Ok(home.join(format!("Library/LaunchAgents/{}.plist", login.app_id)))
    }

    pub fn get(login: &Login) -> Result<LoginItem> {
        if service::enabled() {
            return Ok(LoginItem::by("smappservice"));
        }
        Ok(if file(login)?.exists() {
            LoginItem::by("launchagent")
        } else {
            LoginItem::default()
        })
    }

    /// The service takes a signed bundle and no arguments. An agent is for
    /// the rest.
    pub fn add(login: &Login, program: &Path, args: &[String]) -> Result<()> {
        let file = file(login)?;
        if args.is_empty() && service::register(true).is_ok() {
            // Not both, or the app starts twice.
            return super::remove(&file).map_err(failed);
        }
        let agent = agent::plist(&login.app_id, &program.to_string_lossy(), args);
        write(&file, &agent).map_err(failed)?;
        if service::enabled() {
            service::register(false)?;
        }
        Ok(())
    }

    pub fn remove(login: &Login) -> Result<()> {
        super::remove(&file(login)?).map_err(failed)?;
        if service::enabled() {
            service::register(false)?;
        }
        Ok(())
    }
}

#[cfg(any(target_os = "macos", test))]
#[cfg_attr(test, allow(dead_code))]
mod agent {
    fn string(text: &str) -> String {
        let text = text.replace('&', "&amp;").replace('<', "&lt;");
        format!("<string>{}</string>", text.replace('>', "&gt;"))
    }

    pub fn plist(label: &str, program: &str, args: &[String]) -> String {
        let words = std::iter::once(program).chain(args.iter().map(String::as_str));
        let words: String = words.map(|w| format!("\t\t{}\n", string(w))).collect();
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	{}
	<key>ProgramArguments</key>
	<array>
{words}	</array>
	<key>RunAtLoad</key>
	<true/>
</dict>
</plist>
"#,
            string(label)
        )
    }
}

#[cfg(windows)]
mod os {
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, WIN32_ERROR};
    use windows::Win32::System::Registry::{
        HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
    };
    use windows::core::{HSTRING, PCWSTR, w};

    use super::*;

    const RUN: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");

    fn unpackaged() -> Result<()> {
        if crate::win::packaged() {
            return Err(Error::Unsupported(
                "changing whether a packaged (MSIX) app starts at login: its package manifest \
                 has to declare a windows.startupTask extension, and this"
                    .into(),
            ));
        }
        Ok(())
    }

    /// `false` when there is no such value.
    fn found(answer: WIN32_ERROR) -> Result<bool> {
        if answer == ERROR_FILE_NOT_FOUND {
            return Ok(false);
        }
        answer.ok()?;
        Ok(true)
    }

    pub fn get(login: &Login) -> Result<LoginItem> {
        unpackaged()?;
        let name = HSTRING::from(&login.app_id);
        // SAFETY: only asks whether there is a text; the names end with 0.
        let answer = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                RUN,
                &name,
                RRF_RT_REG_SZ,
                None,
                None,
                None,
            )
        };
        Ok(if found(answer)? {
            LoginItem::by("registry")
        } else {
            LoginItem::default()
        })
    }

    pub fn add(login: &Login, program: &Path, args: &[String]) -> Result<()> {
        unpackaged()?;
        let line = command::line(&program.to_string_lossy(), args);
        let line: Vec<u16> = line.encode_utf16().chain([0]).collect();
        let (name, size) = (HSTRING::from(&login.app_id), size_of_val(&*line) as u32);
        // SAFETY: the text has the size given, with its 0. The call makes the
        // key.
        let answer = unsafe {
            let data = Some(line.as_ptr().cast());
            RegSetKeyValueW(HKEY_CURRENT_USER, RUN, &name, REG_SZ.0, data, size)
        };
        Ok(answer.ok()?)
    }

    pub fn remove(login: &Login) -> Result<()> {
        unpackaged()?;
        let name = HSTRING::from(&login.app_id);
        // SAFETY: the names end with 0.
        found(unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, &name) }).map(drop)
    }
}

#[cfg(any(windows, test))]
#[cfg_attr(test, allow(dead_code))]
mod command {
    /// Quotes an argument for `CommandLineToArgvW`.
    fn quote(arg: &str) -> String {
        let mut out = String::from("\"");
        let mut slashes = 0;
        for c in arg.chars() {
            if c == '"' {
                // Those before a quote count twice, and the quote needs one.
                out.extend(std::iter::repeat_n('\\', slashes + 1));
            }
            slashes = if c == '\\' { slashes + 1 } else { 0 };
            out.push(c);
        }
        out.extend(std::iter::repeat_n('\\', slashes));
        out + "\""
    }

    pub fn line(program: &str, args: &[String]) -> String {
        let mut out = quote(program);
        for arg in args {
            out.push(' ');
            if arg.is_empty() || arg.contains([' ', '\t', '"']) {
                out += &quote(arg);
            } else {
                out += arg;
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn an_autostart_entry() {
        let args = strings(&["--hidden", "a b", "$5 100%", r"c:\x", ""]);
        let entry = desktop::entry("My\nApp", "/opt/My App/app", &args);
        assert!(entry.contains("\nName=My\\nApp\n"), "{entry}");
        let exec = r#"Exec="/opt/My App/app" --hidden "a b" "\\$5 100%%" "c:\\\\x" """#;
        assert!(entry.contains(&format!("\n{exec}\n")), "{entry}");
        assert!(desktop::enabled(&entry));
        assert!(!desktop::enabled("[Desktop Entry]\nHidden = TRUE\n"));
        assert!(!desktop::enabled("X-GNOME-Autostart-enabled=false"));
    }

    #[test]
    fn a_launch_agent() {
        let plist = agent::plist("a.b", "/Applications/A&B.app", &strings(&["<x>"]));
        assert!(plist.contains("<key>Label</key>\n\t<string>a.b</string>"));
        let words = "\t\t<string>/Applications/A&amp;B.app</string>\n\
                     \t\t<string>&lt;x&gt;</string>\n\t</array>";
        assert!(plist.contains(words), "{plist}");
    }

    #[test]
    fn a_command_line_of_windows() {
        let args = strings(&["--x", "a b", r#"say "hi""#, r"c:\d e\", "", r"c:\f\"]);
        assert_eq!(
            command::line(r"C:\My App\app.exe", &args),
            r#""C:\My App\app.exe" --x "a b" "say \"hi\"" "c:\d e\\" "" c:\f\"#
        );
        let args = strings(&[r#"a\" b"#]);
        assert_eq!(command::line("a", &args), r#""a" "a\\\" b""#);
    }

    #[test]
    fn an_app_without_an_id_has_no_entry() {
        for app_id in ["", "../x"] {
            let login = Login {
                app_id: app_id.into(),
                name: String::new(),
            };
            assert!(matches!(login.get(), Err(Error::Unsupported(_))));
            assert!(login.set(false, &[]).is_err());
        }
    }
}
