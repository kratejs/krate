//! The static build on a small project: routes and dynamic params, status
//! pages, the document head, public files, site files, publication, and
//! output that is the same for every thread count.

use std::path::{Path, PathBuf};

use krate_build::{BuildOptions, Builder};

mod fonts;
mod warm;

fn repo() -> PathBuf {
    krate_diag::paths::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

fn runtime_built() -> bool {
    repo()
        .join("packages/runtime/dist/krate-features.json")
        .is_file()
}

/// Missing prerequisites skip a test, except under `KRATE_REQUIRE_E2E=1`
/// (CI), where they fail it.
fn require_e2e() {
    if std::env::var("KRATE_REQUIRE_E2E").is_ok_and(|v| v == "1") {
        panic!("KRATE_REQUIRE_E2E=1: the runtime is not built (pnpm build)");
    }
    eprintln!("skipped: the runtime is not built");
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
        "export default function NotFound() { return <><p>Not found</p><Link href=\"/\">Home</Link></>; }\n",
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
    let _ = krate_diag::paths::link_dir(repo().join("packages/runtime"), &dst);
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
        require_e2e();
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
    // The 404 page answers URLs no route matches: the link home is not the
    // current page there.
    assert!(not_found.contains("data-krate-link"), "{not_found}");
    assert!(!not_found.contains("aria-current"), "{not_found}");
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
    let entry = |path: &str| {
        let pages = manifest["pages"].as_array().unwrap();
        pages.iter().find(|p| p["path"] == path).unwrap().clone()
    };
    assert_eq!(entry("/posts/first/")["pattern"], "/posts/[slug]");
    assert!(entry("/").get("pattern").is_none());
    assert_eq!(manifest["statusPages"][0]["status"], 404);
    assert_eq!(manifest["statusPages"][0]["dir"], "/");
}

#[test]
fn output_is_the_same_on_every_thread_count() {
    if !runtime_built() {
        require_e2e();
        return;
    }
    let mut snaps = Vec::new();
    // The page pool and the bundler's pool, varied independently.
    for (threads, bundler) in [(1, 1), (2, 8), (8, 1), (8, 8), (1, 4)] {
        // At one path: server bundles name their sources by it.
        let root = project("threads");
        link_runtime(&root);
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap();
        pool.install(|| {
            builder(&root).build(&BuildOptions {
                bundler_threads: Some(bundler),
                ..Default::default()
            })
        })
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
        require_e2e();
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

#[test]
fn images_and_icons_in_pages() {
    if !runtime_built() {
        require_e2e();
        return;
    }
    let root = project("builtins");
    link_runtime(&root);
    let mut img = image::RgbaImage::new(600, 300);
    for (x, y, p) in img.enumerate_pixels_mut() {
        *p = image::Rgba([(x % 256) as u8, (y % 256) as u8, 128, 255]);
    }
    img.save(root.join("public/photo.png")).unwrap();
    write(
        &root,
        ".krate/cache/icons/lucide/home.svg",
        "<svg viewBox=\"0 0 24 24\"><path d=\"M3 9l9-7 9 7\"/></svg>",
    );
    write(
        &root,
        "src/pages/media.tsx",
        r#"export default function Media() {
  return (
    <div>
      <Image src="/photo.png" width={200} alt="A photo" class="hero" />
      <Icon name="lucide:home" size={20} class="icon" strokeWidth={1.5} />
    </div>
  );
}
"#,
    );
    builder(&root)
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    let html = read(&root, "dist/media/index.html");
    let start = html.find("<picture").expect("picture");
    let picture = &html[start..start + html[start..].find("</picture>").unwrap()];
    assert!(
        picture.contains("width=\"200\" height=\"100\""),
        "{picture}"
    );
    assert!(picture.contains("alt=\"A photo\""), "{picture}");
    assert!(
        picture.contains("background-image:url(data:image/"),
        "{picture}"
    );
    assert!(
        picture.contains("sizes=\"(max-width: 200px) 100vw, 200px\""),
        "{picture}"
    );
    let srcset = picture
        .split("srcset=\"")
        .last()
        .and_then(|s| s.split('"').next())
        .unwrap();
    let urls: Vec<&str> = srcset.split(", ").collect();
    assert_eq!(urls.len(), 2, "{srcset}");
    for (u, w) in urls.iter().zip([200u32, 400]) {
        let (path, descriptor) = u.split_once(' ').unwrap();
        assert_eq!(descriptor, format!("{w}w"));
        assert!(
            path.starts_with("/_krate/images/") && path.ends_with(&format!("_{w}.png")),
            "{path}"
        );
        let bytes = std::fs::read(root.join("dist").join(path.trim_start_matches('/'))).unwrap();
        let decoded = image::load_from_memory(&bytes).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (w, w / 2));
    }
    let svg = &html[html.find("<svg").expect("svg")..];
    let svg = &svg[..svg.find("</svg>").unwrap() + 6];
    let open = &svg[..svg.find('>').unwrap()];
    for attr in [
        "xmlns=\"http://www.w3.org/2000/svg\"",
        "viewBox=\"0 0 24 24\"",
        "width=\"20\"",
        "height=\"20\"",
        "fill=\"none\"",
        "stroke=\"currentColor\"",
        "stroke-width=\"1.5\"",
        "class=\"icon\"",
    ] {
        assert!(open.contains(attr), "{attr} missing: {svg}");
    }
    assert_eq!(open.matches('=').count(), 8, "{svg}");
    assert!(svg.ends_with("><path d=\"M3 9l9-7 9 7\" /></svg>"), "{svg}");
}

/// An output path that is, or holds, the project is refused before
/// anything is written, and the sources survive.
#[test]
fn never_publishes_over_the_project() {
    if !runtime_built() {
        require_e2e();
        return;
    }
    let root = project("over-project");
    link_runtime(&root);
    let name = root.file_name().unwrap().to_string_lossy().into_owned();
    for out in [
        "src".to_owned(),
        ".".to_owned(),
        format!("../{name}"),
        "..".to_owned(),
        "src/pages/out".to_owned(),
        "public".to_owned(),
        root.display().to_string(),
    ] {
        let mut cfg = config(&root);
        cfg.out_dir = out.clone();
        let err = Builder::for_project(&root, cfg)
            .build(&BuildOptions::default())
            .expect_err(&out);
        assert!(
            err.diagnostics
                .iter()
                .any(|d| d.message.contains("publishing would delete it")),
            "{out}: {:#?}",
            err.diagnostics
        );
        assert!(root.join("src/pages/index.tsx").is_file(), "{out}");
        assert!(root.join("public/robots-extra.txt").is_file(), "{out}");
    }
}

/// A rebuild keeps the files of the output no build wrote (a gh-pages
/// checkout, a CNAME) and refuses a directory a build did not write.
#[test]
fn keeps_user_files_in_the_output() {
    if !runtime_built() {
        require_e2e();
        return;
    }
    let root = project("user-files");
    link_runtime(&root);
    write(&root, "dist/notes.txt", "mine\n");
    let err = builder(&root)
        .build(&BuildOptions::default())
        .expect_err("an unmarked dist is not replaced");
    assert!(
        err.diagnostics
            .iter()
            .any(|d| d.message.contains("not written by a Krate build")),
        "{:#?}",
        err.diagnostics
    );
    assert_eq!(read(&root, "dist/notes.txt"), "mine\n");
    std::fs::remove_file(root.join("dist/notes.txt")).unwrap();
    builder(&root)
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    write(&root, "dist/.git/HEAD", "ref: refs/heads/gh-pages\n");
    write(&root, "dist/CNAME", "example.com\n");
    builder(&root)
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    assert_eq!(read(&root, "dist/.git/HEAD"), "ref: refs/heads/gh-pages\n");
    assert_eq!(read(&root, "dist/CNAME"), "example.com\n");
    assert!(root.join("dist/index.html").is_file());
}

/// A static route wins over a dynamic route's listed param of the same
/// URL (as in Next.js); two equally specific pages for one URL are an
/// error.
#[test]
fn static_routes_win_and_equal_routes_conflict() {
    if !runtime_built() {
        require_e2e();
        return;
    }
    let root = project("precedence");
    link_runtime(&root);
    write(
        &root,
        "src/pages/about.tsx",
        "export default function About() { return <p>static about</p>; }\n",
    );
    write(
        &root,
        "src/pages/[slug].tsx",
        r#"export function generateStaticParams() { return [{ slug: 'about' }, { slug: 'other' }]; }
export const dynamicParams = false;
export default function Slug(props: { params: { slug: string } }) { return <p>dynamic {props.params.slug}</p>; }
"#,
    );
    let report = builder(&root)
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    assert!(report.succeeded());
    assert!(read(&root, "dist/about/index.html").contains("<p>static about</p>"));
    assert!(read(&root, "dist/other/index.html").contains("<p>dynamic other</p>"));
    assert!(
        report
            .diagnostics
            .iter()
            .any(|d| d.is_warning() && d.message.contains("the more specific page is built")),
        "{:#?}",
        report.diagnostics
    );

    // Two dynamic routes listing the same URL: neither is more specific.
    write(
        &root,
        "src/pages/(group)/[name].tsx",
        r#"export function generateStaticParams() { return [{ name: 'other' }]; }
export const dynamicParams = false;
export default function Name() { return <p>name</p>; }
"#,
    );
    let before = snapshot(&root.join("dist"));
    let err = builder(&root)
        .build(&BuildOptions::default())
        .expect_err("a conflict fails the build");
    assert!(
        err.diagnostics
            .iter()
            .any(|d| d.message.contains("none of them is more specific")),
        "{:#?}",
        err.diagnostics
    );
    assert!(snapshot(&root.join("dist")) == before);
}

/// Every error-severity diagnostic fails the build and keeps the previous
/// output; `--keep-going` publishes what built and still reports failure.
#[test]
fn errors_fail_the_build() {
    if !runtime_built() {
        require_e2e();
        return;
    }
    let root = project("errors");
    link_runtime(&root);
    builder(&root)
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    let before = snapshot(&root.join("dist"));
    write(
        &root,
        "src/pages/tags/[tag].tsx",
        r#"export function generateStaticParams() { throw new Error('no tags today'); }
export const dynamicParams = false;
export default function Tag(props: { params: { tag: string } }) { return <p>{props.params.tag}</p>; }
"#,
    );
    let err = builder(&root)
        .build(&BuildOptions::default())
        .expect_err("a failing generateStaticParams fails the build");
    assert!(
        err.diagnostics.iter().any(|d| !d.is_warning()),
        "{:#?}",
        err.diagnostics
    );
    assert!(snapshot(&root.join("dist")) == before);
    let report = builder(&root)
        .build(&BuildOptions {
            keep_going: true,
            ..Default::default()
        })
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    assert!(!report.succeeded());
    assert!(report.errors > 0);
    assert!(root.join("dist/index.html").is_file());
    std::fs::remove_dir_all(root.join("src/pages/tags")).unwrap();

    // The sitemap plugin without a base URL.
    let mut cfg = config(&root);
    cfg.seo.base_url.clear();
    cfg.plugins.push(krate_config::PluginConfig {
        name: "sitemap".into(),
        ..Default::default()
    });
    let err = Builder::for_project(&root, cfg)
        .build(&BuildOptions::default())
        .expect_err("a sitemap without a base URL fails the build");
    assert!(
        err.diagnostics
            .iter()
            .any(|d| d.message.contains("baseUrl")),
        "{:#?}",
        err.diagnostics
    );
}

/// The page's head tags win over its layouts', and an inner layout's over
/// an outer one's, whether a layout puts `<Head>` before or after
/// `{children}`.
#[test]
fn page_head_wins_wherever_layouts_put_theirs() {
    if !runtime_built() {
        require_e2e();
        return;
    }
    let root = project("head-order");
    link_runtime(&root);
    write(
        &root,
        "src/pages/_layout.tsx",
        r#"export default function Layout({ children }) {
  return <div><main>{children}</main><Head><title>Outer</title><meta name="description" content="outer" /><meta name="author" content="outer" /><meta name="keywords" content="outer" /></Head></div>;
}
"#,
    );
    write(
        &root,
        "src/pages/blog/_layout.tsx",
        r#"export default function BlogLayout({ children }) {
  return <section><Head><title>Blog</title><meta name="author" content="blog" /></Head>{children}<footer><title>Late</title></footer></section>;
}
"#,
    );
    write(
        &root,
        "src/pages/blog/post.tsx",
        r#"export default function Post() {
  return <article><h1>Post</h1><Head><title>Draft</title></Head><Head><title>Post</title><meta name="description" content="post" /></Head></article>;
}
"#,
    );
    write(
        &root,
        "src/pages/blog/plain.tsx",
        "export default function Plain() { return <p>plain</p>; }\n",
    );
    builder(&root)
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    let head = |rel: &str| {
        let html = read(&root, rel);
        html[..html.find("</head>").unwrap()].to_owned()
    };
    let home = head("dist/index.html");
    assert!(home.contains("<title>Home | Example</title>"), "{home}");
    assert!(home.contains("content=\"The home page\""), "{home}");
    assert!(
        !home.contains("content=\"outer\"><meta name=\"author")
            && home.matches("name=\"description\"").count() == 1,
        "{home}"
    );
    let post = head("dist/blog/post/index.html");
    assert!(post.contains("<title>Post | Example</title>"), "{post}");
    assert_eq!(post.matches("<title").count(), 1, "{post}");
    assert!(
        post.contains("name=\"description\" content=\"post\""),
        "{post}"
    );
    assert!(post.contains("name=\"author\" content=\"blog\""), "{post}");
    assert!(
        post.contains("name=\"keywords\" content=\"outer\""),
        "{post}"
    );
    assert_eq!(post.matches("name=\"author\"").count(), 1, "{post}");
    let plain = head("dist/blog/plain/index.html");
    // The inner layout's last title is its own.
    assert!(plain.contains("<title"), "{plain}");
    assert!(!plain.contains(">Outer"), "{plain}");
    assert!(
        plain.contains("name=\"description\" content=\"outer\""),
        "{plain}"
    );
}

