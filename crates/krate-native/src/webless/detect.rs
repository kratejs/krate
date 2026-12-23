//! Reads one file for the uses that [`super`] tells of.

use std::sync::LazyLock;

use krate_diag::{Diagnostic, Severity};
use krate_native_proto::ids::sdk_ids;
use oxc_ast::AstKind;
use oxc_ast::ast::{
    Argument, BinaryOperator, Expression, ImportDeclarationSpecifier, JSXAttributeItem,
    JSXAttributeName, JSXAttributeValue, JSXElementName, JSXExpression, JSXOpeningElement,
    Statement, UnaryOperator,
};
use oxc_semantic::{NodeId, Semantic};
use oxc_span::{GetSpan, Span};
use regex::Regex;

use super::{ENGINE, MISSING};
use crate::project::{SourceFile, names_of};

const PACKAGE: &str = "@krate/app/";

/// Something a page may use and the renderer does not have.
struct Feature {
    /// Only a web engine has it.
    engine: bool,
    /// Starts the message.
    what: &'static str,
    /// The names that a check for it mentions.
    words: &'static [&'static str],
    hint: &'static str,
}

macro_rules! features {
    ($($name:ident: $engine:expr, $what:expr, $words:expr, $hint:expr;)*) => {
        $(static $name: Feature = Feature {
            engine: $engine, what: $what, words: &$words, hint: $hint,
        };)*
    };
}

features! {
    FOREIGN_FRAME: true, "a frame with another site", [],
        "open the site in the browser of the system with a link, or use the webview";
    WEBRTC: true, "WebRTC (RTCPeerConnection)", ["RTCPeerConnection", "webkitRTCPeerConnection"],
        "check for RTCPeerConnection first and offer something else, or use the webview";
    CAPTURE: true, "capture of camera, microphone or screen", ["mediaDevices", "getUserMedia", "getDisplayMedia"],
        "check for navigator.mediaDevices first, read files the user picks, or use the webview";
    LOCATION: true, "geolocation", ["geolocation"],
        "check `\"geolocation\" in navigator` first and ask the user for the place, or use the webview";
    DRM: true, "playback of protected (DRM) media", ["requestMediaKeySystemAccess"],
        "open the player in the browser of the system, or use the webview";
    PDF: true, "a PDF shown in the page", [],
        "link to the file or open it with the program of the system, or use the webview";
    PLUGIN: true, "a browser plugin", [],
        "replace the plugin with HTML, or use the webview";
    PRINT: true, "printing (window.print)", ["print"],
        "export a file for the user to print, or use the webview";
    SDK_ENGINE: true, "", ["supports"],
        "guard it with supports(), remove it, or use the webview";

    CANVAS: false, "drawing on a canvas (getContext(\"2d\") returns null)", ["getContext"],
        "draw with SVG or HTML, or use the webview";
    WEBGL: false, "WebGL (getContext() returns null)", ["getContext"],
        "handle the null and show something else, or use the webview";
    WEBGPU: false, "WebGPU (navigator.gpu)", ["gpu"],
        "check `navigator.gpu` first and show something else, or use the webview";
    PLAYBACK: false, "playing video or audio", ["HTMLMediaElement", "canPlayType"],
        "open the file with the program of the system, or use the webview";
    WEB_AUDIO: false, "Web Audio (AudioContext)", ["AudioContext", "webkitAudioContext", "OfflineAudioContext"],
        "check for AudioContext first, or use the webview";
    FRAME: false, "a frame (it stays empty)", [],
        "put the content into the page, or use the webview";
    EMBED: false, "an <embed> or <object> (it stays empty)", [],
        "show pictures with <img>, or use the webview";
    SERVICE_WORKER: false, "a service worker", ["serviceWorker"],
        "check `\"serviceWorker\" in navigator` first; the files of an app are local already";
    WORKER: false, "a worker in a page", ["Worker", "SharedWorker"],
        "run the work in host code or a Krate worker, or use the webview";
    WEB_SOCKET: false, "WebSocket in a page", ["WebSocket"],
        "open the socket in host code and pass the messages with a host signal, or use the webview";
    EVENT_SOURCE: false, "EventSource in a page", ["EventSource"],
        "stream from host code, or use the webview";
    OUTSIDE: false, "fetch of another site (a page reaches the app only)", [],
        "make the request in host code";
    INDEXED_DB: false, "IndexedDB", ["indexedDB"],
        "use @krate/app/kv or db, or localStorage";
    WASM: false, "WebAssembly in a page", ["WebAssembly"],
        "check for WebAssembly first, move the work into host code, or use the webview";
    INTL: false, "Intl in a page", ["Intl"],
        "format in host code or by hand, or use the webview";
    SUBTLE: false, "crypto.subtle", ["subtle"],
        "do the cryptography in host code";
    CUSTOM_ELEMENTS: false, "a custom element", ["customElements"],
        "use a component of Krate, or use the webview";
    SHADOW: false, "shadow DOM (attachShadow)", ["attachShadow"],
        "render into the element itself, or use the webview";
    WEB_NOTIFICATION: false, "the Notification of the web", ["Notification"],
        "use notify of @krate/app";
    FULLSCREEN: false, "element.requestFullscreen", ["requestFullscreen"],
        "set the window to full screen with @krate/app/window";
    DRAWING_LIBRARY: false, "a canvas, which the native renderer does not draw yet", [],
        "draw with SVG or HTML, or use the webview";
}

