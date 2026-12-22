//! Go's JS plugin tests (internal/plugin/jsplugin_test.go and
//! jsplugin_pool_test.go) against the Rust host.

use super::*;

fn project(code: &str) -> (tempfile::TempDir, PathBuf, krate_config::PluginConfig) {
    let dir = tempfile::tempdir().unwrap();
    let root = krate_diag::paths::canonicalize(dir.path()).unwrap();
    let plugin = root.join("plugins/test-plugin");
    std::fs::create_dir_all(&plugin).unwrap();
    std::fs::write(plugin.join("index.js"), code).unwrap();
    let mut options = std::collections::BTreeMap::new();
    options.insert(
        "greeting".to_owned(),
        krate_config::gotype::Any::String("hi".into()),
    );
    let pc = krate_config::PluginConfig {
        name: "test-plugin".into(),
        module: "plugins/test-plugin".into(),
        options: krate_config::gotype::GoMap(Some(options)),
        ..Default::default()
    };
    (dir, root, pc)
}

fn host(root: &Path, pc: &krate_config::PluginConfig) -> PluginHost {
    PluginHost::new(
        std::slice::from_ref(pc),
        HostOptions {
            root: root.to_path_buf(),
            out_dir: root.join("dist"),
            pages_dir: root.join("src/pages"),
            dev: false,
            verbose: false,
            config_json: "{}".into(),
            env: Vec::new(),
        },
        stderr_logger(false),
    )
    .unwrap()
    .expect("a plugin host")
}

fn build_ctx(root: &Path) -> BuildCtx {
    BuildCtx {
        root: root.to_string_lossy().into_owned(),
        out_dir: root.join("dist").to_string_lossy().into_owned(),
        pages: vec!["index.tsx".into()],
        generated_pages: Vec::new(),
        dev_mode: false,
    }
}

fn file<'a>(files: &'a [(String, Vec<u8>)], name: &str) -> Option<&'a str> {
    files
        .iter()
        .find(|(p, _)| p == name)
        .map(|(_, b)| std::str::from_utf8(b).unwrap())
}

#[test]
fn before_build_writes_a_file() {
    let (_d, root, pc) = project(
        r#"export default { name: "test-plugin", order: 10, hooks: {
  BeforeBuild(ctx, options, krate) {
    return { files: [{ path: "note.txt", content: options.greeting + " from " + krate.root }] };
  } } };"#,
    );
    let h = host(&root, &pc);
    h.before_build(&mut build_ctx(&root)).unwrap();
    let files = h.take_files();
    assert_eq!(
        file(&files, "note.txt"),
        Some(format!("hi from {}", root.display()).as_str())
    );
}

#[test]
fn route_title_is_escaped() {
    let (_d, root, pc) = project(
        r#"export default { hooks: { GenerateRoutes() {
  return { routes: [{ path: "generated/hello", title: "Q&A </title><script>x()</script>", content: "<h1>hi</h1>" }] };
} } };"#,
    );
    let h = host(&root, &pc);
    h.generate_routes(&mut build_ctx(&root)).unwrap();
    let files = h.take_files();
    let html = file(&files, "generated/hello/index.html").unwrap();
    assert!(
        html.contains("<title>Q&amp;A &lt;/title&gt;&lt;script&gt;x()&lt;/script&gt;</title>"),
        "{html}"
    );
    assert!(!html.contains("<script>x()"));
}

#[test]
fn path_traversal_is_refused() {
    let (_d, root, pc) = project(
        r#"export default { hooks: { BeforeBuild() { return { files: [{ path: "../evil.txt", content: "escape" }] }; } } };"#,
    );
    let h = host(&root, &pc);
    let err = h.before_build(&mut build_ctx(&root)).unwrap_err();
    assert!(
        err.contains("plugin attempted path traversal: ../evil.txt"),
        "{err}"
    );
    assert!(h.take_files().is_empty());
}

#[test]
fn read_file_traversal_is_refused() {
    let (_d, root, pc) = project(
        r#"export default { hooks: { BeforeBuild(ctx, options, krate) {
  krate.emitFile("leak.txt", krate.readFile("../secret.txt")); return {};
} } };"#,
    );
    let h = host(&root, &pc);
    let err = h.before_build(&mut build_ctx(&root)).unwrap_err();
    assert!(
        err.contains(r#"path "../secret.txt" escapes the project root"#),
        "{err}"
    );
    assert!(h.take_files().is_empty());
}

#[test]
fn capability_errors_are_catchable() {
    let (_d, root, pc) = project(
        r#"export default { hooks: { async BeforeBuild(ctx, options, krate) {
  const failures = [
    () => krate.resolveFile(""),
    () => krate.readFile("./missing.txt"),
    () => krate.writeFileToRoot("../outside.txt", "denied"),
  ];
  const messages = [];
  for (const failure of failures) {
    try { failure(); }
    catch (err) { if (!(err instanceof TypeError)) throw err; messages.push(err.message); }
  }
  await Promise.resolve();
  const text = '{"__krateFailure":"ordinary file contents"}';
  krate.writeFileToRoot("source.txt", text);
  const source = krate.readFile(krate.resolveFile("./source.txt"));
  if (source !== text) throw new Error("valid file data was lost");
  krate.emitFile("messages.txt", messages.join("\n"));
} } };"#,
    );
    let h = host(&root, &pc);
    h.before_build(&mut build_ctx(&root)).unwrap();
    let files = h.take_files();
    assert_eq!(
        file(&files, "messages.txt"),
        Some(
            "empty path\nfile not found: ./missing.txt\npath \"../outside.txt\" escapes the project root"
        )
    );
}

