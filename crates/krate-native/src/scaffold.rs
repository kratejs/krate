//! The starter app of `krate native init`.

use std::path::Path;

use krate_diag::Diagnostic;

const CODE: &str = "KR7205";

const APP: [(&str, &str); 5] = [
    (
        "package.json",
        include_str!("scaffold/app/package.json.tmpl"),
    ),
    (
        "krate.config.ts",
        include_str!("scaffold/app/krate.config.ts.tmpl"),
    ),
    (
        "tsconfig.json",
        include_str!("scaffold/app/tsconfig.json.tmpl"),
    ),
    (".gitignore", include_str!("scaffold/app/gitignore.tmpl")),
    (
        "src/lib/greet.host.ts",
        include_str!("scaffold/app/greet.host.ts.tmpl"),
    ),
];
const PAGE: &str = include_str!("scaffold/app/index.tsx.tmpl");
const GO: [(&str, &str); 2] = [
    ("go.mod", include_str!("scaffold/go/go.mod.tmpl")),
    (
        "src/lib/tasks.go",
        include_str!("scaffold/go/tasks.go.tmpl"),
    ),
];
const GO_PAGE: &str = include_str!("scaffold/go/index.tsx.tmpl");
const RUST: (&str, &str) = (
    "src/lib/tasks.rs",
    include_str!("scaffold/rust/tasks.rs.tmpl"),
);
const RUST_PAGE: &str = include_str!("scaffold/rust/index.tsx.tmpl");

/// What to write.
#[derive(Debug, Clone, Default)]
pub struct Options<'o> {
    /// Also host code in Go.
    pub go: bool,
    /// Or in Rust.
    pub rust: bool,
    /// The version of the packages of Krate.
    pub version: &'o str,
    /// A checkout of the Go package for host code, relative to the app.
    pub native: Option<String>,
}

fn title(name: &str) -> String {
    let words = name.split(['-', '_', ' ', '.']).filter(|w| !w.is_empty());
    let title = words.map(|w| {
        let mut letters = w.chars();
        let first = letters.next().map(|c| c.to_uppercase().to_string());
        first.unwrap_or_default() + letters.as_str()
    });
    let title = title.collect::<Vec<_>>().join(" ");
    if title.is_empty() {
        "My App".into()
    } else {
        title
    }
}

fn slug(name: &str) -> String {
    let lower = name.to_lowercase();
    let words = lower.split(|c: char| !c.is_ascii_alphanumeric());
    let slug = words
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    if slug.is_empty() { "app".into() } else { slug }
}

