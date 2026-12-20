use krate_frontend::graph::module_info;
use krate_frontend::parse::{ParseOptions, parse};
use krate_frontend::resolve::{Resolver, read_pkg_json};
use oxc_allocator::Allocator;

#[test]
fn w5c_module_info_cache_returns_identical_results_and_tracks_edits() {
    let path = "/virtual/w5c_component.tsx";
    let src1 = r#"
import { Button } from './button';
import type { Props } from './types';
export const dynamic = 'force-static';
export default function Page(p: Props) { return <Button />; }
"#;
    let alloc1 = Allocator::default();
    let parsed1 = parse(&alloc1, path, src1, &ParseOptions::default());
    let first = module_info(parsed1.program, src1, path);
    let second = module_info(parsed1.program, src1, path);
    assert_eq!(first, second);
    assert_eq!(first.specifiers, vec!["./button"]);
    assert!(!first.directives.use_server_file);
    assert!(!first.directives.inline_use_server);

    // Same path, edited source: cache key includes content hash + length.
    let src2 = r#"
"use server";
import { db } from './db';
export async function save() { return db; }
"#;
    let alloc2 = Allocator::default();
    let parsed2 = parse(&alloc2, path, src2, &ParseOptions::default());
    let edited = module_info(parsed2.program, src2, path);
    assert_ne!(edited, first);
    assert!(edited.directives.use_server_file);
    assert!(edited.directives.has_use_server_directive);
    assert_eq!(edited.specifiers, vec!["./db"]);
}

#[test]
fn w5c_module_info_handles_inline_use_server_and_renderer_directives() {
    let path = "/virtual/w5c_directives.tsx";
    let src = r#"
export function action() {
    "use server";
    return 1;
}
export function CustomRenderer() {
    "use renderer";
    return null;
}
"#;
    let alloc = Allocator::default();
    let parsed = parse(&alloc, path, src, &ParseOptions::default());
    let info = module_info(parsed.program, src, path);
    assert!(info.directives.inline_use_server);
    assert!(info.directives.has_use_server_directive);
    assert_eq!(info.directives.renderers, vec!["CustomRenderer"]);
}

#[test]
fn w5c_rename_shadowed_barrel_fast_path_and_jsx_pair() {
    // Barrel file: single module scope, no closures.
    let barrel = "export { Alpha } from './a';\nexport { Beta } from './b';\n";
    let alloc = Allocator::default();
    let parsed = parse(&alloc, "index.ts", barrel, &ParseOptions::default());
    assert!(!parsed.has_errors());
    assert_eq!(parsed.rename.as_ref().map(|r| r.sites), Some(0));

    // Shadowed JSX component name renames both opening and closing tags.
    let jsx = r#"
const Box = () => <div />;
export function App() {
    const Box = () => <span />;
    return <Box>hi</Box>;
}
"#;
    let alloc2 = Allocator::default();
    let parsed2 = parse(&alloc2, "app.tsx", jsx, &ParseOptions::default());
    assert!(!parsed2.has_errors());
    let report = parsed2.rename.as_ref().expect("ts rename report");
    // Decl + opening tag + closing tag = 3 sites renamed to Box2.
    assert_eq!(report.sites, 3);
}

#[test]
fn w5c_read_pkg_json_cache_invalidates_on_edit() {
    let dir = tempfile::tempdir().expect("tempdir");
    let pkg_path = dir.path().join("package.json");
    std::fs::write(&pkg_path, r#"{"name":"w5c-alpha","main":"index.js"}"#).unwrap();

    let p1 = read_pkg_json(&dir.path().to_string_lossy());
    assert_eq!(p1.name, "w5c-alpha");

    // Change size and content so (mtime, len) stamp changes reliably.
    std::fs::write(
        &pkg_path,
        r#"{"name":"w5c-beta-updated","main":"dist/index.mjs"}"#,
    )
    .unwrap();
    let p2 = read_pkg_json(&dir.path().to_string_lossy());
    assert_eq!(p2.name, "w5c-beta-updated");
    assert_eq!(p2.main, "dist/index.mjs");
}

#[test]
fn w5c_resolver_memo_shares_directory_entries() {
    let dir = tempfile::tempdir().expect("tempdir");
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    let helper = src.join("helper.ts");
    let a = src.join("a.ts");
    let b = src.join("b.ts");
    std::fs::write(&helper, "export const x = 1;").unwrap();
    std::fs::write(&a, "import { x } from './helper';").unwrap();
    std::fs::write(&b, "import { x } from './helper';").unwrap();

    let r = Resolver::new();
    let r1 = r.resolve(&a.to_string_lossy(), "./helper");
    let r2 = r.resolve(&b.to_string_lossy(), "./helper");
    assert_eq!(r1, helper.to_string_lossy());
    assert_eq!(r1, r2);
}