/// Root-relative URLs in the output (HTML attributes, srcset, stylesheet
/// `url()`, script imports): (file, URL).
fn root_relative_urls(dist: &Path) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (file, bytes) in snapshot(dist) {
        let Ok(text) = String::from_utf8(bytes) else {
            continue;
        };
        let mut push = |u: &str| {
            let u = u.trim();
            if u.starts_with('/') && !u.starts_with("//") {
                out.push((file.clone(), u.to_owned()));
            }
        };
        if file.ends_with(".html") {
            for attr in ["src=\"", "href=\"", "data-krate-page=\"", "srcset=\""] {
                for part in text.split(attr).skip(1) {
                    let v = &part[..part.find('"').unwrap_or(0)];
                    if attr == "srcset=\"" {
                        for c in v.split(',') {
                            push(c.split_whitespace().next().unwrap_or(""));
                        }
                    } else {
                        push(v);
                    }
                }
            }
        }
        if file.ends_with(".css") || file.ends_with(".html") {
            for part in text.split("url(").skip(1) {
                let v = part.trim_start_matches(['"', '\'']);
                push(&v[..v.find([')', '"', '\'']).unwrap_or(0)]);
            }
        }
        if file.ends_with(".js") {
            for q in ['"', '\''] {
                for part in text.split(&format!("{q}/")).skip(1) {
                    let v = &part[..part.find(q).unwrap_or(0)];
                    if v.starts_with("assets/")
                        || v.starts_with("_krate/")
                        || v.starts_with("base/")
                    {
                        push(&format!("/{v}"));
                    }
                }
            }
        }
    }
    out
}

/// Built under a base path, every URL the build generates (stylesheets,
/// preloads, entries, island and asset imports, image variants, public
/// files named by CSS or the head) carries it, and each resolves in the
/// output served under that prefix.
#[test]
fn base_path_prefixes_every_generated_url() {
    if !runtime_built() {
        require_e2e();
        return;
    }
    let root = project("base-path");
    link_runtime(&root);
    let mut img = image::RgbaImage::new(320, 160);
    for (x, _, p) in img.enumerate_pixels_mut() {
        *p = image::Rgba([(x % 256) as u8, 40, 90, 255]);
    }
    img.save(root.join("public/photo.png")).unwrap();
    write(
        &root,
        "public/favicon.svg",
        "<svg xmlns=\"http://www.w3.org/2000/svg\"/>",
    );
    write(
        &root,
        "src/logo.svg",
        "<svg xmlns=\"http://www.w3.org/2000/svg\"><rect/></svg>",
    );
    write(
        &root,
        "src/pages/styled.css",
        ".hero { background: url(/photo.png) } .ext { background: url(/elsewhere.png) }\n",
    );
    write(
        &root,
        "src/pages/media.tsx",
        r#"import './styled.css';
import logo from '../logo.svg';
import { createSignal } from '@krate/runtime';
export default function Media() {
  const [n, setN] = createSignal(0);
  return (
    <div class="hero">
      <Head><link rel="icon" href="/favicon.svg" /></Head>
      <Image src="/photo.png" width={160} alt="photo" />
      <img src={logo} alt="logo" />
      <button onClick={() => setN(n() + 1)}>{n()}</button>
    </div>
  );
}
"#,
    );
    let mut cfg = config(&root);
    cfg.base_path = "/base".into();
    Builder::for_project(&root, cfg)
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    let dist = root.join("dist");
    let media = read(&root, "dist/media/index.html");
    assert!(
        media.contains("<script type=\"application/json\" id=\"__krate_cfg__\">{\"basePath\":\"/base\"}</script>"),
        "{media}"
    );
    assert!(media.contains("href=\"/base/favicon.svg\""), "{media}");
    let urls = root_relative_urls(&dist);
    let mut checked = 0;
    for (file, url) in &urls {
        // Left as written: not a file of this site.
        if url == "/elsewhere.png" {
            continue;
        }
        let rest = url
            .strip_prefix("/base")
            .filter(|r| r.starts_with('/'))
            .unwrap_or_else(|| panic!("{file} has {url}, outside the base path"));
        let path = rest.split(['?', '#']).next().unwrap();
        let mut f = dist.join(path.trim_start_matches('/'));
        if path.ends_with('/') {
            f = f.join("index.html");
        }
        assert!(
            f.is_file(),
            "{file} references {url}, which does not resolve"
        );
        checked += 1;
    }
    for kind in [
        "/base/assets/",
        "/base/_krate/images/",
        "/base/photo.png",
        "/base/favicon.svg",
    ] {
        assert!(
            urls.iter().any(|(_, u)| u.starts_with(kind)),
            "no {kind} URL in {urls:#?}"
        );
    }
    assert!(checked > 10, "{urls:#?}");
    let css: String = snapshot(&dist)
        .into_iter()
        .filter(|(f, _)| f.ends_with(".css"))
        .map(|(_, b)| String::from_utf8(b).unwrap())
        .collect();
    assert!(
        css.contains("url(/base/photo.png)") && css.contains("url(/elsewhere.png)"),
        "{css}"
    );
}

/// Builds of one project run one at a time (they share its caches, which a
/// build prunes): a build waits for the project's lock.
#[test]
fn builds_of_one_project_serialize() {
    if !runtime_built() {
        require_e2e();
        return;
    }
    let root = project("project-lock");
    link_runtime(&root);
    let b = builder(&root);
    std::fs::create_dir_all(root.join(".krate")).unwrap();
    let held = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(b.lock_path())
        .unwrap();
    held.lock().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let r = root.clone();
    std::thread::spawn(move || {
        let _ = tx.send(builder(&r).build(&BuildOptions::default()).is_ok());
    });
    assert!(
        rx.recv_timeout(std::time::Duration::from_millis(1500))
            .is_err(),
        "the build ran while another held the project lock"
    );
    held.unlock().unwrap();
    assert!(
        rx.recv_timeout(std::time::Duration::from_secs(600))
            .unwrap()
    );
}

/// `sourcemap: true` is not supported yet: the build says so instead of
/// ignoring it.
#[test]
fn an_unsupported_sourcemap_option_is_reported() {
    if !runtime_built() {
        require_e2e();
        return;
    }
    let root = project("sourcemap");
    link_runtime(&root);
    let mut cfg = config(&root);
    cfg.sourcemap = true;
    let report = Builder::for_project(&root, cfg)
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    assert!(
        report
            .diagnostics
            .iter()
            .any(|d| d.is_warning() && d.message.contains("sourcemap")),
        "{:#?}",
        report.diagnostics
    );
}

/// The pages of a dynamic route share one hydration entry (params come
/// from the URL), so many param sets cost one entry chunk.
#[test]
fn the_pages_of_a_dynamic_route_share_their_entry() {
    if !runtime_built() {
        require_e2e();
        return;
    }
    let root = project("shared-entries");
    link_runtime(&root);
    write(
        &root,
        "src/pages/items/[id].tsx",
        r#"import { createSignal } from '@krate/runtime';
export function generateStaticParams() {
  return Array.from({ length: 60 }, (_, i) => ({ id: 'item-' + i }));
}
export const dynamicParams = false;
export default function Item(props: { params: { id: string } }) {
  const [n, setN] = createSignal(0);
  return <button onClick={() => setN(n() + 1)}>{props.params.id} {n()}</button>;
}
"#,
    );
    builder(&root)
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    let mut entries = std::collections::BTreeSet::new();
    for i in 0..60 {
        let html = read(&root, &format!("dist/items/item-{i}/index.html"));
        assert!(html.contains(&format!(">item-{i} 0</button>")), "{html}");
        let page = html.split("data-krate-page=\"").nth(1).unwrap();
        entries.insert(page[..page.find('"').unwrap()].to_owned());
    }
    assert_eq!(entries.len(), 1, "{entries:?}");
    let scripts = std::fs::read_dir(root.join("dist/assets"))
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".js"))
        .count();
    assert!(scripts < 20, "{scripts} scripts");
}

