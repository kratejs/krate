//! App directories, built from whole projects with the real packages.

use std::path::Path;

use krate_build::Builder;
use krate_config::gotype::NilVec;
use krate_config::native::{NativeConfig, NativeFileAssociation, NativeWorker};
use krate_native::app::{App, Build, Develop, build};
use krate_native_proto::manifest::Manifest;

use crate::common::{Files, files, places};

/// Links the packages of this repository into a project. None where they are
/// not built, which CI does not allow.
pub(crate) fn with_packages(f: Files) -> Option<Files> {
    let packages = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages");
    let there = |name: &str| packages.join(name).join("dist").is_dir();
    if !(there("runtime") && there("app")) {
        assert!(
            std::env::var_os("KRATE_REQUIRE_E2E").is_none(),
            "build the packages first: pnpm build"
        );
        return None;
    }
    let modules = f.root().join("node_modules/@krate");
    std::fs::create_dir_all(&modules).expect("directories");
    for name in ["runtime", "app"] {
        krate_diag::paths::link_dir(packages.join(name), modules.join(name)).expect("linked");
    }
    Some(f)
}

fn png(edge: u32) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    let image = image::RgbaImage::from_pixel(edge, edge / 2, image::Rgba([200, 20, 20, 255]));
    image
        .write_to(&mut out, image::ImageFormat::Png)
        .expect("encoded");
    out.into_inner()
}

const PAGE: &str = "import { createSignal } from '@krate/runtime';
import { greet } from '../lib/greet.host';
import { confirm } from '@krate/app/dialog';

export default function Home() {
  const [said, setSaid] = createSignal('');
  return <main><button onClick={async () => { setSaid(await greet('a')); await confirm('sure?'); }}>Greet</button><p>{said()}</p></main>;
}
";

