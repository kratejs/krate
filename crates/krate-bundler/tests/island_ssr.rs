//! Build-time rendering of Preact islands in Node: the result channel is
//! not stdout, an island that throws is reported and a timer left running
//! does not hold the build.

mod common;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use common::*;

fn preact() -> PathBuf {
    repo()
        .join("examples/node_modules/preact")
        .canonicalize()
        .expect("preact in examples/node_modules (pnpm install)")
}

fn has_node() -> bool {
    std::process::Command::new("node")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

#[test]
fn island_render_protocol() {
    if !runtime_built() || !has_node() {
        eprintln!("skipped: needs the built runtime and node");
        return;
    }
    let root = project("island-ssr");
    link_package(&root, "preact", &preact());
    write(
        &root,
        "node_modules/fake-lib/package.json",
        r#"{"name":"fake-lib","version":"1.0.0","main":"index.js"}"#,
    );
    write(
        &root,
        "node_modules/fake-lib/index.js",
        r#"import { jsx } from 'react/jsx-runtime';
import { useState } from 'react';
export function Noisy({ label }) { useState(0); process.stdout.write('{"not": "json'); console.log('more noise'); return jsx('i', { children: label }); }
export function Throws({ label }) { useState(0); throw new Error('boom-' + label); }
export function Timer({ label }) { useState(0); setInterval(() => {}, 1000); return jsx('u', { children: label }); }
"#,
    );
    write(
        &root,
        "src/pages/index.tsx",
        r#"import { Noisy, Throws, Timer } from 'fake-lib';
export default function Page() {
  return (
    <main>
      <Noisy label="noisy" />
      <Throws label="x" />
      <Timer label="timer" />
    </main>
  );
}
"#,
    );
    let start = Instant::now();
    let out = build(&config(&root)).expect("build");
    assert!(
        start.elapsed() < Duration::from_secs(50),
        "a timer left running held the build"
    );
    let html = read(&root, "dist/index.html");
    // Package output on stdout does not corrupt the results.
    assert!(html.contains("<i>noisy</i>"), "{html}");
    assert!(html.contains("<u>timer</u>"), "{html}");
    // The island that threw is reported with its error.
    assert!(
        out.diagnostics
            .iter()
            .any(|d| d.message.contains("threw on the server (boom-x)")),
        "{:?}",
        out.diagnostics
    );
}