fn content_project(name: &str) -> (PathBuf, Builder) {
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("krate-build-pipeline")
        .join(name);
    let _ = std::fs::remove_dir_all(&root);
    write(
        &root,
        "krate.config.ts",
        r#"export default {content:{docs:{dir:"src/content/docs",schema:{title:{type:"string",required:true}}}}}"#,
    );
    write(
        &root,
        "src/pages/index.tsx",
        "import { getCollection } from 'krate/content';\nexport default function Home() { return <ul>{getCollection('docs').map(d => <li>{d.data.title}</li>)}</ul>; }\n",
    );
    write(
        &root,
        "src/content/docs/one.md",
        "---\ntitle: One\n---\n\nBody\n",
    );
    link_runtime(&root);
    let opts = krate_config::LoadOptions {
        command: "build".into(),
        mode: "production".into(),
        ..Default::default()
    };
    let cfg = krate_config::load_with(&root.to_string_lossy(), &opts)
        .0
        .expect("config");
    let builder = Builder::for_project(&root, cfg);
    (root, builder)
}

#[test]
fn invalid_collection_clears_only_standalone_managed_output() {
    if !runtime_built() {
        require_e2e();
        return;
    }
    let (root, builder) = content_project("invalid-collection");
    let opts = BuildOptions {
        clear_invalid_content: true,
        ..Default::default()
    };
    let dist = root.join("dist");
    builder.build(&opts).unwrap();
    let before = snapshot(&dist);
    assert!(dist.join("index.html").exists());
    let doc = "src/content/docs/one.md";
    write(&root, doc, "---\nother: invalid\n---\nBody");
    builder.build(&BuildOptions::default()).unwrap_err();
    assert!(snapshot(&dist) == before);
    write(&root, "dist/manual.txt", "keep");
    builder.build(&opts).unwrap_err();
    assert_eq!(read(&root, "dist/manual.txt"), "keep");
    std::fs::remove_file(dist.join("manual.txt")).unwrap();
    let failure = builder.build(&opts).unwrap_err();
    assert!(
        failure
            .diagnostics
            .iter()
            .any(|d| d.message.contains("missing required field"))
    );
    assert!(snapshot(&dist).is_empty());
    assert!(root.join("src/krate-content.d.ts").exists());
    assert!(root.join("src/krate-env.d.ts").exists());
    write(&root, doc, "---\ntitle: Recovered\n---\nBody");
    builder.build(&opts).unwrap();
    assert!(read(&root, "dist/index.html").contains("Recovered"));
}