/// How sure it is that the app handles a missing feature itself.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Guard {
    No,
    /// It may.
    Maybe,
    /// It checks first.
    Yes,
}

struct Use {
    feature: &'static Feature,
    /// Instead of `feature.what`.
    name: String,
    at: u32,
    guard: Guard,
}

struct Scan<'a, 's> {
    names: &'s Semantic<'a>,
    text: &'s str,
    found: Vec<Use>,
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// Whether a text names one of the words, and not inside of another name.
fn mentions(text: &str, words: &[&str]) -> bool {
    words.iter().any(|w| {
        text.match_indices(w).any(|(at, _)| {
            !text[..at].ends_with(is_word) && !text[at + w.len()..].starts_with(is_word)
        })
    })
}

/// The names of a chain such as `navigator.mediaDevices.getUserMedia`, without
/// `window` and its other names, when it starts at a global. The flag says that
/// a step of it is optional.
fn chain(names: &Semantic<'_>, expr: &Expression<'_>) -> Option<(Vec<String>, bool)> {
    let mut parts = Vec::new();
    let mut optional = false;
    let mut at = expr.get_inner_expression();
    loop {
        match at {
            Expression::Identifier(i) => {
                let id = i.reference_id.get()?;
                if names.scoping().get_reference(id).symbol_id().is_some() {
                    return None;
                }
                parts.push(i.name.to_string());
                break;
            }
            Expression::StaticMemberExpression(m) => {
                optional |= m.optional;
                parts.push(m.property.name.to_string());
                at = m.object.get_inner_expression();
            }
            _ => return None,
        }
    }
    parts.reverse();
    while parts.len() > 1 && ["window", "self", "globalThis"].contains(&&*parts[0]) {
        parts.remove(0);
    }
    Some((parts, optional))
}

fn first_text<'a>(args: &'a [Argument<'a>]) -> Option<&'a str> {
    match args.first()? {
        Argument::StringLiteral(s) => s.value.as_str(),
        Argument::TemplateLiteral(t) if t.expressions.is_empty() => {
            t.quasis.first()?.value.cooked.as_ref()?.as_str()
        }
        _ => None,
    }
}

/// Whether an address leads away from the app.
fn foreign(url: &str) -> bool {
    let url = url.trim().to_ascii_lowercase();
    let rest = ["http://", "https://", "//"]
        .iter()
        .find_map(|p| url.strip_prefix(p));
    rest.is_some_and(|r| {
        let host = r.split(['/', '?', '#', ':']).next().unwrap_or_default();
        !["app.localhost", "app"].contains(&host)
    })
}

impl<'a> Scan<'a, '_> {
    fn source(&self, span: Span) -> &str {
        span.source_text(self.text)
    }

    /// Whether what stands at `node` runs only after a check for the words.
    fn guard(&self, node: NodeId, words: &[&str]) -> Guard {
        let nodes = self.names.nodes();
        let (mut at, mut guard) = (node, Guard::No);
        loop {
            let parent = nodes.parent_id(at);
            if parent == at {
                break;
            }
            let child = nodes.kind(at).span();
            let checks = |test: Span| mentions(self.source(test), words);
            match nodes.kind(parent) {
                AstKind::IfStatement(s) if checks(s.test.span()) => return Guard::Yes,
                AstKind::ConditionalExpression(s) if checks(s.test.span()) => return Guard::Yes,
                AstKind::LogicalExpression(e) if checks(e.left.span()) => return Guard::Yes,
                AstKind::TryStatement(t) if t.block.span == child && t.handler.is_some() => {
                    guard = Guard::Maybe;
                }
                AstKind::FunctionBody(b) if self.returns_early(&b.statements, child, words) => {
                    return Guard::Yes;
                }
                AstKind::BlockStatement(b) if self.returns_early(&b.body, child, words) => {
                    return Guard::Yes;
                }
                _ => {}
            }
            at = parent;
        }
        guard
    }

    /// `if (!navigator.share) return;` before the statement at `child`.
    fn returns_early(&self, body: &[Statement<'_>], child: Span, words: &[&str]) -> bool {
        let leaves = |s: &Statement<'_>| match s {
            Statement::ReturnStatement(_) | Statement::ThrowStatement(_) => true,
            Statement::BlockStatement(b) => matches!(
                b.body.last(),
                Some(Statement::ReturnStatement(_) | Statement::ThrowStatement(_))
            ),
            _ => false,
        };
        body.iter()
            .take_while(|s| s.span().start < child.start)
            .any(|s| match s {
                Statement::IfStatement(s) => {
                    leaves(&s.consequent) && mentions(self.source(s.test.span()), words)
                }
                _ => false,
            })
    }

    /// Whether the file asks for the words at any place, such as in a constant
    /// that is tested later.
    fn asks_somewhere(&self, words: &[&str]) -> bool {
        self.names.nodes().iter().any(|n| match n.kind() {
            AstKind::BinaryExpression(e) => {
                e.operator == BinaryOperator::In && mentions(self.source(e.left.span()), words)
            }
            AstKind::UnaryExpression(e) => {
                matches!(
                    e.operator,
                    UnaryOperator::Typeof | UnaryOperator::LogicalNot
                ) && mentions(self.source(e.argument.span()), words)
            }
            AstKind::IfStatement(s) => mentions(self.source(s.test.span()), words),
            _ => false,
        })
    }

    fn add(&mut self, node: NodeId, feature: &'static Feature, optional: bool) {
        let at = self.names.nodes().kind(node).span().start;
        self.add_named(node, feature, String::new(), at, optional);
    }

    fn add_named(
        &mut self,
        node: NodeId,
        feature: &'static Feature,
        name: String,
        at: u32,
        optional: bool,
    ) {
        let mut guard = if optional {
            Guard::Yes
        } else {
            self.guard(node, feature.words)
        };
        if guard == Guard::No && self.asks_somewhere(feature.words) {
            guard = Guard::Maybe;
        }
        self.found.push(Use {
            feature,
            name,
            at,
            guard,
        });
    }

    fn constructed(&mut self, node: NodeId, callee: &Expression<'a>) {
        let Some((parts, _)) = chain(self.names, callee) else {
            return;
        };
        let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
        let feature = match parts[..] {
            ["RTCPeerConnection" | "webkitRTCPeerConnection"] => &WEBRTC,
            ["AudioContext" | "webkitAudioContext" | "OfflineAudioContext"] => &WEB_AUDIO,
            ["Audio"] => &PLAYBACK,
            ["Worker" | "SharedWorker"] => &WORKER,
            ["WebSocket"] => &WEB_SOCKET,
            ["EventSource"] => &EVENT_SOURCE,
            ["Notification"] => &WEB_NOTIFICATION,
            ["Intl", _] => &INTL,
            ["WebAssembly", _] => &WASM,
            _ => return,
        };
        self.add(node, feature, false);
    }

    fn called(&mut self, node: NodeId, callee: &Expression<'a>, args: &[Argument<'a>]) {
        // Methods of any object.
        if let Expression::StaticMemberExpression(m) = callee.get_inner_expression() {
            let feature = match m.property.name.as_str() {
                "getContext" => match first_text(args) {
                    Some("2d" | "bitmaprenderer") => Some(&CANVAS),
                    Some("webgl" | "webgl2" | "experimental-webgl") => Some(&WEBGL),
                    Some("webgpu") => Some(&WEBGPU),
                    _ => None,
                },
                "attachShadow" => Some(&SHADOW),
                "requestFullscreen" => Some(&FULLSCREEN),
                _ => None,
            };
            if let Some(feature) = feature {
                return self.add(node, feature, m.optional);
            }
        }
        let Some((parts, optional)) = chain(self.names, callee) else {
            return;
        };
        let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
        let feature = match parts[..] {
            [
                "navigator",
                "mediaDevices",
                "getUserMedia" | "getDisplayMedia",
            ]
            | ["navigator", "getUserMedia"] => &CAPTURE,
            [
                "navigator",
                "geolocation",
                "getCurrentPosition" | "watchPosition",
            ] => &LOCATION,
            ["navigator", "requestMediaKeySystemAccess"] => &DRM,
            ["navigator", "serviceWorker", "register"] => &SERVICE_WORKER,
            ["navigator", "gpu", "requestAdapter"] => &WEBGPU,
            ["print"] => &PRINT,
            ["indexedDB", "open"] => &INDEXED_DB,
            ["WebAssembly", _] => &WASM,
            ["Intl", ..] => &INTL,
            ["crypto", "subtle", _] => &SUBTLE,
            ["customElements", "define"] => &CUSTOM_ELEMENTS,
            ["Notification", "requestPermission"] => &WEB_NOTIFICATION,
            ["fetch"] if first_text(args).is_some_and(foreign) => &OUTSIDE,
            ["document", "createElement"] => match first_text(args) {
                Some("iframe") => &FRAME,
                Some("video" | "audio") => &PLAYBACK,
                Some("embed" | "object") => &EMBED,
                _ => return,
            },
            _ => return,
        };
        self.add(node, feature, optional);
    }

