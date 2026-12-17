//! The static build on a small project: routes and dynamic params, status
//! pages, the document head, public files, site files, publication, and
//! output that is the same for every thread count.

use std::path::{Path, PathBuf};

use krate_build::{BuildOptions, Builder};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn runtime_built() -> bool {
    repo()
        .join("packages/runtime/dist/krate-features.json")
        .is_file()
}

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn read(root: &Path, rel: &str) -> String {
    std::fs::read_to_string(root.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

/// A project with a layout, a counter, a dynamic route with listed params
/// and a fallback template, a 404 page and a public file.
fn project(name: &str) -> PathBuf {
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("krate-build-pipeline")
        .join(name);
    let _ = std::fs::remove_dir_all(&root);
    write(
        &root,
        "src/pages/_layout.tsx",
        "export default function Layout({ children }) { return <div class=\"layout\"><Head><title>Layout</title></Head><main>{children}</main></div>; }\n",
    );
    write(
        &root,
        "src/pages/index.tsx",
        r#"import { createSignal } from '@krate/runtime';
export default function Home() {
  const [n, setN] = createSignal(1);
  return (
    <>
      <Head><title>Home</title><meta name="description" content="The home page" /></Head>
      <button onClick={() => setN(n() + 1)}>{n()}</button>
    </>
  );
}
"#,
    );
    write(
        &root,
        "src/pages/posts/[slug].tsx",
        r#"const posts = [{ slug: 'first', title: 'First post' }, { slug: 'second', title: 'Second post' }];
export function generateStaticParams() {
  return posts.map((p) => ({ slug: p.slug }));
}
export const dynamicParams = true;
export default function Post(props: { params: { slug: string } }) {
  const post = posts.find((p) => p.slug === props.params.slug);
  return (
    <article>
      <Head><title>{post ? post.title : 'Post ' + props.params.slug}</title></Head>
      <h1>{post ? post.title : props.params.slug}</h1>
    </article>
  );
}
"#,
    );
    write(
        &root,
        "src/pages/404.tsx",
        "export default function NotFound() { return <p>Not found</p>; }\n",
    );
    write(
        &root,
        "src/pages/loading.tsx",
        "export default function L() { return <p>...</p>; }\n",
    );
    write(&root, "public/robots-extra.txt", "hello\n");
    root
}

fn config(root: &Path) -> krate_config::Config {
    let mut cfg = krate_config::Config::default_for(root);
    cfg.seo.base_url = "https://example.com".into();
    cfg.seo.site_name = "Example".into();
    cfg.seo.title_template = "%s | Example".into();
    cfg.minify = true;
    cfg
}

fn builder(root: &Path) -> Builder {
    Builder::for_project(root, config(root))
}

/// The build finds the workspace runtime through the project's
/// node_modules, as in a real project.
fn link_runtime(root: &Path) {
    let dst = root.join("node_modules/@krate/runtime");
    std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
    #[cfg(unix)]
    let _ = std::os::unix::fs::symlink(repo().join("packages/runtime"), &dst);
}

/// Every file of a tree with its bytes, sorted.
fn snapshot(dir: &Path) -> Vec<(String, Vec<u8>)> {
    fn walk(base: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(base, &p, out);
            } else {
                let rel = p
                    .strip_prefix(base)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                out.push((rel, std::fs::read(&p).unwrap()));
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

#[test]
fn builds_routes_documents_and_site_files() {
    if !runtime_built() {
        eprintln!("skipped: the runtime is not built");
        return;
    }
    let root = project("site");
    link_runtime(&root);
    let report = builder(&root)
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    let files: Vec<&str> = report.routes.iter().map(|r| r.html_file.as_str()).collect();
    assert_eq!(
        files,
        [
            "404.html",
            "index.html",
            "posts/[slug]/index.html",
            "posts/first/index.html",
            "posts/second/index.html"
        ]
    );
    let home = read(&root, "dist/index.html");
    assert!(home.contains("<title>Home | Example</title>"), "{home}");
    assert!(!home.contains("<title>Layout"), "{home}");
    assert!(home.contains("<link rel=\"canonical\" href=\"https://example.com/\">"));
    assert!(home.contains("<button>1</button>"), "{home}");
    let first = read(&root, "dist/posts/first/index.html");
    assert!(first.contains("<h1>First post</h1>"), "{first}");
    assert!(
        first.contains("<title>First post | Example</title>"),
        "{first}"
    );
    let template = read(&root, "dist/posts/[slug]/index.html");
    assert!(
        template.contains("<h1>__KRATE_PARAM_slug__</h1>"),
        "{template}"
    );
    let not_found = read(&root, "dist/404.html");
    assert!(not_found.contains("<p>Not found</p>"));
    assert!(!not_found.contains("rel=\"canonical\""), "{not_found}");
    assert!(!root.join("dist/loading").exists());
    assert_eq!(read(&root, "dist/robots-extra.txt"), "hello\n");
    let sitemap = read(&root, "dist/sitemap.xml");
    assert!(sitemap.contains("<loc>https://example.com/posts/first/</loc>"));
    assert!(
        !sitemap.contains("[slug]") && !sitemap.contains("404"),
        "{sitemap}"
    );
    let types = read(&root, ".krate/types/routes.d.ts");
    assert!(types.contains("  | `/posts/${string}`\n"), "{types}");
    assert!(read(&root, "src/krate-env.d.ts").contains("../.krate/types/routes.js"));
    assert!(root.join("dist/index.html.br").is_file());
    let manifest: serde_json::Value =
        serde_json::from_str(&read(&root, "dist/.krate/manifest.json")).unwrap();
    assert_eq!(manifest["templates"][0]["path"], "/posts/[slug]/");
    assert_eq!(manifest["statusPages"][0]["status"], 404);
}

#[test]
fn output_is_the_same_on_every_thread_count() {
    if !runtime_built() {
        eprintln!("skipped: the runtime is not built");
        return;
    }
    let mut snaps = Vec::new();
    for threads in [1, 2, 8] {
        let root = project(&format!("threads-{threads}"));
        link_runtime(&root);
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap();
        pool.install(|| builder(&root).build(&BuildOptions::default()))
            .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
        snaps.push(snapshot(&root.join("dist")));
    }
    assert!(!snaps[0].is_empty());
    for s in &snaps[1..] {
        let a: Vec<&String> = snaps[0].iter().map(|(n, _)| n).collect();
        let b: Vec<&String> = s.iter().map(|(n, _)| n).collect();
        assert_eq!(a, b);
        assert!(snaps[0] == *s, "file contents differ between thread counts");
    }
}

#[test]
fn a_failed_build_keeps_the_previous_output() {
    if !runtime_built() {
        eprintln!("skipped: the runtime is not built");
        return;
    }
    let root = project("failure");
    link_runtime(&root);
    builder(&root)
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    let before = snapshot(&root.join("dist"));
    write(
        &root,
        "src/pages/broken.tsx",
        "import x from './nope';\nexport default function B() { return <p>{x}</p>; }\n",
    );
    let err = builder(&root)
        .build(&BuildOptions::default())
        .expect_err("must fail");
    assert!(
        err.diagnostics.iter().any(|d| d.message.contains("nope")),
        "{:#?}",
        err.diagnostics
    );
    assert!(
        snapshot(&root.join("dist")) == before,
        "the previous output changed"
    );
}