#[test]
fn the_env_bridge_references_the_content_module_once() {
    if !runtime_built() {
        require_e2e();
        return;
    }
    let (root, builder) = content_project("content-bridge");
    builder
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    let ambient = read(&root, "src/krate-content.d.ts");
    assert!(ambient.contains("  export interface DocsData {\n  title: string;\n  }\n"));
    // A project that includes only the bridge types its content imports.
    let bridge = read(&root, "src/krate-env.d.ts");
    assert!(
        bridge.contains("import type { ContentTypes } from \"../.krate/types/content.js\";"),
        "{bridge}"
    );
    assert!(bridge.contains(r#"/// <reference path="./krate-content.d.ts" />"#));
    assert!(!bridge.contains("declare module"), "{bridge}");
    // A rebuild leaves the bridge as it was.
    let opts = krate_config::LoadOptions {
        command: "build".into(),
        mode: "production".into(),
        ..Default::default()
    };
    let cfg = krate_config::load_with(&root.to_string_lossy(), &opts)
        .0
        .expect("config");
    Builder::for_project(&root, cfg)
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    assert_eq!(read(&root, "src/krate-env.d.ts"), bridge);
}

#[test]
fn image_of_an_imported_file() {
    if !runtime_built() {
        require_e2e();
        return;
    }
    let root = project("imported-image");
    link_runtime(&root);
    let mut img = image::RgbaImage::new(600, 300);
    for (x, y, p) in img.enumerate_pixels_mut() {
        *p = image::Rgba([(x % 256) as u8, (y % 256) as u8, 64, 255]);
    }
    std::fs::create_dir_all(root.join("src/assets")).unwrap();
    img.save(root.join("src/assets/pic.png")).unwrap();
    write(
        &root,
        "src/pages/index.tsx",
        "import pic from '../assets/pic.png';\nexport default function P() { return <main><Image src={pic} alt=\"pic\" width={300} /></main>; }",
    );
    builder(&root)
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    let html = read(&root, "dist/index.html");
    let start = html.find("<picture").expect("picture");
    let picture = &html[start..start + html[start..].find("</picture>").unwrap()];
    assert!(
        picture.contains("width=\"300\" height=\"150\""),
        "{picture}"
    );
    // The imported file itself is published under its hashed URL.
    let src = picture
        .split("src=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    assert!(src.starts_with("/assets/pic-"), "{src}");
    assert!(
        root.join("dist")
            .join(src.trim_start_matches('/'))
            .is_file(),
        "{src}"
    );
}

/// generateStaticParams may be async (with or without `await`), as in Go:
/// only its own dependency closure runs, so a page that also imports
/// browser-only modules still lists its params.
#[test]
fn async_static_params_run_without_the_page_imports() {
    if !runtime_built() {
        require_e2e();
        return;
    }
    let root = project("async-params");
    link_runtime(&root);
    write(
        &root,
        "src/pages/x/[a].tsx",
        "export async function generateStaticParams() { return [{ a: 'one' }]; }\nexport default function X(props: { params: { a: string } }) { return <p>param {props.params.a}</p>; }\n",
    );
    write(
        &root,
        "src/lib/slugs.ts",
        "export async function slugs(): Promise<string[]> { await Promise.resolve(); return ['intro', 'guide']; }\n",
    );
    write(
        &root,
        "src/lib/browser.ts",
        "export const title = document.title;\nexport const registry: string[] = [];\nregistry.push(title);\n",
    );
    write(
        &root,
        "src/pages/docs/[slug].tsx",
        r#"import { slugs } from '../../lib/slugs';
import { registry } from '../../lib/browser';
import '../../lib/browser';
export async function generateStaticParams() {
  return (await slugs()).map((slug) => ({ slug }));
}
export default function Doc(props: { params: { slug: string } }) {
  return <h1>{props.params.slug} {registry.length}</h1>;
}
"#,
    );
    let report = builder(&root)
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    assert!(report.succeeded());
    assert!(read(&root, "dist/x/one/index.html").contains("param one"));
    assert!(read(&root, "dist/docs/intro/index.html").contains("intro"));
    assert!(read(&root, "dist/docs/guide/index.html").contains("guide"));
}

/// `import.meta.env.KRATE_PUBLIC_*` and `process.env.KRATE_PUBLIC_*` are
/// inlined from the .env files (mode files win over `.env`, `.local`
/// files over both) in the server render and the client bundles; other
/// variables are not.
#[test]
fn public_env_is_inlined_from_env_files() {
    if !runtime_built() {
        require_e2e();
        return;
    }
    let root = project("public-env");
    link_runtime(&root);
    write(
        &root,
        ".env",
        "KRATE_PUBLIC_BASE_PATH=/\nKRATE_PUBLIC_LABEL=base\nSECRET_TOKEN=s3cr3t-token\n",
    );
    write(&root, ".env.production", "KRATE_PUBLIC_LABEL=prod\n");
    write(&root, ".env.local", "KRATE_PUBLIC_TAG=local\n");
    write(
        &root,
        "src/lib/env.ts",
        "export const BASE = import.meta.env.KRATE_PUBLIC_BASE_PATH;\nexport const LABEL = process.env.KRATE_PUBLIC_LABEL;\nexport const MODE = import.meta.env.MODE;\n",
    );
    write(
        &root,
        "src/pages/env.tsx",
        r#"import { createSignal } from '@krate/runtime';
import { BASE, LABEL, MODE } from '../lib/env';
export default function Env() {
  const [tag, setTag] = createSignal('');
  return (
    <>
      <a href={BASE}>home {LABEL} {MODE} {import.meta.env.KRATE_PUBLIC_TAG}</a>
      <button onClick={() => setTag(import.meta.env.KRATE_PUBLIC_TAG + ':' + String(import.meta.env.PROD))}>{tag()}</button>
    </>
  );
}
"#,
    );
    let report = builder(&root)
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    assert!(report.succeeded());
    let html = read(&root, "dist/env/index.html");
    assert!(html.contains("href=\"/\""), "{html}");
    assert!(html.contains("home prod production local"), "{html}");
    let mut js = String::new();
    for e in std::fs::read_dir(root.join("dist/assets"))
        .unwrap()
        .flatten()
    {
        if e.path().extension().is_some_and(|x| x == "js") {
            js.push_str(&std::fs::read_to_string(e.path()).unwrap());
        }
    }
    assert!(js.contains("local"), "client bundle inlines the tag");
    assert!(!js.contains("import.meta.env"), "no env read is left");
    assert!(!js.contains("s3cr3t-token"), "non-public values stay out");
}

/// Node built-ins and the `server-only` marker in modules that only run on
/// the server (a page rendered per request, an API route) build: the
/// server bundles import them, and no client file contains that code.
#[test]
fn node_builtins_stay_on_the_server() {
    if !runtime_built() {
        require_e2e();
        return;
    }
    let root = project("node-builtins");
    link_runtime(&root);
    write(
        &root,
        "src/lib/hash.ts",
        "import { createHash } from 'node:crypto';\nimport path from 'node:path';\nexport function hash(s: string) { return createHash('sha256').update(path.basename(s)).digest('hex'); }\n",
    );
    write(
        &root,
        "src/lib/sign.ts",
        "import 'server-only';\nimport { createHmac } from 'crypto';\nexport function sign(s: string) { return createHmac('sha256', 'k').update(s).digest('hex'); }\n",
    );
    write(
        &root,
        "src/api/hello.ts",
        "import { randomUUID } from 'node:crypto';\nexport function GET() { return new Response(randomUUID()); }\n",
    );
    write(
        &root,
        "src/pages/ssr.tsx",
        "import { hash } from '../lib/hash';\nimport { sign } from '../lib/sign';\nexport const dynamic = 'force-dynamic';\nexport default async function S() { return <p>ssr {hash('a')} {sign('x')}</p>; }\n",
    );
    let report = builder(&root)
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    assert!(report.succeeded());
    assert!(
        !report
            .diagnostics
            .iter()
            .any(|d| d.message.contains("could not resolve")),
        "{:#?}",
        report.diagnostics
    );
    let bundle = read(&root, "dist/.krate/server-bundles/ssr.server.mjs");
    assert!(
        bundle.contains("node:crypto"),
        "the server bundle imports the built-in"
    );
    fn client_js(dir: &Path, out: &mut String) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() && !p.ends_with(".krate") {
                client_js(&p, out);
            } else if p.extension().is_some_and(|x| x == "js") {
                out.push_str(&std::fs::read_to_string(&p).unwrap());
            }
        }
    }
    let mut js = String::new();
    client_js(&root.join("dist"), &mut js);
    assert!(!js.contains("createHash") && !js.contains("createHmac"));
}

/// Async layouts build (KR5004 was reported for `await` in the generated
/// layout modules): nested async layouts, an async page under them, and a
/// layout that awaits a dynamic import.
#[test]
fn async_layouts_build() {
    if !runtime_built() {
        require_e2e();
        return;
    }
    let root = project("async-layouts");
    link_runtime(&root);
    write(
        &root,
        "src/lib/data.ts",
        "export async function load(name: string) { await Promise.resolve(); return name.toUpperCase(); }\n",
    );
    write(
        &root,
        "src/pages/a/_layout.tsx",
        "import { load } from '../../lib/data';\nexport default async function A({ children }) { const t = await load('a'); return <section class=\"a\"><h2>{t}</h2>{children}</section>; }\n",
    );
    write(
        &root,
        "src/pages/a/b/_layout.tsx",
        "export default async function B({ children }) { const m = await import('../../../lib/data'); const [x, y] = await Promise.all([m.load('b1'), m.load('b2')]); return <article class=\"b\"><h3>{x}{y}</h3>{children}</article>; }\n",
    );
    write(
        &root,
        "src/pages/a/b/page.tsx",
        "import { load } from '../../../lib/data';\nexport default async function P() { const t = await load('page'); return <p>{t}</p>; }\n",
    );
    let report = builder(&root)
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    assert!(report.succeeded());
    assert!(
        !report.diagnostics.iter().any(|d| d.code.0 == "KR5004"),
        "{:#?}",
        report.diagnostics
    );
    assert!(root.join("dist/a/b/page/index.html").is_file());
}

/// The browser gets the pictures of the icons its own code renders: not
/// those of an async page's server components, also from a module that has
/// both, and no icon code when it renders none.
#[test]
fn the_browser_gets_only_the_icons_it_renders() {
    if !runtime_built() {
        require_e2e();
        return;
    }
    let root = project("browser-icons");
    link_runtime(&root);
    for name in ["star", "moon", "gear", "sun", "dot", "ring", "leaf"] {
        write(
            &root,
            &format!("icons/{name}.svg"),
            &format!("<svg viewBox=\"0 0 24 24\"><path d=\"M1 1{name}\"/></svg>"),
        );
    }
    write(
        &root,
        "src/ui/Nav.tsx",
        "export function Nav() { return <nav><Icon name=\"gear\" /></nav>; }\n",
    );
    let toggle = |icons: &str| {
        format!(
            "'use client';\nimport {{ useState }} from 'react';\nconst KINDS: any = {{ a: 'ring', b: 'leaf' }};\nexport function Toggle() {{ const [on, setOn] = useState(false); return <button onClick={{() => setOn(!on)}}>t{icons}</button>; }}\n"
        )
    };
    write(
        &root,
        "src/ui/index.ts",
        "export * from './Nav';\nexport * from './Toggle';\n",
    );
    write(
        &root,
        "src/pages/_layout.tsx",
        "import { Nav } from '../ui';\nconst icon = (name: string) => <Icon name={name} />;\nexport default async function L({ children }: any) { return <div><Icon name=\"star\" />{icon('moon')}<Nav />{children}</div>; }\n",
    );
    write(
        &root,
        "src/pages/index.tsx",
        "import { Toggle } from '../ui';\nexport default async function P() { return <Toggle />; }\n",
    );
    let client = |toggle: &str| {
        write(&root, "src/ui/Toggle.tsx", toggle);
        let mut cfg = config(&root);
        cfg.minify = false;
        Builder::for_project(&root, cfg)
            .build(&BuildOptions::default())
            .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
        let html = read(&root, "dist/index.html");
        for name in ["star", "moon", "gear"] {
            assert!(html.contains(&format!("M1 1{name}")), "{name}: {html}");
        }
        snapshot(&root.join("dist"))
            .into_iter()
            .filter(|(path, _)| path.ends_with(".js"))
            .map(|(_, bytes)| String::from_utf8(bytes).unwrap())
            .collect::<String>()
    };
    let shipped = |js: &str| -> Vec<&str> {
        ["star", "moon", "gear", "sun", "dot", "ring", "leaf"]
            .into_iter()
            .filter(|n| js.contains(&format!("M1 1{n}")))
            .collect()
    };
    let js = client(&toggle("<Icon name={on ? 'sun' : 'dot'} />"));
    assert_eq!(shipped(&js), ["sun", "dot"]);
    assert!(!js.contains("iconAssets"), "{js}");
    let js = client(&toggle("<Icon name={KINDS[on ? 'a' : 'b']} />"));
    assert_eq!(shipped(&js), ["ring", "leaf"]);
    let js = client(&toggle(""));
    assert!(shipped(&js).is_empty());
    assert!(js.contains("setOn") && !js.contains("iconTag"), "{js}");
}

/// A page loads the icons that its own modules can name, not those of other
/// pages.
#[test]
fn a_page_gets_the_icons_its_modules_name() {
    if !runtime_built() {
        require_e2e();
        return;
    }
    let root = project("page-icons");
    link_runtime(&root);
    for name in ["star", "moon", "gear", "sun"] {
        write(
            &root,
            &format!("icons/{name}.svg"),
            &format!("<svg viewBox=\"0 0 24 24\"><path d=\"M1 1{name}\"/></svg>"),
        );
    }
    write(
        &root,
        "src/ui/Pick.tsx",
        "import { useState } from 'react';\nexport function Pick({ items }: any) { const [i, set] = useState(0); return <button onClick={() => set(1 - i)}><Icon name={items[i].icon} /></button>; }\n",
    );
    for (page, a, b) in [("index", "star", "moon"), ("other", "gear", "sun")] {
        write(
            &root,
            &format!("src/pages/{page}.tsx"),
            &format!(
                "import {{ Pick }} from '../ui/Pick';\nconst items = [{{ icon: '{a}' }}, {{ icon: '{b}' }}];\nexport default function P() {{ return <main><Pick items={{items}} /></main>; }}\n"
            ),
        );
    }
    Builder::for_project(&root, config(&root))
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    let files: Vec<(String, String)> = snapshot(&root.join("dist"))
        .into_iter()
        .filter(|(path, _)| path.ends_with(".js"))
        .map(|(path, bytes)| {
            let name = path.rsplit(['/', '\\']).next().unwrap().to_owned();
            (name, String::from_utf8(bytes).unwrap())
        })
        .collect();
    for (html, icons) in [
        ("dist/index.html", ["star", "moon"]),
        ("dist/other/index.html", ["gear", "sun"]),
    ] {
        let html = read(&root, html);
        // Its scripts, and what those import.
        let mut all: Vec<&(String, String)> =
            files.iter().filter(|(n, _)| html.contains(n)).collect();
        let mut i = 0;
        while i < all.len() {
            let text = &all[i].1;
            let more = files.iter().filter(|(n, _)| text.contains(n));
            let more: Vec<_> = more.filter(|f| !all.contains(f)).collect();
            all.extend(more);
            i += 1;
        }
        let has = |n: &&str| all.iter().any(|(_, js)| js.contains(&format!("M1 1{n}")));
        let shipped: Vec<&str> = ["star", "moon", "gear", "sun"]
            .into_iter()
            .filter(|n| has(&n))
            .collect();
        assert_eq!(shipped, icons);
    }
}

/// `<Icon>` in pages a server bundle renders: per request, and async ones at
/// build time. Their bundle has the icons the code can name, the static
/// render's markup, and an icon that does not exist fails the build.
#[test]
fn icons_in_pages_rendered_by_a_server_bundle() {
    if !runtime_built() {
        require_e2e();
        return;
    }
    let root = project("server-icons");
    link_runtime(&root);
    for name in ["star", "moon", "gear"] {
        write(
            &root,
            &format!("icons/{name}.svg"),
            &format!(
                "<svg viewBox=\"0 0 16 16\" fill=\"currentColor\"><path id=\"{name}\" d=\"M0 0h1\"/></svg>"
            ),
        );
    }
    write(
        &root,
        "src/lib/nav.ts",
        "export const nav = [{ title: 'Moon', icon: 'moon' }];\n",
    );
    write(
        &root,
        "src/components/Toggle.tsx",
        "import { useState } from 'react';\nexport function Toggle() { const [on, setOn] = useState(false); return <button onClick={() => setOn(!on)}><Icon name={on ? 'moon' : 'gear'} /></button>; }\n",
    );
    let body = "<main><Icon name=\"star\" size={20} className=\"big\" />{nav.map((n) => <i><Icon name={n.icon} /></i>)}<Toggle /></main>";
    let head =
        "import { nav } from '../lib/nav';\nimport { Toggle } from '../components/Toggle';\n";
    write(
        &root,
        "src/pages/static.tsx",
        "export default function S() { return <main><Icon name=\"star\" size={20} className=\"big\" /></main>; }\n",
    );
    write(
        &root,
        "src/pages/live.tsx",
        &format!(
            "{head}export const dynamic = 'force-dynamic';\nexport default async function L({{ searchParams }}) {{ return <>{body}<Icon name={{(await searchParams).glyph}} /><Icon name={{['st', 'ar'].join('')}} /></>; }}\n"
        ),
    );
    write(
        &root,
        "src/pages/pinned.tsx",
        &format!(
            "{head}export const dynamic = 'force-static';\nexport default async function P() {{ return {body}; }}\n"
        ),
    );
    write(
        &root,
        "src/pages/sync.tsx",
        "export const dynamic = 'force-dynamic';\nexport default function S() { return <main><Icon name=\"star\" size={20} className=\"big\" /></main>; }\n",
    );
    builder(&root)
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    let render = |page: &str| {
        let file = krate_diag::paths::file_url(
            root.join(format!("dist/.krate/server-bundles/{page}.server.mjs")),
        );
        let run = std::process::Command::new("node")
            .args(["--input-type=module", "-e"])
            .arg(format!(
                "const m = await import({file:?}); process.stdout.write(await m.render({{ searchParams: {{ glyph: 'gone' }} }}));"
            ))
            .output()
            .expect("node");
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        (
            String::from_utf8_lossy(&run.stdout).into_owned(),
            String::from_utf8_lossy(&run.stderr).into_owned(),
        )
    };
    let html = read(&root, "dist/static/index.html");
    let at = html.find("<svg").expect("an svg in the static page");
    let star = &html[at..at + html[at..].find("</svg>").unwrap() + "</svg>".len()];
    assert!(star.contains("width=\"20\"") && star.contains("class=\"big\""));
    let (live, notes) = render("live");
    let (sync, _) = render("sync");
    let pinned = read(&root, "dist/pinned/index.html");
    for (page, html) in [("live", &live), ("sync", &sync), ("pinned", &pinned)] {
        assert!(html.contains(star), "{page}: {star}\n{html}");
    }
    // A name from data, and one from the state of an island (the static
    // render leaves that one to the browser).
    for html in [&live, &pinned] {
        assert!(html.contains("id=\"moon\""), "{html}");
    }
    assert!(live.contains("id=\"gear\""), "{live}");
    assert!(notes.contains("<Icon name=\"gone\">"), "{notes}");
    // Written on the tag, it has to exist.
    write(
        &root,
        "src/pages/sync.tsx",
        "export const dynamic = 'force-dynamic';\nexport default async function S() {\n  return <main><Icon name=\"gone\" /></main>;\n}\n",
    );
    let failed = builder(&root)
        .build(&BuildOptions::default())
        .expect_err("an icon that does not exist");
    let d = failed
        .diagnostics
        .iter()
        .find(|d| d.code.0 == "KR8840")
        .unwrap_or_else(|| panic!("{:#?}", failed.diagnostics));
    assert!(d.file.ends_with("sync.tsx") && d.line == 3, "{d:#?}");
    // An edit of a project icon reaches the prerendered page.
    write(
        &root,
        "src/pages/sync.tsx",
        "export default function S() { return <p>x</p>; }\n",
    );
    write(
        &root,
        "icons/star.svg",
        "<svg viewBox=\"0 0 16 16\" fill=\"currentColor\"><path id=\"newstar\" d=\"M0 0h1\"/></svg>",
    );
    builder(&root)
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    assert!(read(&root, "dist/pinned/index.html").contains("id=\"newstar\""));
    assert!(render("live").0.contains("id=\"newstar\""));
}

/// A stylesheet of a workspace package (linked into node_modules from
/// outside the project, as pnpm does) has its relative `@import`s
/// inlined, whether a page imports it or another stylesheet does.
#[test]
fn workspace_package_stylesheets_inline_their_imports() {
    if !runtime_built() {
        require_e2e();
        return;
    }
    let root = project("workspace-css");
    link_runtime(&root);
    let theme = root.with_file_name("workspace-css-theme");
    let _ = std::fs::remove_dir_all(&theme);
    write(
        &theme,
        "package.json",
        r#"{"name":"fx-theme","version":"1.0.0","exports":{"./theme.css":"./css/theme.css","./css/*":"./css/*"}}"#,
    );
    write(
        &theme,
        "css/theme.css",
        "@import \"./tokens.css\";\n@import url(\"./parts/buttons.css\") layer(components);\n.theme-root { color: var(--fx-fg); }\n",
    );
    write(
        &theme,
        "css/tokens.css",
        ":root { --fx-fg: rgb(1, 2, 3); }\n",
    );
    write(
        &theme,
        "css/parts/buttons.css",
        ".fx-btn { padding: 4px; }\n",
    );
    krate_diag::paths::link_dir(&theme, root.join("node_modules/fx-theme")).unwrap();
    write(
        &root,
        "src/styles/global.css",
        "@import \"fx-theme/theme.css\";\n",
    );
    write(
        &root,
        "src/pages/themed.tsx",
        "import '../styles/global.css';\nexport default function T() { return <p class=\"theme-root fx-btn\">themed</p>; }\n",
    );
    write(
        &root,
        "src/pages/direct.tsx",
        "import 'fx-theme/css/theme.css';\nexport default function D() { return <p class=\"theme-root\">direct</p>; }\n",
    );
    let report = builder(&root)
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    assert!(report.succeeded());
    let mut css = String::new();
    for e in std::fs::read_dir(root.join("dist/assets"))
        .unwrap()
        .flatten()
    {
        if e.path().extension().is_some_and(|x| x == "css") {
            css.push_str(&std::fs::read_to_string(e.path()).unwrap());
        }
    }
    assert!(!css.contains("@import"), "{css}");
    assert!(css.contains("--fx-fg:"), "{css}");
    assert!(css.contains("@layer components{.fx-btn"), "{css}");
}

/// `export const metadata` and `generateMetadata` of the page and its
/// layouts set the title (the nearest layout's template), description and
/// Open Graph tags; the page's own <Head> wins.
#[test]
fn page_metadata_merges_with_layouts() {
    if !runtime_built() {
        require_e2e();
        return;
    }
    let root = project("metadata");
    link_runtime(&root);
    write(
        &root,
        "src/pages/_layout.tsx",
        "export const metadata = { title: { default: 'Home', template: '%s - Example' }, description: 'Layout description' };\nexport default function L({ children }) { return <div>{children}</div>; }\n",
    );
    write(
        &root,
        "src/pages/about.tsx",
        "const NAME = 'About';\nexport const metadata = { title: NAME + ' us', description: `The ${NAME} page`, openGraph: { title: 'OG about' } };\nexport default function A() { return <p>about</p>; }\n",
    );
    write(
        &root,
        "src/pages/own.tsx",
        "export const metadata = { title: 'Meta title', description: 'meta desc' };\nexport default function O() { return <><Head><title>Head title</title></Head><p>own</p></>; }\n",
    );
    write(
        &root,
        "src/pages/blog/[slug].tsx",
        "export function generateStaticParams() { return [{ slug: 'one' }]; }\nexport async function generateMetadata({ params }) { return { title: 'Post ' + params.slug }; }\nexport default function P(props) { return <p>{props.params.slug}</p>; }\n",
    );
    let report = builder(&root)
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    assert!(report.succeeded());
    let about = read(&root, "dist/about/index.html");
    assert!(
        about.contains("<title>About us - Example</title>"),
        "{about}"
    );
    assert!(about.contains("content=\"The About page\""), "{about}");
    assert!(
        about.contains("<meta property=\"og:title\" content=\"OG about\">"),
        "{about}"
    );
    let own = read(&root, "dist/own/index.html");
    assert!(own.contains("<title>Head title | Example</title>"), "{own}");
    assert!(own.contains("content=\"meta desc\""), "{own}");
    let post = read(&root, "dist/blog/one/index.html");
    assert!(post.contains("<title>Post one - Example</title>"), "{post}");
    assert!(post.contains("content=\"Layout description\""), "{post}");
}

/// An AfterParse plugin gets the page's AST document and an edited one
/// replaces the page: the static HTML and the hydrated page both carry
/// the edit. A document that is not a program fails the build.
#[test]
fn after_parse_edits_the_page_through_its_ast_document() {
    if !runtime_built() {
        require_e2e();
        return;
    }
    let root = project("after-parse");
    link_runtime(&root);
    write(
        &root,
        "plugins/rename/index.js",
        r#"function walk(n) {
  if (Array.isArray(n)) { n.forEach(walk); return; }
  if (!n || typeof n !== "object") return;
  if (n.kind === "JSXText" && n.value === "Not found") n.value = "Nothing here";
  for (const k in n) walk(n[k]);
}
export default { hooks: { AfterParse(ctx) {
  if (!ctx.program || ctx.program.kind !== "Program") throw new Error("no program");
  if (ctx.page.endsWith("index.tsx")) return {};
  walk(ctx.program);
  return { ast: ctx.program };
} } };
"#,
    );
    let mut cfg = config(&root);
    cfg.plugins.push(krate_config::PluginConfig {
        name: "rename".into(),
        module: "plugins/rename".into(),
        ..Default::default()
    });
    Builder::for_project(&root, cfg.clone())
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    let missing = read(&root, "dist/404.html");
    assert!(missing.contains("Nothing here"), "{missing}");
    assert!(!missing.contains("Not found"), "{missing}");
    let home = read(&root, "dist/index.html");
    assert!(home.contains("<button>1</button>"), "{home}");

    write(
        &root,
        "plugins/rename/index.js",
        "export default { hooks: { AfterParse() { return { ast: { kind: \"Identifier\" } }; } } };\n",
    );
    let err = Builder::for_project(&root, cfg)
        .build(&BuildOptions::default())
        .expect_err("a document that is not a program fails the build");
    assert!(
        err.diagnostics
            .iter()
            .any(|d| d.message.contains("document is not a Program")),
        "{:#?}",
        err.diagnostics
    );
}