/// Text inside of a JavaScript string in single quotes.
fn quoted(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('\'', "\\'")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

/// Text of an element in JSX.
fn markup(text: &str) -> String {
    let text = krate_diag::escape::html(text);
    text.replace('{', "&#123;").replace('}', "&#125;")
}

fn error(file: &str, message: &str, hint: &str) -> Box<Diagnostic> {
    Box::new(Diagnostic::new(file, 1, 1, message, hint, "").with_code(CODE))
}

/// Writes the starter app and gives its files. It never writes over one.
pub fn init(dir: &Path, options: &Options<'_>) -> Result<Vec<&'static str>, Box<Diagnostic>> {
    let full = krate_diag::paths::canonicalize(dir)
        .or_else(|_| std::path::absolute(dir))
        .unwrap_or_else(|_| dir.to_owned());
    let name = full.file_name().unwrap_or_default().to_string_lossy();
    let (slug, title) = (slug(&name), title(&name));
    let native = options.native.as_ref().map_or(String::new(), |path| {
        const MODULE: &str = "github.com/kratejs/krate/packages/native";
        // A path with a space or a quote needs quotes in go.mod.
        let path = serde_json::Value::from(path.replace('\\', "/"));
        format!("\nrequire {MODULE} v0.0.0\n\nreplace {MODULE} => {path}\n")
    });
    let id = slug.replace('-', "");
    let digit = id.starts_with(|c: char| c.is_ascii_digit());
    let id = format!("com.example.{}{id}", if digit { "app" } else { "" });
    let fill = |text: &str| {
        text.replace("{{name}}", &slug)
            .replace("{{product}}", &quoted(&title))
            .replace("{{title}}", &markup(&title))
            .replace("{{appId}}", &id)
            .replace("{{version}}", options.version)
            .replace("{{native}}", &native)
    };
    let mut files = APP.to_vec();
    let cargo = krate_build::cargo::starter(false, true);
    let page = match (options.go, options.rust) {
        (true, true) => {
            let hint = "choose one; an app can get host code in the other language later";
            return Err(error("--go", "--go and --rust are both given", hint));
        }
        (true, false) => {
            files.extend(GO);
            GO_PAGE
        }
        (false, true) => {
            files.extend([("Cargo.toml", &*cargo), RUST]);
            RUST_PAGE
        }
        (false, false) => PAGE,
    };
    files.push(("src/pages/index.tsx", page));
    // Check every parent before writing the first file. A blocked src/pages
    // would otherwise leave a package.json that prevents retrying init.
    for (file, _) in &files {
        let to = dir.join(file);
        for parent in to.ancestors().skip(1).take_while(|p| p.starts_with(dir)) {
            if parent.is_symlink() && parent != dir {
                return Err(error(
                    file,
                    &format!("{} is a symbolic link", parent.display()),
                    "choose a directory without linked starter folders",
                ));
            }
            if parent.exists() && !parent.is_dir() {
                return Err(error(
                    file,
                    &format!("{} is not a directory", parent.display()),
                    "choose a different directory or move the blocking file",
                ));
            }
        }
    }
    if let Some((there, _)) = files
        .iter()
        .find(|(f, _)| dir.join(f).symlink_metadata().is_ok())
    {
        return Err(error(
            there,
            &format!("{there} already exists"),
            "run krate native init in an empty directory, or remove the file",
        ));
    }
    for (file, text) in &files {
        let to = dir.join(file);
        let write = || {
            std::fs::create_dir_all(to.parent().unwrap_or(dir))?;
            use std::io::Write;
            std::fs::File::create_new(&to)?.write_all(fill(text).as_bytes())
        };
        write().map_err(|e| error(file, &e.to_string(), "check that the directory is writable"))?;
    }
    Ok(files.into_iter().map(|(file, _)| file).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocked_directories_leave_no_partial_project() {
        let top = tempfile::tempdir().unwrap();
        let dir = top.path();
        std::fs::create_dir(dir.join("src")).unwrap();
        let blocked = dir.join("src/pages");
        std::fs::write(&blocked, "keep").unwrap();
        assert!(init(dir, &Options::default()).is_err());
        assert!(!dir.join("package.json").exists());
        assert_eq!(std::fs::read_to_string(&blocked).unwrap(), "keep");
        std::fs::remove_file(blocked).unwrap();
        assert!(init(dir, &Options::default()).is_ok());
        assert_eq!(quoted("one\ntwo\r"), "one\\ntwo\\r");
    }

    #[cfg(unix)]
    #[test]
    fn init_does_not_write_through_links() {
        let top = tempfile::tempdir().unwrap();
        let app = top.path().join("project");
        std::fs::create_dir(&app).unwrap();
        for (name, dest) in [
            ("src", top.path().to_owned()),
            ("package.json", top.path().join("missing")),
        ] {
            let link = app.join(name);
            std::os::unix::fs::symlink(&dest, &link).unwrap();
            assert!(init(&app, &Options::default()).is_err());
            assert!(!app.join("krate.config.ts").exists());
            assert!(!top.path().join("missing").exists());
            std::fs::remove_file(link).unwrap();
        }
    }

    #[test]
    fn a_starter_app_is_written_once() {
        let top = tempfile::tempdir().expect("a directory");
        let dir = top.path().join("my-first_app");
        let options = Options {
            go: true,
            rust: false,
            version: "1.2.3",
            native: Some("../../packages/native".into()),
        };
        let files = init(&dir, &options).expect("written");
        assert_eq!(files.len(), 8);
        let read = |file: &str| std::fs::read_to_string(dir.join(file)).expect(file);
        for file in &files {
            assert!(!read(file).contains("{{"), "{file}: {}", read(file));
        }
        assert!(read("package.json").contains("\"@krate/app\": \"1.2.3\""));
        assert!(read("package.json").contains("\"name\": \"my-first-app\""));
        let config = read("krate.config.ts");
        assert!(
            config.contains("appId: 'com.example.myfirstapp'"),
            "{config}"
        );
        assert!(config.contains("productName: 'My First App'"), "{config}");
        assert!(read("go.mod").contains("packages/native => \"../../packages/native\"\n"));
        assert!(read("src/pages/index.tsx").contains("tasks.go"));
        let again = init(&dir, &options).expect_err("there already");
        assert_eq!((again.code.as_str(), &*again.file), (CODE, "package.json"));
    }

    #[test]
    fn a_starter_app_with_rust() {
        let top = tempfile::tempdir().expect("a directory");
        let options = Options {
            rust: true,
            version: "1.2.3",
            ..Options::default()
        };
        let files = init(top.path(), &options).expect("written");
        assert!(files.contains(&"Cargo.toml") && files.contains(&"src/lib/tasks.rs"));
        let read = |file: &str| std::fs::read_to_string(top.path().join(file)).expect(file);
        assert!(read("src/pages/index.tsx").contains("tasks.rs"));
        assert!(read("Cargo.toml").contains(".krate/native/rusthost/src/lib.rs"));
        let both = Options {
            go: true,
            ..options
        };
        let other = top.path().join("other");
        assert!(init(&other, &both).is_err() && !other.exists());
    }

    #[test]
    fn names_of_directories() {
        assert_eq!(title("n\u{e9}w app's"), "N\u{e9}w App's");
        assert_eq!(slug("#1 N\u{e9}w!"), "1-n-w");
        assert_eq!((title("..."), slug("...")), ("My App".into(), "app".into()));
    }
}