    fn element(&mut self, node: NodeId, element: &JSXOpeningElement<'a>) {
        let JSXElementName::Identifier(name) = &element.name else {
            return;
        };
        let tag = name.name.as_str();
        if !matches!(tag, "iframe" | "embed" | "object" | "video" | "audio") {
            return;
        }
        // The literal text of an attribute.
        let attribute = |wanted: &str| {
            element.attributes.iter().find_map(|a| {
                let JSXAttributeItem::Attribute(a) = a else {
                    return None;
                };
                let JSXAttributeName::Identifier(n) = &a.name else {
                    return None;
                };
                if n.name != wanted {
                    return None;
                }
                match a.value.as_ref()? {
                    JSXAttributeValue::StringLiteral(s) => s.value.as_str(),
                    JSXAttributeValue::ExpressionContainer(c) => match &c.expression {
                        JSXExpression::StringLiteral(s) => s.value.as_str(),
                        _ => None,
                    },
                    _ => None,
                }
            })
        };
        let feature = match tag {
            "video" | "audio" => &PLAYBACK,
            _ => {
                let source = attribute("src").or_else(|| attribute("data"));
                let source = source.unwrap_or_default().to_ascii_lowercase();
                let kind = attribute("type").unwrap_or_default().to_ascii_lowercase();
                let path = source.split(['?', '#']).next().unwrap_or_default();
                if kind == "application/pdf" || path.ends_with(".pdf") {
                    &PDF
                } else if tag == "iframe" {
                    if foreign(&source) {
                        &FOREIGN_FRAME
                    } else {
                        &FRAME
                    }
                } else if kind.starts_with("application/x-") {
                    &PLUGIN
                } else {
                    &EMBED
                }
            }
        };
        self.add(node, feature, false);
    }