/// Copies a fixture under tests/fixtures into a fresh project directory.
fn fixture_project(fixture: &str, name: &str) -> PathBuf {
    fn copy(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for e in std::fs::read_dir(from).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                copy(&p, &to.join(e.file_name()));
            } else {
                std::fs::copy(&p, to.join(e.file_name())).unwrap();
            }
        }
    }
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("krate-build-pipeline")
        .join(name);
    let _ = std::fs::remove_dir_all(&root);
    copy(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(fixture),
        &root,
    );
    root
}

fn png_at(root: &Path, rel: &str) -> image::RgbaImage {
    let bytes = std::fs::read(root.join("dist").join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"));
    image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
        .unwrap_or_else(|e| panic!("{rel} is not a PNG: {e}"))
        .to_rgba8()
}

#[test]
fn metadata_route_imports_server_only_and_intl() {
    if !runtime_built() || !krate_bundler::node_eval::available() {
        require_e2e();
        return;
    }
    let root = project("metadata-server-only");
    link_runtime(&root);
    write(
        &root,
        "src/lib/site.ts",
        r#"import 'server-only';
const names = new Intl.DisplayNames(['en'], { type: 'language' });
export const sitemap = 'https://example.org/' + names.of('en') + '/sitemap.xml';"#,
    );
    write(
        &root,
        "src/pages/robots.ts",
        r#"import { sitemap } from '../lib/site';
export default function robots() { return { rules: { userAgent: '*', allow: '/' }, sitemap }; }"#,
    );
    write(
        &root,
        "src/pages/_layout.tsx",
        r#"import { sitemap } from '../lib/site';
export const metadata = { title: { default: 'Docs', template: '%s · Docs' }, description: sitemap };
export default function Layout({ children }) { return <div>{children}</div>; }"#,
    );
    write(
        &root,
        "src/pages/about.tsx",
        "export const metadata = { title: 'About' }; export default function About() { return <p>About</p>; }",
    );
    builder(&root)
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    let html = read(&root, "dist/about/index.html");
    assert!(html.contains("<title>About · Docs</title>"), "{html}");
    assert!(
        html.contains("https://example.org/English/sitemap.xml"),
        "{html}"
    );
    let robots = read(&root, "dist/robots.txt");
    assert!(
        robots.contains("Sitemap: https://example.org/English/sitemap.xml"),
        "{robots}"
    );
}

/// Go's TestMetadataRouteFilesBuild: sitemap.ts, robots.ts, manifest.ts
/// and the image files build to real files, with og:image and
/// twitter:image in the heads.
#[test]
fn metadata_route_files_build() {
    if !runtime_built() {
        require_e2e();
        return;
    }
    let root = fixture_project("metaroutes/app", "metaroutes-app");
    link_runtime(&root);
    let mut cfg = krate_config::Config::default_for(&root);
    cfg.seo.base_url = "https://plugin.example".into();
    let report = Builder::for_project(&root, cfg)
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    assert!(
        report
            .diagnostics
            .iter()
            .any(|d| d.code.as_str() == "KR7133"),
        "the sitemap file replaces the sitemap the base URL asks for: {:#?}",
        report.diagnostics
    );
    let sitemap = read(&root, "dist/sitemap.xml");
    for want in [
        "<urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\" xmlns:xhtml=\"http://www.w3.org/1999/xhtml\">",
        "<loc>https://convention.example/</loc>",
        "<lastmod>2026-01-02T00:00:00.000Z</lastmod>",
        "<changefreq>weekly</changefreq>",
        "<priority>1</priority>",
        "<xhtml:link rel=\"alternate\" hreflang=\"de\" href=\"https://convention.example/de/blog/a/\" />",
    ] {
        assert!(
            sitemap.contains(want),
            "sitemap.xml lacks {want:?}:\n{sitemap}"
        );
    }
    assert!(!sitemap.contains("plugin.example"), "{sitemap}");
    let robots = read(&root, "dist/robots.txt");
    for want in [
        "User-Agent: *\nAllow: /\nDisallow: /private/\n",
        "User-Agent: BadBot\nDisallow: /\n",
        "Sitemap: https://convention.example/sitemap.xml\n",
    ] {
        assert!(
            robots.contains(want),
            "robots.txt lacks {want:?}:\n{robots}"
        );
    }
    let manifest = read(&root, "dist/manifest.webmanifest");
    assert!(
        manifest.contains("\"short_name\": \"Conv\"")
            && manifest.contains("\"display\": \"standalone\""),
        "{manifest}"
    );

    // A real PNG of the declared size, drawn from the JSX.
    let og = png_at(&root, "opengraph-image.png");
    assert_eq!((og.width(), og.height()), (1200, 630));
    assert_eq!(og.get_pixel(5, 5).0, [0x0b, 0x3d, 0x91, 255]);
    let light = (200..430)
        .flat_map(|y| (100..1100).map(move |x| (x, y)))
        .filter(|&(x, y)| og.get_pixel(x, y).0[..3].iter().all(|c| *c > 220))
        .count();
    assert!(light >= 3000, "the headline draws white text ({light})");
    let tw = png_at(&root, "twitter-image.png");
    assert_eq!((tw.width(), tw.height()), (1200, 600));
    let (left, right) = (tw.get_pixel(5, 300).0, tw.get_pixel(1190, 300).0);
    assert!(
        left[0] >= 200 && left[1] <= 120 && right[1] >= 120,
        "a red to amber gradient: {left:?} {right:?}"
    );
    // One image per generateStaticParams entry, from its own params.
    let (alpha, beta) = (
        png_at(&root, "blog/alpha/opengraph-image.png"),
        png_at(&root, "blog/beta/opengraph-image.png"),
    );
    assert_ne!(alpha.get_pixel(5, 5), beta.get_pixel(5, 5));

    // og:image and twitter:image are in the heads.
    let home = read(&root, "dist/index.html");
    for want in [
        "<meta property=\"og:image\" content=\"https://site.example/opengraph-image.png\">",
        "<meta property=\"og:image:width\" content=\"1200\">",
        "<meta property=\"og:image:height\" content=\"630\">",
        "<meta property=\"og:image:alt\" content=\"The home card\">",
        "<meta name=\"twitter:image\" content=\"https://site.example/twitter-image.png\">",
        "<meta name=\"twitter:card\" content=\"summary_large_image\">",
    ] {
        assert!(home.contains(want), "the home head lacks {want:?}:\n{home}");
    }
    let post = read(&root, "dist/blog/alpha/index.html");
    assert!(
        post.contains("og:image\" content=\"/blog/alpha/opengraph-image.png\""),
        "{post}"
    );
    assert!(
        !post.contains("/blog/beta/") && post.contains("twitter:image"),
        "the post inherits the root twitter image and not another post's: {post}"
    );
    // A metadata file is not a page.
    assert!(!root.join("dist/sitemap/index.html").exists());
}

/// Go's TestOpenGraphImageFileFeedsTwitter: a ready-made opengraph-image
/// with no twitter-image also feeds the twitter tags.
#[test]
fn opengraph_image_file_feeds_twitter() {
    if !runtime_built() {
        require_e2e();
        return;
    }
    let root = fixture_project("metaroutes/ogfile", "metaroutes-ogfile");
    link_runtime(&root);
    let cfg = krate_config::Config::default_for(&root);
    Builder::for_project(&root, cfg)
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    let home = read(&root, "dist/index.html");
    for want in [
        "<meta property=\"og:image\" content=\"https://cards.example/opengraph-image.png\">",
        "<meta name=\"twitter:card\" content=\"summary_large_image\">",
        "<meta name=\"twitter:title\" content=\"Card demo\">",
        "<meta name=\"twitter:image\" content=\"https://cards.example/opengraph-image.png\">",
    ] {
        assert!(home.contains(want), "the head lacks {want:?}:\n{home}");
    }
    assert!(root.join("dist/opengraph-image.png").is_file());
}

#[test]
fn migrate_svg_in_node_metadata_fallback() {
    if !runtime_built() || !krate_bundler::node_eval::available() {
        require_e2e();
        return;
    }
    let root = fixture_project("metaroutes/ogfile", "metaroutes-node-svg");
    link_runtime(&root);
    write(
        &root,
        "src/pages/icon.tsx",
        r#"
        import { ImageResponse } from "@krate/runtime/og";
        import { readFile } from "fs/promises";
        export default async function Icon() {
            await readFile("src/pages/icon.tsx");
            return new ImageResponse(<svg width="32" height="32" viewBox="0 0 32 32"><path fill="red" d="M0 0H32V32H0Z"/></svg>, {width:32,height:32});
        }
    "#,
    );
    Builder::for_project(&root, krate_config::Config::default_for(&root))
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    assert_eq!(
        png_at(&root, "icon.png").get_pixel(16, 16).0,
        [255, 0, 0, 255]
    );
}

/// icon and apple-icon files (Next.js conventions) become `<link>` tags
/// with their type and size, and metadata route modules read the
/// project's environment.
#[test]
fn icon_files_and_route_env() {
    if !runtime_built() {
        require_e2e();
        return;
    }
    let root = fixture_project("metaroutes/ogfile", "metaroutes-icons");
    link_runtime(&root);
    std::fs::copy(
        root.join("src/pages/opengraph-image.png"),
        root.join("src/pages/apple-icon.png"),
    )
    .unwrap();
    write(
        &root,
        "src/pages/icon.tsx",
        "import { ImageResponse } from \"@krate/runtime/og\";\nexport const size = { width: 32, height: 32 };\nexport default function Icon() {\n  return new ImageResponse(<div style={{ width: \"100%\", height: \"100%\", display: \"flex\", backgroundColor: \"#111\" }} />, size);\n}\n",
    );
    write(
        &root,
        "src/pages/sitemap.ts",
        "export default function sitemap() { return [{ url: \"https://cards.example/\", lastModified: process.env.SITE_LASTMOD }]; }\n",
    );
    write(&root, ".env", "SITE_LASTMOD=2026-03-04\n");
    Builder::for_project(&root, krate_config::Config::default_for(&root))
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    let icon = png_at(&root, "icon.png");
    assert_eq!((icon.width(), icon.height()), (32, 32));
    let home = read(&root, "dist/index.html");
    assert!(
        home.contains("<link rel=\"icon\" href=\"/icon.png\" type=\"image/png\" sizes=\"32x32\">"),
        "{home}"
    );
    assert!(
        home.contains("<link rel=\"apple-touch-icon\" href=\"/apple-icon.png\""),
        "{home}"
    );
    let sitemap = read(&root, "dist/sitemap.xml");
    assert!(
        sitemap.contains("<lastmod>2026-03-04</lastmod>"),
        "{sitemap}"
    );
}

/// An AfterBuild plugin reads the output the build is staging through
/// `krate.readFile`, as Go's plugins read the output directory.
#[test]
fn after_build_reads_the_staged_output() {
    if !runtime_built() {
        require_e2e();
        return;
    }
    let root = project("after-build-read");
    link_runtime(&root);
    write(
        &root,
        "plugins/reader/index.js",
        r#"export default { hooks: { AfterBuild(ctx, options, krate) {
  const html = krate.readFile("dist/index.html");
  const abs = krate.resolveFile(krate.outDir + "/404.html");
  return { files: [{ path: "home-size.txt", content: String(html.includes("<button>1</button>")) + ":" + krate.readFile(abs).length }] };
} } };
"#,
    );
    let mut cfg = config(&root);
    cfg.plugins.push(krate_config::PluginConfig {
        name: "reader".into(),
        module: "plugins/reader".into(),
        ..Default::default()
    });
    Builder::for_project(&root, cfg)
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    let out = read(&root, "dist/home-size.txt");
    let (found, size) = out.split_once(':').unwrap();
    assert_eq!(found, "true", "{out}");
    assert_eq!(
        size.parse::<usize>().unwrap(),
        read(&root, "dist/404.html").len(),
        "{out}"
    );
}

