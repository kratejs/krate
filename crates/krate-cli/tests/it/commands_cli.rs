//! The commands as a shell runs them: types, typecheck, upgrade, plugin,
//! doctor --fix and what every command does with its arguments. Package
//! managers are fakes on PATH (npm-style `.cmd` files on Windows) and the
//! registry is a local server.

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::Command;

const VERSION: &str = env!("CARGO_PKG_VERSION");

pub struct Project {
    dir: tempfile::TempDir,
    root: PathBuf,
}

impl Project {
    /// A project whose path has a space, a non-ASCII letter, "#" and "%".
    pub fn new(files: &[(&str, &str)]) -> Project {
        let dir = tempfile::tempdir().unwrap();
        let root = krate_diag::paths::canonicalize(dir.path())
            .unwrap()
            .join("my app \u{e9} #1 50%");
        let p = Project { dir, root };
        for (f, text) in files {
            p.put(f, text);
        }
        p
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn put(&self, file: &str, text: &str) {
        let p = self.root.join(file);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn read(&self, file: &str) -> String {
        std::fs::read_to_string(self.root.join(file)).unwrap_or_default()
    }

    pub fn krate(&self, args: &[&str]) -> (i32, String) {
        self.krate_with(args, &[])
    }

    fn krate_with(&self, args: &[&str], env: &[(&str, &str)]) -> (i32, String) {
        let bin = self.dir.path().join("bin");
        let path = std::env::var_os("PATH").unwrap_or_default();
        let path =
            std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&path))).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_krate-rs"))
            .args(args)
            .current_dir(&self.root)
            .env("PATH", path)
            .env("FAKE_PM_LOG", self.dir.path().join("pm.log"))
            // Nothing here may reach the real registry.
            .env("npm_config_registry", "http://127.0.0.1:9")
            .envs(env.iter().copied())
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned()
            + &String::from_utf8_lossy(&out.stderr);
        (out.status.code().unwrap_or(-1), strip_ansi(&text))
    }

    /// Puts a package manager on PATH that logs its arguments and installs
    /// `name@version` arguments as empty packages.
    fn fake_pm(&self, name: &str) {
        let bin = self.dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(
            bin.join("fake.cjs"),
            r#"const fs = require('fs'), path = require('path');
const args = process.argv.slice(2);
fs.appendFileSync(process.env.FAKE_PM_LOG, args.join(' ') + '\n');
if (args.some((a) => a.includes('refuse'))) process.exit(7);
const pkg = fs.existsSync('package.json') ? JSON.parse(fs.readFileSync('package.json', 'utf8')) : {};
for (const spec of args.filter((a) => !a.startsWith('-') && a !== 'add' && a !== 'install')) {
  const at = spec.indexOf('@', 1);
  const name = spec.startsWith('.') ? 'from-a-path' : at > 0 ? spec.slice(0, at) : spec;
  const version = at > 0 ? spec.slice(at + 1) : '1.0.0';
  const dir = path.join('node_modules', name);
  fs.mkdirSync(dir, { recursive: true });
  fs.writeFileSync(path.join(dir, 'package.json'), JSON.stringify({ name, version }));
  if (name.includes('go-plugin')) fs.writeFileSync(path.join(dir, 'index.js'), "module.exports = () => ({ runtime: 'go' });");
  (pkg.dependencies ||= {})[name] = version;
}
fs.writeFileSync('package.json', JSON.stringify(pkg));
"#,
        )
        .unwrap();
        if cfg!(windows) {
            // As npm installs them: a shell script beside the .cmd file.
            std::fs::write(bin.join(name), "#!/bin/sh\nexit 9\n").unwrap();
            std::fs::write(
                bin.join(format!("{name}.cmd")),
                "@node \"%~dp0fake.cjs\" %*\r\n",
            )
            .unwrap();
        } else {
            let file = bin.join(name);
            std::fs::write(
                &file,
                "#!/bin/sh\nexec node \"$(dirname \"$0\")/fake.cjs\" \"$@\"\n",
            )
            .unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
    }

    /// What the fake package manager was called with.
    fn calls(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("pm.log")).unwrap_or_default()
    }
}