    /// Uses of `@krate/app`, at the calls and not at the import.
    fn imports(&mut self, node: NodeId) {
        let AstKind::ImportDeclaration(d) = self.names.nodes().kind(node) else {
            return;
        };
        if d.import_kind.is_type() {
            return;
        }
        let Some(from) = d.source.value.as_str() else {
            return;
        };
        if drawing_library(from) {
            let name = format!("`{from}` draws on {}", DRAWING_LIBRARY.what);
            return self.add_named(node, &DRAWING_LIBRARY, name, d.span.start, false);
        }
        let Some(module) = from.strip_prefix(PACKAGE) else {
            return;
        };
        for specifier in d.specifiers.iter().flatten() {
            match specifier {
                ImportDeclarationSpecifier::ImportSpecifier(s) if !s.import_kind.is_type() => {
                    let export = s.imported.name();
                    let Some(symbol) = s.local.symbol_id.get() else {
                        continue;
                    };
                    self.sdk(module, export.as_str(), symbol, false);
                }
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(s) => {
                    if let Some(symbol) = s.local.symbol_id.get() {
                        self.sdk(module, "", symbol, true);
                    }
                }
                _ => {}
            }
        }
    }

    fn sdk(&mut self, module: &str, export: &str, symbol: oxc_semantic::SymbolId, whole: bool) {
        let names = self.names;
        let references: Vec<NodeId> = names
            .scoping()
            .get_resolved_references(symbol)
            .filter(|r| !r.is_type())
            .map(|r| r.node_id())
            .collect();
        for node in references {
            let export = if whole {
                match names.nodes().parent_kind(node) {
                    AstKind::StaticMemberExpression(m) => m.property.name.to_string(),
                    _ => continue,
                }
            } else {
                export.to_owned()
            };
            let Some((lack, why)) = sdk(module, &export) else {
                continue;
            };
            let (feature, name) = match lack {
                Lack::Engine => (
                    &SDK_ENGINE,
                    format!("{export} of {PACKAGE}{module}: {why}; the native renderer has none"),
                ),
                Lack::Quiet => (
                    &SDK_QUIET,
                    format!("{export} of {PACKAGE}{module}: {why}; nothing comes of it here"),
                ),
                Lack::Unwritten => (
                    &SDK_MISSING,
                    format!(
                        "{export} of {PACKAGE}{module} is not in the native renderer yet: {why}"
                    ),
                ),
            };
            let at = names.nodes().kind(node).span().start;
            self.add_named(node, feature, name, at, false);
        }
    }
}

