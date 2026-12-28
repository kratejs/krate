//! What the build says of uses that the native renderer cannot serve.

use krate_config::native::NativeConfig;
use krate_diag::Diagnostic;
use krate_native::app::Build;
use krate_native::placement::analyze;
use krate_native::webless;

use crate::common::{Files, files, places};

fn native() -> NativeConfig {
    NativeConfig {
        renderer: "native".into(),
        ..NativeConfig::default()
    }
}

fn check(f: &Files, native: &NativeConfig) -> Vec<Diagnostic> {
    let project = f.project();
    webless::check(&project, native, &analyze(&project), "linux")
}

/// The errors and the warnings of one page.
fn page(source: &str) -> (Vec<String>, Vec<String>) {
    let f = files(&[("src/pages/a.tsx", source)]);
    let (warnings, errors): (Vec<_>, Vec<_>) = check(&f, &native())
        .into_iter()
        .partition(Diagnostic::is_warning);
    (places(&errors), places(&warnings))
}

#[test]
fn what_needs_a_web_engine_is_an_error_at_its_line() {
    for source in [
        "export default () => { const go = () =>\n new RTCPeerConnection(); return <p onClick={go} /> }",
        "export function f() {\n navigator.mediaDevices.getUserMedia({ video: true }) }",
        "export function f() {\n window.navigator.geolocation.getCurrentPosition(g) }",
        "export function f() {\n navigator.requestMediaKeySystemAccess('x', []) }",
        "export function f() {\n window.print() }",
        "export default () =>\n <iframe src=\"https://example.com/a\" />",
        "export default () =>\n <embed src=\"/doc.pdf?v=2\" />",
        "export default () =>\n <object type=\"application/x-shockwave-flash\" data=\"/a.swf\" />",
        "import { listExtensions } from '@krate/app/extension'\nexport function f() { listExtensions() }",
        "import * as page from '@krate/app/page'\nexport function f() { page.printToPdf() }",
    ] {
        let (errors, warnings) = page(source);
        assert_eq!(
            errors,
            ["KR7320 src/pages/a.tsx:2"],
            "{source} {warnings:?}"
        );
    }
}

#[test]
fn what_is_not_written_yet_is_a_warning() {
    for source in [
        "export function f(c) {\n c.getContext('2d') }",
        "export function f(c) {\n c.getContext(\"webgl2\") }",
        "export default () =>\n <video src=\"/a.mp4\" />",
        "export default () =>\n <iframe src={url} />",
        "export function f() {\n new WebSocket('wss://x') }",
        "export function f() {\n new Intl.NumberFormat('de') }",
        "export function f() {\n crypto.subtle.digest('SHA-256', d) }",
        "export function f() {\n navigator.serviceWorker.register('/sw.js') }",
        "export function f() {\n fetch('https://api.example.com/x') }",
        "export default 1\nimport * as THREE from 'three'",
    ] {
        let (errors, warnings) = page(source);
        assert_eq!(errors, [""; 0], "{source}");
        assert_eq!(warnings, ["KR7321 src/pages/a.tsx:2"], "{source}");
    }
}

/// Calls that answer are no error, and those that ask what there is are nothing.
#[test]
fn calls_of_the_sdk_that_answer() {
    let (errors, warnings) =
        page("import { getPolicy } from '@krate/app/media'\nexport function f() { getPolicy() }");
    assert_eq!(
        (errors.len(), warnings),
        (0, vec!["KR7320 src/pages/a.tsx:2".into()])
    );
    let (errors, warnings) = page(
        "import { automationEndpoint } from '@krate/app/automation'\nimport { capabilities } from '@krate/app/remote'\nexport function f() { automationEndpoint(); capabilities() }",
    );
    assert_eq!((errors.len(), warnings.len()), (0, 0));
}

#[test]
fn a_check_for_a_feature_is_not_a_use_of_it() {
    for source in [
        "export const has = 'serviceWorker' in navigator",
        "export const has = !!navigator.geolocation && typeof RTCPeerConnection !== 'undefined'",
        "export function f() { if ('serviceWorker' in navigator) navigator.serviceWorker.register('/s') }",
        "export function f() { if (navigator.geolocation) { navigator.geolocation.getCurrentPosition(g) } }",
        "export function f() { return typeof RTCPeerConnection === 'function' ? new RTCPeerConnection() : null }",
        "export function f() { window.RTCPeerConnection && new RTCPeerConnection() }",
        "export function f() { if (!navigator.geolocation) return; navigator.geolocation.watchPosition(g) }",
        "export function f() { navigator.serviceWorker?.register('/s') }",
        "import { supports } from '@krate/app'\nimport { get } from '@krate/app/cookies'\nexport function f() { if (supports('cookies.get')) get('a') }",
        // Names of the module itself, comments and text are nothing of the web.
        "class RTCPeerConnection {}\nexport const a = new RTCPeerConnection()",
        "export function print() {}\nprint()",
        "// new WebSocket(x)\nexport const a = 'getContext(\"webgl\") <video>'",
        "import type { Cookie } from '@krate/app/cookies'\nexport const a: Cookie = b",
        "export function f() { fetch('/api/x'); fetch('https://app.localhost/x') }",
        "import { get } from '@krate/app/cookies'\nexport function f() { get('a', 'https://a.test/') }",
        "import { configure } from '@krate/app/downloads'\nexport function f() { configure({}) }",
    ] {
        let (errors, warnings) = page(source);
        assert_eq!((errors, warnings), (vec![], vec![]), "{source}");
    }
}