pub fn project(change: impl FnOnce(&mut NativeConfig)) -> Option<Files> {
    let f = files(&[
        ("package.json", r#"{"name":"t","type":"module"}"#),
        ("src/pages/index.tsx", PAGE),
        (
            "src/pages/tasks/[id].tsx",
            "export default function Task({ params }) { return <main><h1>Task {params.id}</h1><a href={`/tasks/${params.id}/edit`}>Edit</a></main>; }\n",
        ),
        (
            "src/lib/greet.host.ts",
            "export async function greet(name: string) { return `secret of the host, ${name}`; }\n",
        ),
        (
            "src/lib/count.worker.ts",
            "import { onMessage } from '@krate/app/worker-host';\nonMessage((m) => ({ got: m }));\n",
        ),
        ("tools/run.sh", "#!/bin/sh\necho run\n"),
        ("ext/hello/manifest.json", "{}"),
        ("ext/hello/js/a.js", "1"),
    ]);
    f.write("icon.png", png(300));
    let mut native = NativeConfig {
        app_id: "com.example.tasks".into(),
        product_name: "My Tasks".into(),
        version: "1.2.0".into(),
        icons: "icon.png".into(),
        ..NativeConfig::default()
    };
    change(&mut native);
    with_packages(f.with(|c| c.native = Some(native)))
}

pub(crate) fn make(f: &Files, options: &Build) -> Result<App, Vec<krate_diag::Diagnostic>> {
    build(Builder::for_project(f.root(), f.config.clone()), options)
}

fn read(app: &App) -> Manifest {
    let json = std::fs::read(app.dir.join("app.json")).expect("app.json");
    serde_json::from_slice(&json).expect("JSON")
}

/// The scripts and pages of the UI as one text.
pub(crate) fn ui(dir: &Path) -> String {
    let mut all = String::new();
    for entry in std::fs::read_dir(dir).expect("a directory").flatten() {
        let path = entry.path();
        if path.is_dir() {
            all += &ui(&path);
        } else if let Ok(text) = std::fs::read_to_string(&path) {
            all += &text;
        }
    }
    all
}

#[test]
fn an_app_directory_with_all_its_parts() {
    let Some(f) = project(|n| {
        n.window.permissions = Some(vec!["dialog".into(), "tray".into()]);
        n.window.keep_alive = true;
        n.file_associations = vec![NativeFileAssociation {
            ext: NilVec(Some(vec!["task".into()])),
            ..NativeFileAssociation::default()
        }];
        let script = NativeWorker {
            entry: "src/lib/count.worker.ts".into(),
            permissions: vec!["clipboard:read".into()],
            autostart: true,
            ..NativeWorker::default()
        };
        let program = NativeWorker {
            exec: "tools/run.sh".into(),
            args: vec!["-v".into()],
            ..NativeWorker::default()
        };
        n.workers.insert("count".into(), script);
        n.workers.insert("run".into(), program);
        n.extensions = vec!["ext/hello".into()];
    }) else {
        return;
    };
    let options = Build::new(f.root(), "");
    let app = make(&f, &options).unwrap_or_else(|e| panic!("{e:#?}"));
    assert!(app.dir.ends_with("dist-native/app"));
    let m = read(&app);
    assert_eq!(m, app.manifest);
    assert_eq!(
        (&*m.app_id, &*m.product_name, &*m.version),
        ("com.example.tasks", "My Tasks", "1.2.0")
    );
    assert_eq!(
        (m.window.width, m.window.height, m.window.resizable),
        (1280, 800, Some(true))
    );
    assert!(m.window.keep_alive && m.single_instance && !m.debug);

    // What the code needs, and what workers and opened files need.
    assert!(m.strict_permissions);
    assert_eq!(m.permissions, ["app", "clipboard:read", "dialog"]);
    assert_eq!(
        m.window.permissions.as_deref(),
        Some(&["dialog".to_owned()][..])
    );

    let pages: Vec<(&str, &str)> = m
        .fallbacks
        .iter()
        .map(|x| (&*x.pattern, &*x.file))
        .collect();
    assert_eq!(pages, [("/tasks/[id]", "tasks/[id]/index.html")]);
    let page =
        std::fs::read_to_string(app.dir.join("dist/tasks/[id]/index.html")).expect("the page");
    let filled = krate_diag::params::fill(&page, &[("id".into(), "7 <b>".into())]);
    assert!(
        filled.contains("7 &lt;b&gt;") && filled.contains("/tasks/7 &lt;b&gt;/edit"),
        "{filled}"
    );
    assert!(!filled.contains("__KRATE_PARAM"), "{filled}");

    let host = m.host_js.as_ref().expect("a bundle");
    let bundle = std::fs::read_to_string(app.dir.join(&host.bundle)).expect("the bundle");
    assert!(bundle.contains("secret of the host") && app.dir.join(&host.map).is_file());
    let ui = ui(&app.dir.join("dist"));
    assert!(
        ui.contains("src/lib/greet.host.greet"),
        "the stub calls the function"
    );
    assert!(!ui.contains("secret of the host"), "host code is in the UI");
    assert!(!app.dir.join("dist/.krate").exists());

    let icon = image::open(app.dir.join(&m.icon))
        .expect("the icon")
        .into_rgba8();
    assert_eq!(icon.dimensions(), (256, 256));
    assert_eq!(
        (icon.get_pixel(128, 5)[3], icon.get_pixel(128, 128)[3]),
        (0, 255)
    );

    let [count, run] = &m.workers[..] else {
        panic!("{:?}", m.workers);
    };
    assert_eq!(
        (&*count.runtime, &*count.entry),
        ("node", "host/workers/count.mjs")
    );
    assert_eq!(count.command, ["node", "--enable-source-maps", "{entry}"]);
    assert!(count.autostart);
    let script = std::fs::read_to_string(app.dir.join(&count.entry)).expect("the worker");
    assert!(script.contains("got:") && script.ends_with("//# sourceMappingURL=count.mjs.map\n"));
    assert!(app.dir.join("host/workers/count.mjs.map").is_file());
    assert_eq!(
        (&*run.runtime, &run.args[..]),
        ("exec", &["-v".to_owned()][..])
    );
    assert!(app.dir.join(&run.entry).is_file());
    assert_eq!(m.extensions, ["extensions/hello"]);
    assert!(app.dir.join("extensions/hello/js/a.js").is_file());

    // The next build leaves nothing of this one.
    let mut f = f;
    let native = f.config.native.as_mut().expect("a block");
    native.workers = Default::default();
    native.extensions.clear();
    native.icons = "../icon.png".into();
    let app = make(&f, &options).unwrap_or_else(|e| panic!("{e:#?}"));
    for gone in ["extensions", "host/workers", "icon.png"] {
        assert!(!app.dir.join(gone).exists(), "{gone}");
    }
    assert!(
        app.notes.iter().any(|n| n.contains("default icon")),
        "{:?}",
        app.notes
    );
}

#[test]
fn permissions_of_a_build_and_while_an_app_is_developed() {
    let Some(f) = project(|n| n.permissions = vec!["tray".into()]) else {
        return;
    };
    let mut options = Build::new(f.root(), "out dir");
    let errors = make(&f, &options).err().expect("dialog is not allowed");
    assert_eq!(places(&errors), ["KR7210 src/pages/index.tsx:3"]);
    options.develop = Some(Develop::default());
    let app = make(&f, &options).unwrap_or_else(|e| panic!("{e:#?}"));
    let m = read(&app);
    assert_eq!(m.permissions, ["tray"]);
    assert!(m.debug && !m.strict_permissions && app.needs.is_none());
    assert!(app.dir.ends_with("out dir/app"));
}

#[test]
fn devices_of_the_webview() {
    let Some(f) = project(|n| n.icons = String::new()) else {
        return;
    };
    f.write(
        "src/pages/index.tsx",
        "export default function Home() { return <button onClick={() => navigator.mediaDevices.getUserMedia({ video: true })}>Go</button>; }\n",
    );
    let app = make(&f, &Build::new(f.root(), "")).unwrap_or_else(|e| panic!("{e:#?}"));
    let m = read(&app);
    assert_eq!(m.permissions, ["media"]);
    assert_eq!(m.media.expect("a block").uses, ["camera"]);
    assert!(m.features.expect("a block").media);
    let warned: Vec<&str> = app.warnings.iter().map(|d| d.code.as_str()).collect();
    assert!(warned.contains(&"KR7290"), "{warned:?}");
}

#[test]
fn another_directory_is_not_written_over() {
    let Some(f) = project(|_| {}) else { return };
    f.write("app/notes.txt", "mine");
    let errors = make(&f, &Build::new(f.root(), ".")).err().expect("refused");
    assert!(
        errors[0].message.contains("is no app directory"),
        "{errors:?}"
    );
    assert!(f.root().join("app/notes.txt").is_file());
}

/// A build whose host code does not compile leaves a part of the app. The next
/// one goes on from there.
#[test]
fn a_build_after_one_that_failed() {
    use krate_native::rusthost::cargo_version;
    if let Err(why) = cargo_version(Path::new(".")) {
        assert!(std::env::var_os("KRATE_REQUIRE_E2E").is_none(), "{why}");
        return;
    }
    let Some(f) = project(|_| {}) else { return };
    let page = "import { one } from '../lib/one.rs';\nexport default () => <p onClick={() => one()}>a</p>;\n";
    f.write("src/pages/index.tsx", page);
    f.write("src/lib/one.rs", "pub fn one() -> u32 { nothing }\n");
    let options = Build::new(f.root(), "");
    let failed = make(&f, &options).err().expect("it does not compile");
    assert_eq!(failed[0].code.as_str(), "KR7263", "{failed:#?}");
    assert!(options.app().join("dist").is_dir() && !options.app().join("app.json").exists());
    f.write("src/lib/one.rs", "pub fn one() -> u32 { 1 }\n");
    let app = make(&f, &options).unwrap_or_else(|e| panic!("{e:#?}"));
    assert!(app.dir.join("app.json").is_file());
    let left = std::fs::read_dir(&app.dir).expect("the app").flatten();
    let hidden = left.filter(|e| e.file_name().to_string_lossy().starts_with('.'));
    assert_eq!(hidden.count(), 0, "nothing of the failed one is left");
}

#[test]
fn scripts_are_compiled_for_the_native_renderer_only() {
    for renderer in ["webview", "native"] {
        let Some(f) = project(|n| n.renderer = renderer.into()) else {
            return;
        };
        let app = make(&f, &Build::new(f.root(), "")).unwrap_or_else(|e| panic!("{e:#?}"));
        let scripts = std::fs::read_dir(app.dir.join("scripts"));
        let count = scripts.map_or(0, Iterator::count);
        assert_eq!(count > 0, renderer == "native", "{renderer}: {count}");
        // An app that is developed compiles nothing ahead.
        let build = Build {
            develop: Some(Develop::default()),
            ..Build::new(f.root(), "")
        };
        let app = make(&f, &build).unwrap_or_else(|e| panic!("{e:#?}"));
        assert!(!app.dir.join("scripts").exists(), "{renderer}");
    }
}