static SDK_MISSING: Feature = Feature {
    engine: false,
    what: "",
    words: &["supports"],
    hint: "guard it with supports(), or use the webview",
};

/// Calls that answer, about something that never happens without an engine.
static SDK_QUIET: Feature = Feature {
    engine: true,
    what: "",
    words: &["supports"],
    hint: "remove it, or use the webview",
};

/// What a call of `@krate/app` lacks.
#[derive(Clone, Copy)]
enum Lack {
    /// It answers `unsupported`.
    Engine,
    /// It answers, to no effect.
    Quiet,
    Unwritten,
}

fn drawing_library(name: &str) -> bool {
    const ALL: [&str; 9] = [
        "three",
        "@react-three/fiber",
        "@krate/three",
        "@krate/3d",
        "@krate/konva",
        "konva",
        "pixi.js",
        "@babylonjs/core",
        "chart.js",
    ];
    ALL.iter()
        .any(|l| name == *l || name.strip_prefix(l).is_some_and(|r| r.starts_with('/')))
}

/// Why an export of `@krate/app` does not work here.
fn sdk(module: &str, export: &str) -> Option<(Lack, &'static str)> {
    let (lack, why) = match module {
        // These tell what there is, which the app may ask anywhere.
        "remote" if export == "capabilities" => return None,
        "extension" if export == "declaredExtensions" => return None,
        "automation" if export == "automationEndpoint" => return None,
        "remote" => (Lack::Engine, "remote content is shown by a web engine"),
        "extension" => (
            Lack::Engine,
            "browser extensions are loaded by a web engine",
        ),
        "cookies" => (Lack::Engine, "cookies and site data belong to a web engine"),
        "automation" => (
            Lack::Engine,
            "the automation endpoint is the DevTools protocol of a web engine",
        ),
        "page" if matches!(export, "print" | "printToPdf") => (
            Lack::Engine,
            "printing and PDF output are done by a web engine",
        ),
        "downloads" => (Lack::Quiet, "downloads are those of a web engine"),
        "media" => (
            Lack::Quiet,
            "camera, microphone and screen prompts are those of a web engine",
        ),
        "crash" if export == "setCrashAutoReload" => {
            return Some((Lack::Unwritten, "there is no webview process to reload"));
        }
        _ => return None,
    };
    // Only what calls the shell: types and helpers of a module do not.
    let reached = |i: &&krate_native_proto::ids::SdkId| {
        i.module == module && i.exports.iter().any(|e| e == export)
    };
    sdk_ids().iter().find(reached).map(|_| (lack, why))
}