#[test]
fn where_the_check_cannot_be_followed_it_is_a_warning() {
    for source in [
        "export function f() { try {\n new RTCPeerConnection() } catch {} }",
        "const able = 'geolocation' in navigator\nexport function f() { able; navigator.geolocation.getCurrentPosition(g) }",
    ] {
        let (errors, warnings) = page(source);
        assert_eq!(errors, [""; 0], "{source}");
        assert_eq!(warnings, ["KR7320 src/pages/a.tsx:2"], "{source}");
    }
}

#[test]
fn host_code_tests_and_the_config() {
    let f = files(&[
        (
            "src/lib/a.host.ts",
            "export async function f() { new WebSocket('wss://x') }",
        ),
        ("src/pages/a.test.tsx", "new RTCPeerConnection()"),
        (
            "src/lib/a.go",
            "package lib\nimport (\n\t\"github.com/kratejs/krate/packages/native/sdk/extension\"\n)\n",
        ),
    ]);
    let mut config = native();
    assert_eq!(places(&check(&f, &config)), ["KR7320 src/lib/a.go:3"]);
    config.extensions = vec!["ext".into()];
    config.window.transparent = true;
    let all = check(&f, &config);
    assert_eq!(
        places(&all)[..2],
        ["KR7320 krate.config.ts:1", "KR7321 krate.config.ts:1"]
    );
    assert!(!all[0].is_warning());
    // The other systems draw a transparent window.
    for os in ["darwin", "windows"] {
        let project = f.project();
        let found = webless::check(&project, &config, &analyze(&project), os);
        assert_eq!(
            places(&found),
            ["KR7320 krate.config.ts:1", "KR7320 src/lib/a.go:3"],
            "{os}"
        );
    }
    assert!(webless::wanted(&config) && !webless::wanted(&NativeConfig::default()));
}

/// For a use that is handled where this cannot see it, such as by the `catch` of
/// a helper.
#[test]
fn a_listed_code_stops_no_build() {
    let f = files(&[(
        "src/pages/a.tsx",
        "export function f(c) { c.getContext('2d') }\nexport function g() { window.print() }",
    )]);
    let mut config = native();
    config.lean.ignore = vec!["kr7320".into(), "KR7321".into()];
    let all = check(&f, &config);
    assert_eq!(places(&all), ["KR7320 src/pages/a.tsx:2"]);
    assert!(all[0].is_warning());
}

#[test]
fn printing_stops_the_build_before_there_is_an_app() {
    let f = files(&[(
        "src/pages/index.tsx",
        include_str!("data/webless/print.tsx"),
    )])
    .with(|c| c.native = Some(native()));
    let options = Build::new(f.root(), "");
    let errors = crate::app::make(&f, &options)
        .err()
        .expect("the native renderer cannot print");
    assert_eq!(places(&errors), ["KR7320 src/pages/index.tsx:2"]);
    assert!(!errors[0].is_warning() && errors[0].hint.contains("export"));
    assert!(!options.app().exists());
}

/// The scan covers the app's scripts. The packaged boot page and the drawing
/// library also run in scripts/native-runtime.mjs, outside the scanner.
#[test]
fn canvas_warns_and_the_guarded_export_and_boot_page_ship() {
    let boot = include_str!("data/webless/public/boot.html");
    let f = files(&[
        ("package.json", r#"{"name":"sales","type":"module"}"#),
        (
            "src/pages/index.tsx",
            include_str!("data/webless/src/pages/index.tsx"),
        ),
        (
            "src/pages/log.tsx",
            include_str!("data/webless/src/pages/log.tsx"),
        ),
        (
            "src/input.ts",
            "export const ungranted = 'unused', blocked = 'unused';",
        ),
        ("src/export.ts", include_str!("data/webless/src/export.ts")),
        ("src/access.ts", include_str!("data/webless/src/access.ts")),
        ("src/chart.ts", include_str!("data/webless/src/chart.ts")),
        ("public/boot.html", boot),
        (
            "node_modules/local-plot/package.json",
            r#"{"name":"local-plot","type":"module","main":"index.js"}"#,
        ),
        (
            "node_modules/local-plot/index.js",
            include_str!("data/webless/dependency.js"),
        ),
    ])
    .with(|c| c.native = Some(native()));
    let warnings = check(&f, &native());
    assert_eq!(places(&warnings), ["KR7321 src/chart.ts:2"]);
    assert!(warnings[0].is_warning() && warnings[0].hint.contains("HTML"));

    let Some(f) = crate::app::with_packages(f) else {
        return;
    };
    let mut options = Build::new(f.root(), "");
    options.pages_only = true;
    let app = crate::app::make(&f, &options).unwrap_or_else(|e| panic!("{e:#?}"));
    let found: Vec<_> = app
        .warnings
        .into_iter()
        .filter(|d| matches!(d.code.as_str(), webless::ENGINE | webless::MISSING))
        .collect();
    assert_eq!(places(&found), ["KR7321 src/chart.ts:2"]);
    assert!(found[0].is_warning());
    assert_eq!(
        std::fs::read_to_string(app.dir.join("dist/boot.html")).expect("HTML"),
        boot
    );
    let js = crate::app::ui(&app.dir.join("dist/assets"));
    for text in ["Sales by month", "webgl", "report.txt"] {
        assert!(js.contains(text), "the bundled page is missing {text}");
    }
}