/// KR8011 names an attribute the HTML lacks, as it names content.
#[test]
fn attributes_without_a_build_time_value_warn() {
    if !runtime_built() {
        require_e2e();
        return;
    }
    let root = project("attr-warn");
    link_runtime(&root);
    write(
        &root,
        "src/pages/index.tsx",
        "import { createSignal } from '@krate/runtime';\nexport default function P() {\n  const [n, set] = createSignal(0);\n  return <main onClick={() => set(n() + 1)}>\n    <a href={location.origin + '/x'} class={n() ? 'on' : 'off'}>x</a>\n    {location.host}\n  </main>;\n}\n",
    );
    let report = builder(&root)
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    let found: Vec<String> = report
        .diagnostics
        .iter()
        .filter(|d| d.code.as_str() == "KR8011")
        .map(|d| {
            format!(
                "{}:{} {}",
                d.line,
                d.col,
                d.message.split(':').next().unwrap()
            )
        })
        .collect();
    assert_eq!(
        found,
        [
            "5:14 the `href` attribute is missing from the page's HTML",
            "6:6 `location.host` is missing from the page's HTML",
        ]
    );
}

/// KR8310 is about what the browser and the static HTML get, not about the
/// modules a page can reach: server code behind barrels that a layout and
/// client components share is quiet, a read that ships or that the static
/// render runs is reported.
#[test]
fn env_reads_of_server_code_are_quiet() {
    if !runtime_built() {
        require_e2e();
        return;
    }
    let root = project("env-server");
    link_runtime(&root);
    for (file, text) in [
        (
            "src/db/index.ts",
            "const connect = (o: any) => ({ o, rows: () => ['r'], add(v: any) { return v; } });\nexport const db = connect({ url: process.env.DATABASE_URL ?? 'file:local.db', token: process.env.DATABASE_TOKEN });\n",
        ),
        (
            "src/server/config.ts",
            "export const APP = 'App';\nexport const config = { secret: process.env.AUTH_SECRET };\nexport function need(name: string) { return process.env[name]; }\n",
        ),
        (
            "src/server/session.ts",
            "import { config } from './config';\nimport { db } from '../db';\nexport async function session() { return { ok: !!config.secret, rows: db.rows() }; }\n",
        ),
        (
            "src/auth/index.ts",
            "export * from '../server/session';\nexport * from '../server/config';\nexport { role } from './roles';\n",
        ),
        (
            "src/auth/roles.ts",
            "export const role = (r: string) => r.toUpperCase();\n",
        ),
        (
            "src/lib/index.ts",
            "export * from '../auth';\nexport { db } from '../db';\n",
        ),
        (
            "src/ui/Button.tsx",
            "import { createSignal } from '@krate/runtime';\nimport { role } from '../auth';\nexport function Button() { const [n, set] = createSignal(0); return <button onClick={() => set(n() + 1)}>{role('x')}{n()}</button>; }\n",
        ),
        (
            "src/pages/_layout.tsx",
            "import { APP, role } from '../lib';\nexport default function Layout({ children }: any) { return <div><nav>{APP}{role('a')}</nav>{children}</div>; }\n",
        ),
        (
            "src/pages/index.tsx",
            "import { Button } from '../ui/Button';\nexport default function P() { return <main><Button/></main>; }\n",
        ),
        (
            "src/pages/notes.tsx",
            "import { db } from '../lib';\nexport const dynamic = 'force-dynamic';\nasync function add(form: FormData) { 'use server'; db.add([form.get('t'), process.env.MAIL_KEY]); }\nexport default async function P() { return <main>{db.rows().join()}<form action={add}><input name=\"t\"/></form></main>; }\n",
        ),
        (
            "src/pages/account.tsx",
            "import { session } from '../auth';\nimport { Button } from '../ui/Button';\nexport const dynamic = 'force-dynamic';\nexport default async function P() { return <main>{String((await session()).ok)}<Button/></main>; }\n",
        ),
    ] {
        write(&root, file, text);
    }
    let reads = || {
        let report = builder(&root)
            .build(&BuildOptions::default())
            .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
        let mut found: Vec<String> = report
            .diagnostics
            .iter()
            .filter(|d| d.code.as_str() == "KR8310")
            .map(|d| d.env_name.clone())
            .collect();
        found.sort();
        found
    };
    assert_eq!(reads(), [""; 0]);
    // The same modules when their reads do ship or are in the HTML.
    write(
        &root,
        "src/lib/send.ts",
        "export async function send() { return fetch('/x', { headers: { k: process.env.LEAK_HANDLER ?? '' } }); }\n",
    );
    write(
        &root,
        "src/pages/leak.tsx",
        "import { send } from '../lib/send';\nimport { config } from '../auth';\nconst site = process.env.LEAK_HTML;\nexport default function P() { return <main onClick={() => send()}>{`${site || ''}/logo.png`}<b onClick={() => alert(config.secret)}>x</b></main>; }\n",
    );
    write(
        &root,
        "src/pages/live.tsx",
        "export const dynamic = 'force-dynamic';\nexport default function P() { return <main onClick={() => alert(process.env.LEAK_LIVE)}>x</main>; }\n",
    );
    assert_eq!(
        reads(),
        ["AUTH_SECRET", "LEAK_HANDLER", "LEAK_HTML", "LEAK_LIVE"]
    );
    // The static HTML has the read as undefined.
    let html = std::fs::read_to_string(root.join("dist/leak/index.html")).unwrap();
    assert!(html.contains(">/logo.png<"), "{html}");
}