/// The text without terminal colour sequences.
fn strip_ansi(s: &str) -> String {
    let mut out = String::new();
    let mut parts = s.split("\u{1b}[");
    out.push_str(parts.next().unwrap_or(""));
    for p in parts {
        out.push_str(p.split_once('m').map_or("", |x| x.1));
    }
    out
}

fn has_node() -> bool {
    let ok = Command::new("node").arg("--version").output().is_ok();
    assert!(
        ok || std::env::var_os("KRATE_REQUIRE_E2E").is_none(),
        "node is required"
    );
    ok
}

/// A registry with these dist-tags of @krate/core.
fn registry(tags: &'static [(&'static str, &'static str)]) -> String {
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", server.local_addr().unwrap());
    std::thread::spawn(move || {
        for mut s in server.incoming().flatten() {
            let mut head = Vec::new();
            let mut buf = [0; 1024];
            while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                match s.read(&mut buf) {
                    Ok(n) if n > 0 => head.extend_from_slice(&buf[..n]),
                    _ => break,
                }
            }
            let head = String::from_utf8_lossy(&head).into_owned();
            let path = head.split(' ').nth(1).unwrap_or("");
            let found = tags
                .iter()
                .find(|(tag, _)| path == format!("/@krate%2Fcore/{tag}"));
            let (status, body) = match found {
                Some((_, v)) => ("200 OK", format!("{{\"version\":\"{v}\"}}")),
                None => ("404 Not Found", "{}".to_owned()),
            };
            let _ = write!(
                s,
                "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    url
}

const HOME: (&str, &str) = (
    "src/pages/index.tsx",
    "export default function Home() { return <h1>x</h1>; }\n",
);

#[test]
fn arguments_are_checked_the_same_way_for_every_command() {
    let p = Project::new(&[HOME]);
    let (code, out) = p.krate(&["version"]);
    assert_eq!(
        (code, out.trim()),
        (0, &*format!("krate v{VERSION} (rust)"))
    );
    for args in [
        &["help", "types"][..],
        &["types", "--help"],
        &["types", "-h"],
    ] {
        let (code, out) = p.krate(args);
        assert_eq!(code, 0);
        assert!(
            out.starts_with("Usage: krate types [dir]"),
            "{args:?}: {out}"
        );
    }
    for (args, want) in [
        (&[][..], "Usage: krate [flags] <command> [dir]"),
        (&["nope"], "Unknown command: nope"),
        (&["fix", "--aply"], "Unknown flag: --aply"),
        (&["migrate", "nextjs", "--froce"], "Unknown flag: --froce"),
        (&["mcp", "--port", "abc"], "invalid --port \"abc\""),
        (
            &["fix", "--config", "x.ts"],
            "--config x.ts: file not found",
        ),
        (
            &["info", "--config", "x.ts"],
            "--config x.ts: file not found",
        ),
        (
            &["--config", "x.ts", "types"],
            "--config x.ts: file not found",
        ),
        (&["types", "gone"], "does not exist"),
    ] {
        let (code, out) = p.krate(args);
        assert_eq!(code, 1, "{args:?}: {out}");
        assert!(out.contains(want), "{args:?}: {out}");
    }
}

#[test]
fn types_are_written_without_a_build() {
    let p = Project::new(&[
        HOME,
        ("src/pages/blog/[slug].tsx", HOME.1),
        ("src/pages/404.tsx", HOME.1),
        ("src/pages/guide.md", "# Guide\n"),
        (
            "krate.config.ts",
            "export default { content: { posts: { dir: 'content/posts', schema: { title: { type: 'string', required: true }, order: 'number' } } } };\n",
        ),
        (
            "content/posts/one.md",
            "---\ntitle: One\norder: 2\n---\nText\n",
        ),
    ]);
    let (code, out) = p.krate(&["types"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("Types written to"), "{out}");
    let routes = p.read(".krate/types/routes.d.ts");
    for want in [
        "  | \"/\"\n",
        "  | \"/guide\"\n",
        "  | `/blog/${string}`\n",
        "\"/blog/[slug]\": { slug: string };",
        "readonly source: \"src/pages/blog/[slug].tsx\"",
    ] {
        assert!(routes.contains(want), "{want}\n{routes}");
    }
    assert!(!routes.contains("404"), "{routes}");
    assert!(
        p.read(".krate/types/content.d.ts")
            .contains("title: string;")
    );
    assert!(
        p.read("src/krate-content.d.ts")
            .contains("declare module \"krate/content\"")
    );
    assert!(
        p.read("src/krate-env.d.ts")
            .contains("../.krate/types/content.js")
    );
    assert!(!p.root.join("dist").exists());

    p.put("content/posts/two.md", "---\norder: 1\n---\nText\n");
    let (code, out) = p.krate(&["types"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("two.md") && out.contains("title"), "{out}");
}

#[test]
fn typecheck_leaves_out_tier_decorator_errors() {
    if !has_node() {
        return;
    }
    let p = Project::new(&[
        HOME,
        ("package.json", r#"{"packageManager":"npm@11.0.0"}"#),
        (
            "src/a.tsx",
            "@server\nexport function A() { return null; }\nconst n: string = 1;\n",
        ),
    ]);
    let (code, out) = p.krate(&["typecheck"]);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("typescript is not installed in this project"),
        "{out}"
    );
    assert!(out.contains("npm install --save-dev typescript"), "{out}");

    let tsc = |lines: &str, code: i32| {
        p.put(
            "node_modules/typescript/bin/tsc",
            &format!(
                "if (process.argv.slice(2).join(' ') !== '--noEmit --pretty false') process.exit(9);\nif (!require('fs').existsSync('src/krate-env.d.ts')) process.exit(8);\nprocess.stdout.write({lines:?});\nprocess.exitCode = {code};\n"
            ),
        );
        p.krate(&["typecheck"])
    };
    let tier = "src/a.tsx(1,2): error TS1206: Decorators are not valid here.\n";
    let (code, out) = tsc(tier, 2);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("No type errors") && !out.contains("TS1206"),
        "{out}"
    );
    let real = "src/a.tsx(3,7): error TS2322: Type 'number' is not assignable to type 'string'.\n";
    let (code, out) = tsc(&format!("{tier}{real}"), 2);
    assert_eq!(code, 1, "{out}");
    assert_eq!(out, real);
    // A compiler that fails without naming an error is not a pass.
    let (code, _) = tsc("", 1);
    assert_eq!(code, 1);
}

#[test]
fn upgrade_moves_every_krate_package_together() {
    if !has_node() {
        return;
    }
    let p = Project::new(&[(
        "package.json",
        r#"{"packageManager":"pnpm@11.9.0","dependencies":{"@krate/core":"^0.5.0","@krate/local":"workspace:*","react":"19.0.0"},"devDependencies":{"@krate/ts-plugin":"0.5.0"}}"#,
    )]);
    p.put(
        "node_modules/@krate/core/package.json",
        r#"{"name":"@krate/core","version":"0.5.0"}"#,
    );
    p.fake_pm("pnpm");
    let url = registry(&[("alpha", "0.7.0-alpha.3"), ("latest", "0.7.0-alpha.3")]);
    let env = [("npm_config_registry", url.as_str())];

    let (code, out) = p.krate_with(&["upgrade", "alpha", "--dry-run"], &env);
    assert_eq!(code, 0, "{out}");
    for want in [
        "alpha resolves to v0.7.0-alpha.3",
        "Upgrading 2 @krate package(s)",
        "0.5.0 -> 0.7.0-alpha.3",
        "0.5.0 (not installed) -> 0.7.0-alpha.3",
        "workspace:* (a package of this repository, left as it is)",
        "$ pnpm add @krate/core@0.7.0-alpha.3\n",
        "$ pnpm add -D @krate/ts-plugin@0.7.0-alpha.3\n",
        "Dry run: nothing was changed.",
    ] {
        assert!(out.contains(want), "{want}\n{out}");
    }
    assert_eq!(p.calls(), "");

    let (code, out) = p.krate_with(&["upgrade"], &env);
    assert_eq!(code, 0, "{out}");
    assert_eq!(
        p.calls(),
        "add @krate/core@0.7.0-alpha.3\nadd -D @krate/ts-plugin@0.7.0-alpha.3\n"
    );
    assert!(out.contains("Installed:"), "{out}");

    // An exact version needs no registry; a directory is a project.
    let dir = p.root.to_string_lossy().into_owned();
    let elsewhere = Project::new(&[("x", "")]);
    std::fs::rename(p.dir.path().join("bin"), elsewhere.dir.path().join("bin")).unwrap();
    let (code, out) = elsewhere.krate(&["upgrade", &dir, "v0.7.0-alpha.3"]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("Everything is already at v0.7.0-alpha.3."),
        "{out}"
    );
    let (_, out) = elsewhere.krate(&["upgrade", "0.6.0", &dir, "--dry-run"]);
    assert!(out.contains("-> 0.6.0 (downgrade)"), "{out}");
    let (_, out) = elsewhere.krate(&["upgrade", "0.6.0", &dir, "-g", "--dry-run"]);
    assert!(out.contains("$ pnpm add -g @krate/core@0.6.0\n"), "{out}");
    let (code, out) = elsewhere.krate(&["upgrade", "0.0.1-refuse", &dir]);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("the package manager exited with status 7"),
        "{out}"
    );
}

/// `krate upgrade` without a version stays on the channel of the installed
/// prerelease and never goes back.
#[test]
fn upgrade_without_a_version_follows_the_channel() {
    let plan = |core: &str, tags| {
        let p = Project::new(&[(
            "package.json",
            r#"{"packageManager":"npm@11.0.0","dependencies":{"@krate/core":"^0.5.0","@krate/runtime":"^0.5.0"}}"#,
        )]);
        for (name, version) in [("core", core), ("runtime", "0.7.0-alpha.2")] {
            p.put(
                &format!("node_modules/@krate/{name}/package.json"),
                &format!(r#"{{"name":"@krate/{name}","version":"{version}"}}"#),
            );
        }
        let (code, out) = p.krate_with(
            &["upgrade", "--dry-run"],
            &[("npm_config_registry", &registry(tags))],
        );
        assert_eq!(code, 0, "{out}");
        out
    };
    let has = |out: &str, wants: &[&str]| {
        for w in wants {
            assert!(out.contains(w), "{w}\n{out}");
        }
        assert!(!out.contains("downgrade"), "{out}");
    };
    // A newer alpha, while latest is an older release.
    let out = plan(
        "0.7.0-alpha.3",
        &[("latest", "0.6.0"), ("alpha", "0.7.0-alpha.10")],
    );
    has(
        &out,
        &[
            "alpha resolves to v0.7.0-alpha.10",
            "@krate/core@0.7.0-alpha.10 @krate/runtime@0.7.0-alpha.10",
        ],
    );
    // The release is out.
    let out = plan(
        "0.7.0-alpha.3",
        &[("latest", "0.7.0"), ("alpha", "0.7.0-alpha.10")],
    );
    has(&out, &["latest resolves to v0.7.0\n", "@krate/core@0.7.0 "]);
    // The tag is gone and latest is older: core stays, the rest joins it.
    let out = plan("0.7.0-alpha.3", &[("latest", "0.6.0")]);
    has(
        &out,
        &[
            "v0.7.0-alpha.3 is newer and stays",
            "@krate/runtime@0.7.0-alpha.3",
        ],
    );
    // Already the newest.
    let out = plan(
        "0.7.0-alpha.2",
        &[("latest", "0.6.0"), ("alpha", "0.7.0-alpha.2")],
    );
    has(&out, &["Everything is already at v0.7.0-alpha.2."]);
    // A release is offered releases; a package ahead of it is left there.
    let out = plan("0.6.0", &[("latest", "0.6.1"), ("alpha", "0.7.0-alpha.3")]);
    has(
        &out,
        &[
            "0.6.0 -> 0.6.1",
            "0.7.0-alpha.2 (newer, left as it is)",
            "$ npm install --save-prod @krate/core@0.6.1\n",
        ],
    );
}

#[test]
fn a_global_upgrade_goes_by_the_running_version() {
    let p = Project::new(&[("package-lock.json", "{}")]);
    let run = |tags| {
        let env = [("npm_config_registry", registry(tags))];
        let env = [(env[0].0, env[0].1.as_str())];
        p.krate_with(&["upgrade", "--global", "--dry-run"], &env)
    };
    let (code, out) = run(&[("latest", "0.0.1")]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains(&format!("v{VERSION} is newer and stays")),
        "{out}"
    );
    assert!(!out.contains("npm install"), "{out}");
    let (_, out) = run(&[("latest", "99.0.0")]);
    assert!(
        out.contains("$ npm install -g @krate/core@99.0.0\n"),
        "{out}"
    );
}

#[test]
fn upgrade_says_what_is_missing() {
    let p = Project::new(&[("x", "")]);
    for (manifest, args, want) in [
        (None, &["upgrade", "0.6.0"][..], "no package.json in"),
        (
            Some("{}"),
            &["upgrade", "0.6.0"],
            "declares no @krate/* packages",
        ),
        (Some("{"), &["upgrade", "0.6.0"], "package.json: "),
        (
            Some(r#"{"dependencies":{"@krate/core":"0.5.0"}}"#),
            &["upgrade", "next"],
            "cannot look up @krate/core@next",
        ),
        (
            Some("{}"),
            &["upgrade", "^0.6"],
            "is not a version or a dist-tag",
        ),
    ] {
        if let Some(m) = manifest {
            p.put("package.json", m);
        }
        let (code, out) = p.krate(args);
        assert_eq!(code, 1, "{out}");
        assert!(out.contains(want), "{want}\n{out}");
    }
}

#[test]
fn plugin_add_installs_and_shows_the_config() {
    if !has_node() {
        return;
    }
    let p = Project::new(&[("package.json", "{}"), ("yarn.lock", "")]);
    p.fake_pm("yarn");
    let (code, out) = p.krate(&["plugin", "add", "@scope/krate-rss@^1.0.0"]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("import { krateRss } from '@scope/krate-rss';"),
        "{out}"
    );
    assert_eq!(p.calls(), "add @scope/krate-rss@^1.0.0\n");
    // The name of a package given by its path comes from package.json.
    let (code, out) = p.krate(&["plugin", "add", "./plugins/x"]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("import { fromAPath } from 'from-a-path';"),
        "{out}"
    );
    let (code, out) = p.krate(&["plugin", "add", "krate-go-plugin"]);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("krate-go-plugin is a Go binary plugin"),
        "{out}"
    );
    assert!(!out.contains("import {"), "{out}");
    let (code, out) = p.krate(&["plugin", "add", "refuse"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("Install failed: yarn"), "{out}");
}

#[test]
fn doctor_repairs_an_old_core_and_an_old_cache() {
    if !has_node() {
        return;
    }
    let p = Project::new(&[
        HOME,
        (
            "package.json",
            r#"{"dependencies":{"@krate/core":"0.0.1"}}"#,
        ),
        ("package-lock.json", "{}"),
        (
            "node_modules/@krate/core/package.json",
            r#"{"name":"@krate/core","version":"0.0.1"}"#,
        ),
        (
            ".krate/cache/build/stamp.json",
            r#"{"krate":"0.5.0","schema":"1"}"#,
        ),
        (".krate/cache/build/pages/a.json", "{}"),
        (".git/HEAD", ""),
    ]);
    p.fake_pm("npm");
    let (code, out) = p.krate(&["doctor"]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("3 issue(s) can be fixed automatically"),
        "{out}"
    );
    assert_eq!(p.calls().lines().filter(|l| *l != "--version").count(), 0);
    let (code, out) = p.krate(&["doctor", "--fix"]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains(&format!("versions: moved @krate packages to v{VERSION}")),
        "{out}"
    );
    assert!(out.contains("cache: removed .krate/cache"), "{out}");
    assert!(
        p.calls()
            .contains(&format!("install --save-prod @krate/core@{VERSION}")),
        "{}",
        p.calls()
    );
    assert!(p.read(".gitignore").contains(".krate/\ndist/\n"));
    let (_, out) = p.krate(&["doctor", "--fix"]);
    assert!(out.contains("Nothing to fix."), "{out}");
}

#[test]
fn a_run_is_logged_when_the_config_asks() {
    let p = Project::new(&[
        HOME,
        (
            "dist/index.html",
            "<!doctype html><html><body><img src=x></body></html>",
        ),
        (
            "krate.config.ts",
            "export default { logs: { enabled: true, dir: 'my logs' } };\n",
        ),
    ]);
    let (_, out) = p.krate(&["check", "--no-build"]);
    assert!(out.contains("log saved to my logs/"), "{out}");
    assert!(out.contains("Quality report"), "{out}");
    let logs: Vec<_> = std::fs::read_dir(p.root.join("my logs"))
        .unwrap()
        .flatten()
        .collect();
    assert_eq!(logs.len(), 1);
    let text = std::fs::read_to_string(logs[0].path()).unwrap();
    assert!(
        text.lines().next().unwrap().ends_with("Z krate check"),
        "{text}"
    );
    assert!(
        text.contains("Quality report") && !text.contains('\u{1b}'),
        "{text}"
    );
    p.put(
        "krate.config.ts",
        "export default { logs: { enabled: true, dir: '../out' } };\n",
    );
    let (_, out) = p.krate(&["check", "--no-build"]);
    assert!(
        out.contains("must be a directory inside the project"),
        "{out}"
    );
    assert!(out.contains("Quality report"), "{out}");
}

#[test]
fn a_build_prints_the_sizes_only_when_asked() {
    let runtime = krate_diag::paths::canonicalize(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/runtime"),
    )
    .unwrap();
    if !runtime.join("dist/krate-features.json").is_file() {
        assert!(std::env::var_os("KRATE_REQUIRE_E2E").is_none());
        return;
    }
    let page = |n: usize| {
        format!(
            "export default function P() {{ return <main>{{Array.from({{ length: {n} }}, (_, i) => (i * 7919) % 10007).join(' ')}}</main>; }}\n"
        )
    };
    let p = Project::new(&[
        ("src/pages/index.tsx", &page(3000)),
        (
            "krate.config.ts",
            "export default { checks: { a11y: 'off', seo: 'off', budget: { route: 1 } } };\n",
        ),
        ("node_modules/@krate/x", ""),
    ]);
    krate_diag::paths::link_dir(&runtime, p.root.join("node_modules/@krate/runtime")).unwrap();
    let build = |args: &[&str]| {
        let (code, out) = p.krate(&[&["build"], args].concat());
        assert_eq!(code, 0, "{out}");
        out
    };
    let quiet = |out: &str| {
        for no in ["Total gzip", "gzip sizes", "vs last", "total shipped"] {
            assert!(!out.contains(no), "{no}\n{out}");
        }
        // What is over budget is still said.
        assert!(out.contains("perf/route-budget"), "{out}");
    };
    let out = build(&[]);
    quiet(&out);
    assert!(out.contains("  Done! 1 page (built in "), "{out}");
    p.put("src/pages/about.tsx", &page(10));
    let out = build(&["--table"]);
    // Compared with a build that printed nothing.
    for want in [
        "Total gzip  vs last",
        "total shipped +",
        "Done! 2 pages (built in ",
    ] {
        assert!(out.contains(want), "{want}\n{out}");
    }
    assert!(!out.contains("gzip sizes"), "{out}");
    let about = out.lines().find(|l| l.contains("/about/ ")).unwrap();
    assert!(about.ends_with("new"), "{out}");
    p.put("src/pages/about.tsx", &page(9000));
    quiet(&build(&["--no-summary"]));
    let out = build(&["--table"]);
    let about = out.lines().find(|l| l.contains("/about/ ")).unwrap();
    assert!(about.ends_with(" ="), "{out}");
}

#[test]
fn info_reports_the_config_it_read() {
    let p = Project::new(&[
        HOME,
        (
            "krate.config.mjs",
            "export default { logs: { enabled: true } };\n",
        ),
    ]);
    let (code, out) = p.krate(&["info", "--json"]);
    assert_eq!(code, 0, "{out}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert!(
        v["config"]["file"]
            .as_str()
            .unwrap()
            .ends_with("krate.config.mjs")
    );
    assert_eq!(v["config"]["logs"], true);
    assert_ne!(v["os"], "macos");
}

#[test]
fn go_init_reports_its_steps() {
    let p = Project::new(&[HOME]);
    let (code, out) = p.krate(&["go:init"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("- wrote go.mod (module my-app-1-50)"), "{out}");
    assert!(Path::new(&p.root).join("go.work").exists());
}
