//! `krate start` of a site whose server code runs in the server's process, on
//! a machine that has no JavaScript runtime.

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::path::Path;
use std::process::{Child, Command, Stdio};

struct Stop(Child);

impl Drop for Stop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn krate(root: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_krate-rs"));
    c.args(args)
        .current_dir(root)
        .env("NO_COLOR", "1")
        .env_remove("KRATE_SERVE_PORT")
        .env_remove("PORT");
    c
}

fn ask(port: u16, path: &str) -> String {
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(
        s,
        "GET {path} HTTP/1.1\r\nhost: a.test\r\nconnection: close\r\n\r\n"
    )
    .unwrap();
    let mut out = Vec::new();
    s.read_to_end(&mut out).unwrap();
    String::from_utf8_lossy(&out).into_owned()
}

#[test]
fn a_site_starts_without_a_javascript_runtime() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let runtime = krate_diag::paths::canonicalize(repo.join("packages/runtime")).unwrap();
    if !runtime.join("dist/krate-features.json").is_file() {
        assert!(
            !std::env::var("KRATE_REQUIRE_E2E").is_ok_and(|v| v == "1"),
            "KRATE_REQUIRE_E2E=1: the runtime is not built (pnpm build)"
        );
        eprintln!("skipped: the runtime is not built");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = krate_diag::paths::canonicalize(dir.path()).unwrap();
    let write = |rel: &str, text: &str| {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    };
    write(
        "package.json",
        r#"{"name":"without-node","private":true,"type":"module"}"#,
    );
    write(
        "krate.config.ts",
        "export default { ssr: { apiRuntime: 'opon', middlewareRuntime: 'opon', ssrRuntime: 'opon' } };\n",
    );
    write(
        "src/api/hello.ts",
        "import { shout } from 'dep';\nexport const GET = () => Response.json({ said: shout('hello'), jit: process.env.OPON_JIT ?? 'on' });\n",
    );
    write(
        "node_modules/dep/package.json",
        r#"{"name":"dep","version":"1.0.0","type":"module","main":"index.js"}"#,
    );
    write(
        "node_modules/dep/index.js",
        "export const shout = (s) => s.toUpperCase();\n",
    );
    write(
        "src/pages/index.tsx",
        "import { headers } from '@krate/runtime/server';\nexport const dynamic = 'force-dynamic';\nexport default async function P() { return <main><b>{(await headers()).get('host')}</b></main>; }\n",
    );
    write(
        "src/middleware.ts",
        "export const middleware = () => new Response(null, { headers: { 'x-middleware-next': '1', 'x-mw': 'yes' } });\n",
    );
    let link = root.join("node_modules/@krate/runtime");
    std::fs::create_dir_all(link.parent().unwrap()).unwrap();
    krate_diag::paths::link_dir(runtime, &link).unwrap();
    let out = krate(&root, &["build"]).output().unwrap();
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{text}");

    // Neither the packages nor a runtime are there any more. A build's JIT
    // setting does not reach the server either.
    std::fs::rename(root.join("node_modules"), root.join("gone")).unwrap();
    let mut child = krate(&root, &["start", "--port", "0", "--host", "127.0.0.1"])
        .env("PATH", root.join("nothing"))
        .env("OPON_JIT", "0")
        .env("KRATE_BUILD_JIT_OFF", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let _stop = Stop(child);
    let port = lines
        .by_ref()
        .map_while(Result::ok)
        .find_map(|l| {
            let (_, rest) = l.split_once("http://")?;
            let port = rest.split_once(':')?.1;
            let digits = port
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(port.len());
            port[..digits].parse::<u16>().ok()
        })
        .expect("the address of the server");
    std::thread::spawn(move || lines.for_each(drop));
    let api = ask(port, "/api/hello");
    assert!(api.contains(r#"{"said":"HELLO","jit":"on"}"#), "{api}");
    assert!(api.contains("x-mw: yes"), "{api}");
    let page = ask(port, "/");
    assert!(page.contains("<b>a.test</b>"), "{page}");
}