/// KR8310: environment reads the defines leave in client or static code
/// read as undefined, so the build warns, with Go's hint for a twin name
/// that is set. Build-time exports and server components are quiet.
#[test]
fn unexposed_env_reads_warn() {
    if !runtime_built() {
        require_e2e();
        return;
    }
    let root = project("env-warn");
    link_runtime(&root);
    write(
        &root,
        ".env",
        "NEXT_PUBLIC_API=https://api.example\nKRATE_PUBLIC_SITE=Site\n",
    );
    write(
        &root,
        "src/pages/env.tsx",
        "export function generateStaticParams() { return process.env.X ? [] : []; }\nexport default function E() {\n  return <p>{process.env.KRATE_PUBLIC_SITE}{process.env.KRATE_PUBLIC_API}{import.meta.env.SECRET}</p>;\n}\n",
    );
    write(
        &root,
        "src/pages/account.tsx",
        "export default async function S() { return <p>{process.env.SECRET}</p>; }\n",
    );
    let report = builder(&root)
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    let mut env: Vec<_> = report
        .diagnostics
        .iter()
        .filter(|d| d.code.as_str() == "KR8310")
        .collect();
    env.sort_by_key(|d| (d.line, d.col));
    let messages: Vec<String> = env
        .iter()
        .map(|d| format!("{}:{} {}", d.line, d.col, d.message))
        .collect();
    assert_eq!(
        messages,
        [
            "3:45 process.env.KRATE_PUBLIC_API is not exposed to the browser or to statically rendered output; it reads as undefined",
            "3:75 import.meta.env.SECRET is not exposed to the browser or to statically rendered output; it reads as undefined",
        ],
        "{env:#?}"
    );
    assert_eq!(
        env[0].hint,
        "NEXT_PUBLIC_API is set but the code reads KRATE_PUBLIC_API. Rename one of them, or add \"NEXT_PUBLIC_\" to envPrefix in krate.config.ts"
    );
    assert!(
        env[1]
            .hint
            .starts_with("name the variable with the KRATE_PUBLIC_ prefix")
    );
    assert!(read(&root, "dist/env/index.html").contains("<p>Site</p>"));
}

/// generateStaticParams and generateMetadata that the embedded engine
/// cannot run (they call fetch) run on Node, as Go falls back to Node.
#[test]
fn build_time_exports_that_fetch_run_on_node() {
    if !runtime_built() {
        require_e2e();
        return;
    }
    if !krate_bundler::node_eval::available() {
        require_e2e();
        return;
    }
    let root = project("fetch-params");
    link_runtime(&root);
    write(
        &root,
        "src/pages/items/[id].tsx",
        r#"const LIST = "data:application/json,%5B%7B%22id%22%3A%22one%22%7D%2C%7B%22id%22%3A%22two%22%7D%5D";
export async function generateStaticParams() {
  const res = await fetch(LIST);
  return await res.json();
}
export async function generateMetadata({ params }) {
  const res = await fetch("data:text/plain,Item%20" + params.id);
  return { title: await res.text() };
}
export default function Item(props: { params: { id: string } }) { return <h1>{props.params.id}</h1>; }
"#,
    );
    builder(&root)
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    let one = read(&root, "dist/items/one/index.html");
    assert!(one.contains("<h1>one</h1>"), "{one}");
    assert!(one.contains("<title>Item one | Example</title>"), "{one}");
    assert!(root.join("dist/items/two/index.html").is_file());
    assert!(!root.join("src/pages/items").read_dir().unwrap().any(|e| {
        e.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("__krate")
    }));
}

/// Every Metadata key the runtime renders (authors, icons, verification,
/// viewport, appleWebApp and the rest) reaches the static head, and
/// metadata reads the project's environment.
#[test]
fn metadata_keys_and_env() {
    if !runtime_built() {
        require_e2e();
        return;
    }
    let root = project("metadata-keys");
    link_runtime(&root);
    write(&root, ".env", "SITE_OWNER=Ann\n");
    write(
        &root,
        "src/pages/keys.tsx",
        r##"export const metadata = {
  title: "Keys",
  authors: [{ name: process.env.SITE_OWNER, url: "https://example.com/ann" }],
  generator: "Krate",
  icons: { icon: "/icon.png", apple: [{ url: "/apple.png", sizes: "180x180" }] },
  verification: { google: "g-token", other: { me: ["a@example.com"] } },
  appleWebApp: { title: "Keys app", statusBarStyle: "black" },
  formatDetection: { telephone: false },
  alternates: { languages: { de: "/de/keys/" } },
  other: { "custom-tag": "x" },
};
export const viewport = { themeColor: "#123456", maximumScale: 1 };
export default function K() { return <p>keys</p>; }
"##,
    );
    builder(&root)
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    let html = read(&root, "dist/keys/index.html");
    for want in [
        "<meta name=\"author\" content=\"Ann\">",
        "<link rel=\"author\" href=\"https://example.com/ann\">",
        "<meta name=\"generator\" content=\"Krate\">",
        "<link rel=\"icon\" href=\"/icon.png\">",
        "<link rel=\"apple-touch-icon\" href=\"/apple.png\" sizes=\"180x180\">",
        "<meta name=\"google-site-verification\" content=\"g-token\">",
        "<meta name=\"me\" content=\"a@example.com\">",
        "<meta name=\"apple-mobile-web-app-title\" content=\"Keys app\">",
        "<meta name=\"format-detection\" content=\"telephone=no\">",
        "<link rel=\"alternate\" hreflang=\"de\" href=\"/de/keys/\">",
        "<meta name=\"custom-tag\" content=\"x\">",
        "<meta name=\"theme-color\" content=\"#123456\">",
        "<meta name=\"viewport\" content=\"width=device-width, initial-scale=1, maximum-scale=1\">",
    ] {
        assert!(html.contains(want), "{want}\n{html}");
    }
}