#[test]
fn capability_state_does_not_leak_between_calls() {
    let (_d, root, pc) = project(
        r#"export default { name: "leak-plugin", hooks: {
  BeforeBuild(ctx, options, krate) { krate.injectHead('<meta name="first" content="1">'); return {}; },
  AfterBuild(ctx, options, krate) {
    const r = krate.injectHead('<meta name="second" content="2">');
    return { files: [{ path: "second.html", content: r.headHTML }] };
  } } };"#,
    );
    let h = host(&root, &pc);
    h.before_build(&mut build_ctx(&root)).unwrap();
    h.after_build(&mut BuildResultCtx {
        root: root.to_string_lossy().into_owned(),
        out_dir: String::new(),
        pages: Vec::new(),
        css: String::new(),
        dev_mode: false,
    })
    .unwrap();
    let files = h.take_files();
    assert_eq!(
        file(&files, "second.html"),
        Some(r#"<meta name="second" content="2">"#)
    );
}

#[test]
fn page_hooks_edit_html_head_and_css_in_plugin_order() {
    let (_d, root, pc) = project(
        r#"export const hooks = {
  AfterRender(ctx, options, krate) {
    krate.injectHead('<meta name="generator" content="x">');
    krate.injectCSS('.b{}');
    return { html: "<div>" + options.greeting + "</div>" + ctx.html, metaTags: ['name="m" content="1"'] };
  },
  AfterPage(ctx) { return Promise.resolve({ html: ctx.html + "!" , scripts: ["/s.js"] }); },
  AfterMarkdownParse(ctx) { return { html: ctx.html + "<i>" + ctx.route + "</i>" }; },
};
export default function demo(options) { return { name: "demo", module: "", options }; }"#,
    );
    let h = host(&root, &pc);
    assert!(h.has_page_hooks());
    let mut r = RenderCtx {
        page: "/p/a.tsx".into(),
        html: "<p>a</p>".into(),
        head_html: "<title>A</title>".into(),
        has_js: false,
        raw_css: ".a{}".into(),
    };
    h.after_render(&mut r).unwrap();
    assert_eq!(r.html, "<div>hi</div><p>a</p>");
    assert_eq!(
        r.head_html,
        "<title>A</title><meta name=\"generator\" content=\"x\">\n<meta name=\"m\" content=\"1\">"
    );
    assert_eq!(r.raw_css, ".a{}\n.b{}");
    let mut p = PageCtx {
        page: "/p/a.tsx".into(),
        out_name: "a".into(),
        html: "<main></main>".into(),
        head_html: String::new(),
        has_js: true,
        is_error_page: false,
    };
    h.after_page(&mut p).unwrap();
    assert_eq!(p.html, "<main></main>!");
    assert_eq!(p.head_html, "\n<script src=\"/s.js\"></script>");
    let mut m = MarkdownCtx {
        page: "/p/a.md".into(),
        html: "<h1>x</h1>".into(),
        title: String::new(),
        route: "a".into(),
    };
    h.after_markdown(&mut m).unwrap();
    assert_eq!(m.html, "<h1>x</h1><i>a</i>");
    // Not a markdown.plugins module: the docs transform skips it.
    h.markdown_transforms(&mut m).unwrap();
    assert_eq!(m.html, "<h1>x</h1><i>a</i>");
}

#[test]
fn generated_pages_join_the_build_context() {
    let (_d, root, pc) = project(
        r#"export default { BeforeBuild(ctx) {
  return { generatedPages: [{ path: ctx.root + "/gen/x.tsx", route: "x", rootLayout: true }] };
} };"#,
    );
    let h = host(&root, &pc);
    let mut ctx = build_ctx(&root);
    h.before_build(&mut ctx).unwrap();
    assert_eq!(ctx.generated_pages.len(), 1);
    assert!(ctx.generated_pages[0].root_layout);
    assert_eq!(ctx.generated_pages[0].route, "x");
}

#[test]
fn a_hook_error_names_the_plugin() {
    let (_d, root, pc) =
        project(r#"export default { hooks: { BeforeBuild() { throw new Error("boom"); } } };"#);
    let h = host(&root, &pc);
    let err = h.before_build(&mut build_ctx(&root)).unwrap_err();
    assert_eq!(err, "community plugin \"test-plugin\": boom");
}

#[test]
fn ts_plugins_import_packages() {
    let (_d, root, mut pc) = project("");
    std::fs::write(
        root.join("plugins/test-plugin/helper.ts"),
        "export const shout = (s: string): string => s.toUpperCase();",
    )
    .unwrap();
    std::fs::write(
        root.join("plugins/test-plugin/index.ts"),
        r#"import { shout } from "./helper";
import * as path from "node:path";
export default { hooks: { BeforeBuild(ctx: { root: string }, o: { greeting: string }, krate: any) {
  krate.emitFile("t.txt", shout(o.greeting) + path.basename("/a/b.txt"));
} } };"#,
    )
    .unwrap();
    std::fs::remove_file(root.join("plugins/test-plugin/index.js")).unwrap();
    pc.module = root
        .join("plugins/test-plugin")
        .to_string_lossy()
        .into_owned();
    let h = host(&root, &pc);
    h.before_build(&mut build_ctx(&root)).unwrap();
    assert_eq!(file(&h.take_files(), "t.txt"), Some("HIb.txt"));
}