fn diagnostic(f: &SourceFile, found: &Use) -> Diagnostic {
    let feature = found.feature;
    let (code, tail) = if feature.engine {
        (
            ENGINE,
            " needs a web engine, which the native renderer does not have",
        )
    } else {
        (MISSING, " is not in the native renderer yet")
    };
    let message = if found.name.is_empty() {
        format!("{}{tail}", feature.what)
    } else {
        found.name.clone()
    };
    let mut d = f.at(found.at, code, message, feature.hint);
    let quiet = std::ptr::eq(feature, &SDK_QUIET);
    if !feature.engine || quiet || found.guard != Guard::No {
        d.severity = Severity::Warning;
    }
    d
}

/// What one script uses: each thing once, where it is surest.
pub fn script(f: &SourceFile, host: bool) -> Vec<Diagnostic> {
    f.parsed(|parsed, tiers| {
        if parsed.has_errors() {
            // The build tells of them.
            return Vec::new();
        }
        let text = tiers.map_or(&*f.text, |t| &*t.source);
        let names = names_of(parsed.program);
        let mut scan = Scan {
            names: &names,
            text,
            found: Vec::new(),
        };
        let all: Vec<(NodeId, AstKind<'_>)> = names
            .nodes()
            .iter_enumerated()
            .map(|(id, n)| (id, n.kind()))
            .collect();
        for (node, kind) in all {
            match kind {
                AstKind::ImportDeclaration(_) => scan.imports(node),
                _ if host => {}
                AstKind::NewExpression(e) => scan.constructed(node, &e.callee),
                AstKind::CallExpression(e) => scan.called(node, &e.callee, &e.arguments),
                AstKind::JSXOpeningElement(e) => scan.element(node, e),
                _ => {}
            }
        }
        scan.found.retain(|u| u.guard != Guard::Yes);
        // The surest first, so that it is the one that is kept.
        scan.found.sort_by_key(|u| (u.guard, u.at));
        let mut told: Vec<(*const Feature, String)> = Vec::new();
        scan.found.retain(|u| {
            let key = (std::ptr::from_ref(u.feature), u.name.clone());
            let new = !told.contains(&key);
            told.push(key);
            new
        });
        scan.found.iter().map(|u| diagnostic(f, u)).collect()
    })
}

/// Go host code reaches an area of the SDK by importing its package.
pub fn go(f: &SourceFile) -> Vec<Diagnostic> {
    static IMPORT: LazyLock<Regex> = LazyLock::new(|| {
        let areas = "remote|extension|cookies|downloads|automation|media";
        Regex::new(&format!(
            r#"(?m)^\s*(?:import\s+)?(?:[\w.]+\s+)?"(?:[\w./-]+/)?krate[\w./-]*/sdk/({areas})""#
        ))
        .expect("a valid pattern")
    });
    let each = IMPORT.captures_iter(&f.text).filter_map(|c| c.get(1));
    each.map(|area| {
        let message = format!(
            "the Go package sdk/{}: that area needs a web engine, which the native renderer does not have",
            area.as_str()
        );
        let line = 1 + f.text[..area.start()].matches('\n').count();
        let mut d = f.at_line(line, ENGINE, message, "remove the use, or use the webview");
        d.severity = Severity::Warning;
        d
    })
    .collect()
}