/// A project whose installed runtime is an older release (0.5.0-rc.21, as
/// packages/web pins) builds: the helpers the release lacks come from the
/// compatibility module, and the page bundles take them from there.
#[test]
fn an_older_runtime_release_builds() {
    let old =
        repo().join("node_modules/.pnpm/@krate+runtime@0.5.0-rc.21/node_modules/@krate/runtime");
    if !old.join("dist/krate-features.json").is_file() {
        require_e2e();
        return;
    }
    // Outside the repository, so the workspace runtime is not found first.
    let tmp = tempfile::tempdir().unwrap();
    let root = krate_diag::paths::canonicalize(tmp.path()).unwrap();
    for f in ["src/pages/_layout.tsx", "src/pages/index.tsx"] {
        let src = project("old-runtime-src").join(f);
        write(&root, f, &std::fs::read_to_string(src).unwrap());
    }
    let dst = root.join("node_modules/@krate/runtime");
    std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
    krate_diag::paths::link_dir(&old, &dst).unwrap();
    write(
        &root,
        "src/pages/ctx.tsx",
        "import { createContext, useContext, createSignal } from '@krate/runtime';\nconst Theme = createContext('light');\nfunction Label() { const t = useContext(Theme); return <span>{t}</span>; }\nexport default function C() {\n  const [t, setT] = createSignal('dark');\n  return <Theme.Provider value={t()}><button onClick={() => setT('light')}>x</button><Label /></Theme.Provider>;\n}\n",
    );
    assert_eq!(
        krate_build::runtime_dist(&root).unwrap(),
        krate_diag::paths::canonicalize(old.join("dist")).unwrap()
    );
    builder(&root)
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    let html = read(&root, "dist/ctx/index.html");
    assert!(html.contains("<span>dark</span>"), "{html}");
    let assets: String = std::fs::read_dir(root.join("dist/assets"))
        .unwrap()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "js"))
        .map(|e| std::fs::read_to_string(e.path()).unwrap())
        .collect();
    assert!(
        assets.contains("useContextLive"),
        "the compat helpers are bundled"
    );
}

#[test]
fn javascript_jsx_and_static_params_use_project_working_directory() {
    if !runtime_built() {
        require_e2e();
        return;
    }
    let root = project("params-working-dir");
    link_runtime(&root);
    write(&root, "content/first", "ok");
    write(
        &root,
        "jsconfig.json",
        r#"{"compilerOptions":{"baseUrl":".","paths":{"@lib/*":["src/lib/*"]}}}"#,
    );
    write(
        &root,
        "src/pages/sitemap.ts",
        r#"import fs from 'fs';
import path from 'path';
export default function sitemap() {
    return fs.readdirSync(path.join(process.cwd(), "content")).map(slug => ({ url: "https://example.org/" + slug }));
}"#,
    );
    write(
        &root,
        "src/lib/labels.js",
        "export function Label() { return <span>Local JSX</span>; }",
    );
    write(
        &root,
        "src/pages/notes/[slug].tsx",
        r#"import { Label } from '@lib/labels';
import fs from 'fs';
import path from 'path';
export async function generateStaticParams() {
    return fs.readdirSync(path.join(process.cwd(), "content")).map(slug => ({ slug }));
}
export default function Note(){return <main><Label /></main>}"#,
    );
    let mut cfg = config(&root);
    cfg.load_tsconfig_paths(root.to_str().unwrap(), &mut Vec::new());
    Builder::for_project(&root, cfg)
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    assert!(read(&root, "dist/sitemap.xml").contains("https://example.org/first"));
    assert!(read(&root, "dist/notes/first/index.html").contains("Local JSX"));
}

#[test]
fn static_get_protects_compressed_siblings_in_both_directions() {
    if !runtime_built() {
        require_e2e();
        return;
    }
    for suffix in ["gz", "br"] {
        for compressed_handler in [true, false] {
            let tmp = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
            let root = tmp.path();
            link_runtime(root);
            write(
                root,
                "src/pages/index.tsx",
                "export default function Home(){return <p>Home</p>}",
            );
            let encoded = format!("feed.json.{suffix}");
            let (handler, public) = if compressed_handler {
                (encoded.as_str(), "feed.json")
            } else {
                ("feed.json", encoded.as_str())
            };
            write(
                root,
                &format!("src/pages/{handler}/route.ts"),
                "export const dynamic = 'force-static'; export function GET(){ return new Response('data'.repeat(500)) }",
            );
            // A standalone download is valid, even if it ends in .gz or .br.
            let build = builder(root);
            build.build(&BuildOptions::default()).unwrap();
            let dist = root.join("dist");
            let previous = snapshot(&dist);
            assert_eq!(read(&dist, handler), "data".repeat(500));
            write(root, &format!("public/{public}"), &"public".repeat(500));
            let failure = build.build(&BuildOptions::default()).unwrap_err();
            assert!(
                failure
                    .diagnostics
                    .iter()
                    .any(|d| d.message.contains(&encoded)
                        && d.message.contains("compressed sibling of /feed.json")),
                "{:?}",
                failure.diagnostics
            );
            assert_eq!(snapshot(&dist), previous);
        }
    }
}

/// The phases a build reports, collected while it runs. The table of
/// progress is one per process: other tests' builds may be in it too.
#[test]
fn a_build_reports_its_phases() {
    if !runtime_built() {
        require_e2e();
        return;
    }
    let root = project("progress");
    link_runtime(&root);
    let listener = krate_diag::progress::listen();
    let cfg = krate_config::load_with(&root.to_string_lossy(), &Default::default())
        .0
        .expect("config");
    let done = std::sync::atomic::AtomicBool::new(false);
    let (report, seen) = std::thread::scope(|s| {
        s.spawn(|| {
            while !done.load(std::sync::atomic::Ordering::Relaxed) {
                for p in krate_diag::progress::snapshot().children {
                    assert!(p.done <= p.total, "{p:?}");
                }
            }
        });
        let build = || Builder::for_project(&root, cfg).build(&BuildOptions::default());
        let recorded = krate_diag::progress::recorded(build);
        done.store(true, std::sync::atomic::Ordering::Relaxed);
        recorded
    });
    assert!(report.is_ok());
    drop(listener);
    for phase in ["pages", "client bundle", "compression", "publishing"] {
        assert!(
            seen.iter().any(|p| p == phase),
            "{phase} is not in {seen:?}"
        );
    }
}

/// The message points at the specifier, not at the statement.
#[test]
fn an_unresolved_import_points_at_its_specifier() {
    if !runtime_built() {
        require_e2e();
        return;
    }
    let root = project("unresolved");
    link_runtime(&root);
    write(
        &root,
        "src/pages/about.tsx",
        "import {\n  a,\n} from './gone';\nexport { b } from \"../gone too\";\nexport default function A() { return <h1>{a}</h1>; }\n",
    );
    let cfg = krate_config::load_with(&root.to_string_lossy(), &Default::default())
        .0
        .expect("config");
    let failure = Builder::for_project(&root, cfg)
        .build(&BuildOptions::default())
        .err()
        .expect("the build fails");
    let mut at: Vec<_> = failure
        .diagnostics
        .iter()
        .filter(|d| d.code.as_str() == "KR1002")
        .map(|d| (d.line, d.col, d.message.as_str()))
        .collect();
    at.sort();
    assert_eq!(
        at,
        [
            (3, 8, "could not resolve \"./gone\""),
            (4, 19, "could not resolve \"../gone too\""),
        ]
    );
}

/// The docs pages as Markdown beside their HTML and in llms-full.txt: only
/// what visitors may read, without MDX statements, with links that work
/// anywhere.
#[test]
fn docs_pages_have_their_markdown() {
    if !runtime_built() {
        require_e2e();
        return;
    }
    let (root, _) = content_project("page-markdown");
    let config = |docs: &str| {
        write(
            &root,
            "krate.config.ts",
            &format!(
                r#"export default {{ basePath: "/site", auth: {{ protect: [{{ source: "/docs/team" }}] }}, plugins: [{{ name: "docs", options: {{ lastUpdated: false, search: {{ enabled: false }}{docs} }} }}, {{ name: "llms", options: {{ baseUrl: "https://e.com" }} }}] }}"#
            ),
        );
        let opts = krate_config::LoadOptions {
            command: "build".into(),
            mode: "production".into(),
            ..Default::default()
        };
        let cfg = krate_config::load_with(&root.to_string_lossy(), &opts);
        Builder::for_project(&root, cfg.0.expect("config"))
    };
    write(
        &root,
        "src/pages/index.tsx",
        "export default function Home() { return <p>home</p>; }\n",
    );
    write(
        &root,
        "src/content/docs/guide/start.mdx",
        "---\r\ntitle: Start: here\r\ndescription: The first steps\r\norder: 3\r\ntags: [a]\r\n---\r\n\r\nimport { Note } from './note';\r\n\r\n# Start\r\n\r\n<Note>Hi</Note>\r\n\r\n[one](../../one/) [file](../one.md#x) [abs](/docs/one/) [out](https://e.com/) [here](#start)\r\n\r\n```js\r\nimport x from './x';\r\n```\r\n",
    );
    write(
        &root,
        "src/content/docs/guide/note.tsx",
        "export function Note({ children }) { return <b>{children}</b>; }\n",
    );
    write(
        &root,
        "src/content/docs/wip.md",
        "---\ntitle: WIP\ndraft: true\n---\nsecret draft\n",
    );
    write(
        &root,
        "src/content/docs/team/pay.md",
        "---\ntitle: Pay\n---\nsecret pay\n",
    );
    write(&root, "public/docs/own/index.md", "from public");
    write(
        &root,
        "src/content/docs/own.md",
        "---\ntitle: Own\n---\nfrom content\n",
    );
    let builder = config("");
    builder.build(&BuildOptions::default()).unwrap();
    assert_eq!(
        read(&root, "dist/docs/guide/start/index.md"),
        "---\ntitle: \"Start: here\"\ndescription: \"The first steps\"\n---\n\n# Start\n\n<Note>Hi</Note>\n\n[one](/site/docs/one/) [file](/site/docs/one/#x) [abs](/site/docs/one/) [out](https://e.com/) [here](#start)\n\n```js\nimport x from './x';\n```\n"
    );
    assert_eq!(read(&root, "dist/docs/own/index.md"), "from public");
    for gone in [
        "dist/docs/wip/index.md",
        "dist/docs/team/pay/index.md",
        "dist/docs/tags/a/index.md",
    ] {
        assert!(!root.join(gone).exists(), "{gone}");
    }
    let full = read(&root, "dist/llms-full.txt");
    assert!(full.contains("# Start: here\n\nURL: https://e.com/site/docs/guide/start/\n\n# Start\n\n<Note>Hi</Note>"), "{full}");
    assert!(!full.contains("secret") && !full.contains("<p>"), "{full}");
    assert!(!read(&root, "dist/llms.txt").contains("Pay"));
    // Turned off: the files go, and the report of the build names them.
    config(", pageMarkdown: false")
        .build(&BuildOptions::default())
        .unwrap();
    assert!(!root.join("dist/docs/guide/start/index.md").exists());
    let changes = read(&root, "dist/.krate/changes.json");
    let changes: serde_json::Value = serde_json::from_str(&changes).unwrap();
    assert!(
        changes["removed"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f == "dist/docs/guide/start/index.md"),
        "{changes:#}"
    );
}
