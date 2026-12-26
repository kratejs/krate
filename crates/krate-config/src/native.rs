//! The `native` block (desktop target) and its validation, from Go's
//! internal/config/native.go and the chrome rules of platform/caps.

use std::sync::LazyLock;

use regex::Regex;

use crate::gotype::{Dec, DecodeError, GoMap, GoType, Ty, unmarshal};
use crate::json::{Json, go_quote};
use crate::model::Config;
use crate::{go_struct, go_struct_impl};

go_struct! {
    pub struct NativeConfig as "config.NativeConfig" {
        pub app_id: String => "appId", omitempty;
        pub product_name: String => "productName", omitempty;
        pub version: String => "version", omitempty;
        pub platforms: Vec<String> => "platforms", omitempty;
        pub icons: String => "icons", omitempty;
        pub window: NativeWindow => "window", omitempty;
        pub permissions: Vec<String> => "permissions", omitempty;
        pub deep_links: Vec<String> => "deepLinks", omitempty;
        pub file_associations: Vec<NativeFileAssociation> => "fileAssociations", omitempty;
        pub host: NativeHost => "host", omitempty;
        pub experimental: NativeExperimental => "experimental", omitempty;
        pub release: NativeRelease => "release", omitempty;
        pub bundle: NativeBundle => "bundle", omitempty;
        pub updater: Option<NativeUpdater> => "updater", omitempty;
        pub plugins: Vec<String> => "plugins", omitempty;
        pub memory: String => "memory", omitempty;
        pub renderer: String => "renderer", omitempty;
        pub renderer_window: String => "rendererWindow", omitempty;
        pub scripts: NativeScripts => "scripts", omitempty;
        pub features: NativeFeatures => "features", omitempty;
        pub media: NativeMedia => "media", omitempty;
        pub view_transitions: String => "viewTransitions", omitempty;
        pub lean: NativeLean => "lean", omitempty;
        pub debug: bool => "debug", omitempty;
        pub workers: GoMap<NativeWorker> => "workers", omitempty;
        pub extensions: Vec<String> => "extensions", omitempty;
        pub automation: Option<NativeAutomation> => "automation", omitempty;
    }
}
go_struct_impl!(NativeConfig);

go_struct! {
    pub struct NativeWorker as "config.NativeWorker" {
        pub entry: String => "entry", omitempty;
        pub go: String => "go", omitempty;
        pub exec: String => "exec", omitempty;
        pub runtime: String => "runtime", omitempty;
        pub args: Vec<String> => "args", omitempty;
        pub permissions: Vec<String> => "permissions", omitempty;
        pub restart: Option<NativeWorkerRestart> => "restart", omitempty;
        pub autostart: bool => "autostart", omitempty;
    }
}
go_struct_impl!(NativeWorker);

go_struct! {
    pub struct NativeWorkerRestart as "config.NativeWorkerRestart" {
        pub policy: String => "policy", omitempty;
        pub max: i64 => "max", omitempty;
        pub backoff_ms: i64 => "backoffMs", omitempty;
    }
}
go_struct_impl!(NativeWorkerRestart);

go_struct! {
    pub struct NativeAutomation as "config.NativeAutomation" {
        pub port: i64 => "port", omitempty;
    }
}
go_struct_impl!(NativeAutomation);

go_struct! {
    pub struct NativeFileAssociation as "config.NativeFileAssociation" {
        pub ext: crate::gotype::NilVec<String> => "ext";
        pub name: String => "name", omitempty;
        pub mime: String => "mime", omitempty;
        pub role: String => "role", omitempty;
        pub icon: String => "icon", omitempty;
    }
}
go_struct_impl!(NativeFileAssociation);

go_struct! {
    pub struct NativeLean as "config.NativeLean" {
        pub data_uri_kb: i64 => "dataUriKb", omitempty;
        pub image_ratio: f64 => "imageRatio", omitempty;
        pub list_items: i64 => "listItems", omitempty;
        pub ignore: Vec<String> => "ignore", omitempty;
    }
}
go_struct_impl!(NativeLean);

go_struct! {
    /// How the page scripts run with `renderer: "native"`.
    pub struct NativeScripts as "config.NativeScripts" {
        pub compile: String => "compile", omitempty;
        /// In KiB.
        pub max_size: i64 => "maxSize", omitempty;
        /// By the name of the script without its hash.
        pub overrides: GoMap<String> => "overrides", omitempty;
    }
}
go_struct_impl!(NativeScripts);

go_struct! {
    pub struct NativeMedia as "config.NativeMedia" {
        pub camera: String => "camera", omitempty;
        pub microphone: String => "microphone", omitempty;
        pub screen: String => "screen", omitempty;
        pub location: String => "location", omitempty;
        pub notifications: String => "notifications", omitempty;
        pub clipboard_read: String => "clipboardRead", omitempty;
        pub remember: Option<bool> => "remember", omitempty;
        pub usage: NativeMediaUsage => "usage", omitempty;
    }
}
go_struct_impl!(NativeMedia);

go_struct! {
    pub struct NativeMediaUsage as "config.NativeMediaUsage" {
        pub camera: String => "camera", omitempty;
        pub microphone: String => "microphone", omitempty;
        pub location: String => "location", omitempty;
        pub screen_capture: String => "screenCapture", omitempty;
    }
}
go_struct_impl!(NativeMediaUsage);

go_struct! {
    pub struct NativeFeatures as "config.NativeFeatures" {
        pub media: Option<bool> => "media", omitempty;
        pub web_audio: Option<bool> => "webaudio", omitempty;
        pub web_gl: Option<bool> => "webgl", omitempty;
        pub web_rtc: Option<bool> => "webrtc", omitempty;
        pub spell_check: Option<bool> => "spellcheck", omitempty;
    }
}
go_struct_impl!(NativeFeatures);

go_struct! {
    pub struct NativeWindow as "config.NativeWindow" {
        pub width: i64 => "width", omitempty;
        pub height: i64 => "height", omitempty;
        pub resizable: Option<bool> => "resizable", omitempty;
        pub title_bar: String => "titleBar", omitempty;
        pub permissions: Option<Vec<String>> => "permissions", omitempty;
        pub transparent: bool => "transparent", omitempty;
        pub backdrop: String => "backdrop", omitempty;
        pub vibrancy: String => "vibrancy", omitempty;
        pub title_bar_overlay: Option<NativeTitleBarOverlay> => "titleBarOverlay", omitempty;
        pub traffic_light_position: Option<NativePoint> => "trafficLightPosition", omitempty;
        pub tabbing_identifier: String => "tabbingIdentifier", omitempty;
        pub tabbing_mode: String => "tabbingMode", omitempty;
        pub keep_alive: bool => "keepAlive", omitempty;
        pub context_menu: String => "contextMenu", omitempty;
    }
}
go_struct_impl!(NativeWindow);

go_struct! {
    /// The caption button overlay of a hidden title bar: true, false or an
    /// object in the config.
    pub struct NativeTitleBarOverlay as "config.plain" {
        pub color: String => "color", omitempty;
        pub symbol_color: String => "symbolColor", omitempty;
        pub height: i64 => "height", omitempty;
        /// Set by `false`: the overlay is explicitly disabled.
        pub off: bool => -;
    }
}

impl NativeTitleBarOverlay {
    pub fn enabled(this: Option<&Self>) -> bool {
        this.is_some_and(|o| !o.off)
    }
}

impl GoType for NativeTitleBarOverlay {
    fn ty() -> Ty {
        static INFO: crate::gotype::StructInfo = NativeTitleBarOverlay::INFO;
        Ty::Struct(&INFO)
    }
    fn go_type() -> String {
        "config.NativeTitleBarOverlay".into()
    }
    fn decode(&mut self, v: &Json, d: &mut Dec) -> Result<(), DecodeError> {
        match v {
            Json::Bool(true) => *self = Self::default(),
            Json::Bool(false) => {
                *self = Self {
                    off: true,
                    ..Self::default()
                }
            }
            _ => {
                let mut p = Self::default();
                let mut inner = Dec::new();
                p.decode_fields(v, &mut inner)
                    .and_then(|()| inner.finish())
                    .map_err(|e| {
                        d.fatal(DecodeError::wrap(
                            "window.titleBarOverlay must be a boolean or an object: ",
                            e,
                        ))
                    })?;
                *self = p;
            }
        }
        Ok(())
    }
    fn encode(&self) -> Json {
        self.encode_fields()
    }
    fn is_empty(&self) -> bool {
        false
    }
}

go_struct! {
    pub struct NativePoint as "config.NativePoint" {
        pub x: i64 => "x";
        pub y: i64 => "y";
    }
}
go_struct_impl!(NativePoint);

go_struct! {
    pub struct NativeHost as "config.NativeHost" {
        pub runtime: String => "runtime", omitempty;
        pub version: String => "version", omitempty;
        pub bundle: Option<bool> => "bundle", omitempty;
        pub memory_mb: i64 => "memoryMB", omitempty;
        pub islands: GoMap<String> => "islands", omitempty;
    }
}
go_struct_impl!(NativeHost);

go_struct! {
    pub struct NativeExperimental as "config.NativeExperimental" {
        pub scriptc: bool => "scriptc", omitempty;
    }
}
go_struct_impl!(NativeExperimental);

go_struct! {
    pub struct NativeRelease as "config.NativeRelease" {
        pub compile: String => "compile", omitempty;
        pub pgo: String => "pgo", omitempty;
    }
}
go_struct_impl!(NativeRelease);

go_struct! {
    pub struct NativeBundle as "config.NativeBundle" {
        pub macos: NativeBundleMacOs => "macos", omitempty;
        pub windows: NativeBundleWindows => "windows", omitempty;
        pub linux: NativeBundleLinux => "linux", omitempty;
    }
}
go_struct_impl!(NativeBundle);

go_struct! {
    pub struct NativeBundleMacOs as "config.NativeBundleMacOS" {
        pub category: String => "category", omitempty;
        pub agent: bool => "agent", omitempty;
        pub universal: bool => "universal", omitempty;
        pub mas: NativeMas => "mas", omitempty;
    }
}
go_struct_impl!(NativeBundleMacOs);

go_struct! {
    pub struct NativeMas as "config.NativeMAS" {
        pub team_id: String => "teamId", omitempty;
        pub provisioning_profile: String => "provisioningProfile", omitempty;
        pub entitlements: String => "entitlements", omitempty;
        pub network: Vec<String> => "network", omitempty;
        pub files: String => "files", omitempty;
    }
}
go_struct_impl!(NativeMas);

go_struct! {
    pub struct NativeBundleWindows as "config.NativeBundleWindows" {
        pub publisher: String => "publisher", omitempty;
        pub installer: String => "installer", omitempty;
        pub web_view2: String => "webview2", omitempty;
        pub web_view2_path: String => "webview2Path", omitempty;
        pub store: NativeWindowsStore => "store", omitempty;
    }
}
go_struct_impl!(NativeBundleWindows);

go_struct! {
    pub struct NativeWindowsStore as "config.NativeWindowsStore" {
        pub identity_name: String => "identityName", omitempty;
        pub publisher_id: String => "publisherId", omitempty;
        pub publisher_display_name: String => "publisherDisplayName", omitempty;
    }
}
go_struct_impl!(NativeWindowsStore);

go_struct! {
    pub struct NativeBundleLinux as "config.NativeBundleLinux" {
        pub formats: Vec<String> => "formats", omitempty;
        pub summary: String => "summary", omitempty;
        pub description: String => "description", omitempty;
        pub license: String => "license", omitempty;
        pub homepage: String => "homepage", omitempty;
        pub flatpak: NativeFlatpak => "flatpak", omitempty;
        pub snap: NativeSnap => "snap", omitempty;
    }
}
go_struct_impl!(NativeBundleLinux);

go_struct! {
    pub struct NativeFlatpak as "config.NativeFlatpak" {
        pub runtime: String => "runtime", omitempty;
        pub runtime_version: String => "runtimeVersion", omitempty;
        pub finish_args: Vec<String> => "finishArgs", omitempty;
    }
}
go_struct_impl!(NativeFlatpak);

go_struct! {
    pub struct NativeSnap as "config.NativeSnap" {
        pub grade: String => "grade", omitempty;
        pub confinement: String => "confinement", omitempty;
        pub plugs: Vec<String> => "plugs", omitempty;
    }
}
go_struct_impl!(NativeSnap);

go_struct! {
    pub struct NativeUpdater as "config.NativeUpdater" {
        pub url: String => "url", omitempty;
        pub public_key: String => "publicKey", omitempty;
        pub channel: String => "channel", omitempty;
        pub max_starts: i64 => "maxStarts", omitempty;
        pub health_timeout: i64 => "healthTimeout", omitempty;
        pub confirm: String => "confirm", omitempty;
    }
}
go_struct_impl!(NativeUpdater);

/// The SDK permission names and defaults (packages/native/sdk/permission).
struct PermissionDoc {
    names: Vec<String>,
    defaults: Vec<String>,
}

static PERMISSIONS: LazyLock<PermissionDoc> = LazyLock::new(|| {
    let raw = include_str!("native_permissions.json");
    let v = crate::json::parse(raw.as_bytes()).expect("native_permissions.json");
    let list = |key: &str| -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        if let Some(j) = v.get(key) {
            let _ = unmarshal(j, &mut out);
        }
        out
    };
    PermissionDoc {
        names: list("names"),
        defaults: list("defaults"),
    }
});

pub const NATIVE_WORKER_RUNTIMES: &[&str] = &["node", "bun", "deno"];
pub const NATIVE_WORKER_POLICIES: &[&str] = &["never", "onFailure", "always"];
pub const NATIVE_FILE_ROLES: &[&str] = &["editor", "viewer"];
const NATIVE_NEVER_ASSOCIATE: &[&str] = &[
    "exe", "dll", "bat", "cmd", "com", "msi", "scr", "lnk", "ps1", "vbs", "sh", "app", "pif",
];
pub const NATIVE_MEDIA_POLICIES: &[&str] = &["prompt", "allow", "deny"];
pub const NATIVE_PLATFORMS: &[&str] = &["windows", "macos", "linux"];
pub const NATIVE_HOST_RUNTIMES: &[&str] = &["opon", "quickjs", "node", "bun", "deno", "scriptc"];
pub const NATIVE_ISLAND_RUNTIMES: &[&str] = &["node", "bun", "deno", "opon", "quickjs"];
const NATIVE_TITLE_BARS: &[&str] = &["native", "hidden", "none"];
const NATIVE_CONTEXT_MENUS: &[&str] = &["default", "none", "custom"];
const NATIVE_COMPILE_MODES: &[&str] = &["auto", "always", "never"];
const NATIVE_INSTALLERS: &[&str] = &["msix", "nsis"];
const NATIVE_WEBVIEW2_MODES: &[&str] = &["download", "embed", "fixed", "none"];
const NATIVE_LINUX_FORMATS: &[&str] = &["deb", "rpm", "appimage", "flatpak", "snap"];
pub const NATIVE_MEMORY_PROFILES: &[&str] = &["balanced", "minimal", "performance"];
const NATIVE_RENDERERS: &[&str] = &["webview", "native"];
const NATIVE_RENDERER_WINDOWS: &[&str] = &["cpu", "gpui"];
const NATIVE_SCRIPTS_COMPILE: &[&str] = &["never", "auto", "always"];
const NATIVE_SCRIPTS_ON: &[&str] = &["engine", "compiled"];

/// Checks what draws the pages and in what kind of window. Each value comes
/// with the name of its source: a key of the config or a flag. An empty value
/// is the default.
pub fn check_native_renderer(
    (renderer, source): (&str, &str),
    (window, window_source): (&str, &str),
) -> Result<(), String> {
    for (value, source, allowed, hint) in [
        (
            renderer,
            source,
            NATIVE_RENDERERS,
            "\"webview\" (default) draws pages with the system webview, \"native\" with the experimental renderer that needs none",
        ),
        (
            window,
            window_source,
            NATIVE_RENDERER_WINDOWS,
            "\"cpu\" (default) is a plain window presented on the CPU, \"gpui\" a GPUI window; both show the same pages",
        ),
    ] {
        if !value.is_empty() && !one_of(value, allowed) {
            return Err(format!(
                "{source} must be one of {}, got {}\n  hint: {hint}",
                allowed.join(", "),
                go_quote(value)
            ));
        }
    }
    Ok(())
}

/// The SDK permission names.
pub fn native_permissions() -> &'static [String] {
    &PERMISSIONS.names
}

/// The SDK permissions of an app that lists none.
pub fn native_default_permissions() -> &'static [String] {
    &PERMISSIONS.defaults
}

macro_rules! re {
    ($name:ident, $pat:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($pat).expect("regex"));
    };
}

re!(WORKER_NAME_RE, r"^[A-Za-z0-9][A-Za-z0-9_.-]{0,63}$");
re!(CHANNEL_RE, r"^[a-z0-9][a-z0-9._-]{0,31}$");
re!(
    PLUGIN_PERM_RE,
    r"^plugin:[a-z][a-z0-9]*(-[a-z0-9]+)*\.[a-z][A-Za-z0-9]*$"
);
re!(
    NPM_NAME_RE,
    r"^(@[a-z0-9][a-z0-9._-]*/)?[a-z0-9][a-z0-9._-]*(/[A-Za-z0-9._-]+)*$"
);
re!(
    APP_ID_RE,
    r"^[A-Za-z][A-Za-z0-9-]*(\.[A-Za-z][A-Za-z0-9-]*)+$"
);
re!(
    SEMVER_RE,
    r"^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?(\+[0-9A-Za-z.-]+)?$"
);
re!(SCHEME_RE, r"^[a-z][a-z0-9+.-]*$");
re!(EXT_RE, r"^[A-Za-z0-9][A-Za-z0-9_+-]{0,31}$");
re!(
    MIME_RE,
    r"^[a-z0-9][a-z0-9!#$&^_.+-]*/[a-z0-9][a-z0-9!#$&^_.+-]*$"
);
re!(TEAM_ID_RE, r"^[A-Z0-9]{10}$");
re!(STORE_NAME_RE, r"^[A-Za-z0-9][A-Za-z0-9.-]{2,49}$");
re!(
    STORE_PUB_RE,
    r"^CN=[^,=]+(,[\t\n\x0C\r ]*[A-Za-z]+=[^,]+)*$"
);
re!(RUNTIME_VER_RE, r"^[0-9]+(\.[0-9]+)?$");
re!(
    FLATPAK_RT_RE,
    r"^[A-Za-z][A-Za-z0-9_]*(\.[A-Za-z][A-Za-z0-9_-]*)+$"
);
re!(
    SPDX_RE,
    r"^[A-Za-z0-9.+-]+( (AND|OR|WITH) [A-Za-z0-9.+-]+)*$"
);

fn one_of(v: &str, set: &[&str]) -> bool {
    set.contains(&v)
}

/// Whether p is an SDK permission or has the shape of a plugin permission.
pub fn is_native_permission(p: &str) -> bool {
    native_permissions().iter().any(|n| n == p) || PLUGIN_PERM_RE.is_match(p)
}

/// Classifies an entry of native.plugins: "path", "go", "npm" or "".
pub fn native_plugin_spec_kind(spec: &str) -> &'static str {
    if spec.is_empty() || spec.trim() != spec || spec.contains([' ', '\t', '\n']) {
        return "";
    }
    if is_path_plugin_spec(spec) {
        return "path";
    }
    if spec.contains('\\') {
        return "";
    }
    if let Some(rest) = spec.strip_prefix("go:") {
        if !rest.is_empty() && !rest.starts_with('@') {
            return "go";
        }
        return "";
    }
    if NPM_NAME_RE.is_match(spec) {
        return "npm";
    }
    ""
}

fn is_path_plugin_spec(spec: &str) -> bool {
    if spec == "." || spec == ".." {
        return true;
    }
    for p in ["./", "../", "/", ".\\", "..\\", "\\\\"] {
        if spec.starts_with(p) {
            return true;
        }
    }
    let b = spec.as_bytes();
    b.len() >= 3 && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/') && b[0].is_ascii_alphabetic()
}

fn permission_covered(allow: &[String], p: &str) -> bool {
    allow
        .iter()
        .any(|a| a == p || (a == "fs" && p == "fs:read"))
}

fn native_err(key: &str, msg: &str, hint: &str) -> String {
    format!("native.{key} {msg}\n  hint: {hint}")
}

fn validate_scripts(s: &NativeScripts) -> Result<(), String> {
    if !s.compile.is_empty() && !one_of(&s.compile, NATIVE_SCRIPTS_COMPILE) {
        return Err(native_err(
            "scripts.compile",
            &format!(
                "must be one of {}, got {}",
                NATIVE_SCRIPTS_COMPILE.join(", "),
                go_quote(&s.compile)
            ),
            "\"never\" (default) runs page scripts on the script engine, \"auto\" compiles them in a build when Rust is installed, \"always\" makes it an error when it is not",
        ));
    }
    if s.max_size < 0 {
        return Err(native_err(
            "scripts.maxSize",
            "must not be negative",
            "the size in KiB over which a script that few pages use stays on the engine; 0 is the default of 256",
        ));
    }
    for (name, on) in s.overrides.iter() {
        if !one_of(on, NATIVE_SCRIPTS_ON) {
            return Err(native_err(
                &format!("scripts.overrides.{name}"),
                &format!(
                    "must be one of {}, got {}",
                    NATIVE_SCRIPTS_ON.join(", "),
                    go_quote(on)
                ),
                "name a script of the site without its hash, such as \"search\"",
            ));
        }
    }
    Ok(())
}

/// The byte index of the first control character, and that byte.
fn control_char(v: &str) -> Option<u8> {
    v.char_indices()
        .find(|(_, c)| (*c as u32) < 0x20 || *c as u32 == 0x7f)
        .map(|(i, _)| v.as_bytes()[i])
}

fn go_u(b: u8) -> String {
    format!("U+{:04X}", b)
}

const BACKDROPS: &[&str] = &["acrylic", "mica", "micaAlt", "none"];
const VIBRANCY: &[&str] = &[
    "contentBackground",
    "fullScreenUI",
    "headerView",
    "hudWindow",
    "menu",
    "popover",
    "selection",
    "sheet",
    "sidebar",
    "titlebar",
    "tooltip",
    "underPageBackground",
    "underWindowBackground",
    "windowBackground",
];

/// caps.ParseColor's checks.
fn parse_color(s: &str) -> Result<(), String> {
    let Some(h) = s.strip_prefix('#') else {
        return Err(format!("color {} must start with #", go_quote(s)));
    };
    if !matches!(h.len(), 3 | 6 | 8) {
        return Err(format!(
            "color {} must be #rgb, #rrggbb or #rrggbbaa",
            go_quote(s)
        ));
    }
    if !h.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(format!("color {} is not hexadecimal", go_quote(s)));
    }
    Ok(())
}

/// caps.TitleBarOverlay.Normalize's checks.
fn normalize_overlay(o: &NativeTitleBarOverlay) -> Result<(), String> {
    if o.height < 0 || o.height > 200 {
        return Err(format!(
            "titleBarOverlay.height {} is out of range 0..200",
            o.height
        ));
    }
    for (name, v) in [("color", &o.color), ("symbolColor", &o.symbol_color)] {
        if v.is_empty() {
            continue;
        }
        parse_color(v).map_err(|e| format!("titleBarOverlay.{name}: {e}"))?;
    }
    Ok(())
}

impl Config {
    /// The native block with defaults applied, or None when not configured.
    pub fn effective_native(&self) -> Option<NativeConfig> {
        let mut n = self.native.clone()?;
        if n.window.width == 0 {
            n.window.width = 1280;
        }
        if n.window.height == 0 {
            n.window.height = 800;
        }
        if n.window.resizable.is_none() {
            n.window.resizable = Some(true);
        }
        if n.window.title_bar.is_empty() {
            n.window.title_bar = "native".into();
        }
        // "quickjs" is the old name of the embedded engine.
        if n.host.runtime.is_empty() || n.host.runtime == "quickjs" {
            n.host.runtime = "opon".into();
        }
        for runtime in n.host.islands.0.iter_mut().flat_map(|m| m.values_mut()) {
            if runtime == "quickjs" {
                *runtime = "opon".into();
            }
        }
        if n.host.bundle.is_none() {
            n.host.bundle = Some(true);
        }
        if n.release.compile.is_empty() {
            n.release.compile = "auto".into();
        }
        if n.release.pgo.is_empty() {
            n.release.pgo = "native.pgo".into();
        }
        if n.memory.is_empty() {
            n.memory = "balanced".into();
        }
        if n.renderer == "native" && n.renderer_window.is_empty() {
            n.renderer_window = "cpu".into();
        }
        if n.platforms.is_empty() {
            n.platforms = NATIVE_PLATFORMS.iter().map(|s| s.to_string()).collect();
        }
        Some(n)
    }

    /// Go's validateNative.
    pub(crate) fn validate_native(&self) -> Result<Vec<String>, String> {
        let Some(n) = &self.native else {
            return Ok(Vec::new());
        };
        let mut warnings = Vec::new();
        if n.app_id.is_empty() {
            warnings.push("native.appId is not set; a native build needs a reverse-DNS id such as \"com.acme.app\"".to_string());
        } else if !APP_ID_RE.is_match(&n.app_id) {
            return Err(native_err(
                "appId",
                &format!(
                    "must be a reverse-DNS identifier, got {}",
                    go_quote(&n.app_id)
                ),
                "use dot-separated segments of letters, digits and hyphens, for example \"com.acme.app\"",
            ));
        }
        if !n.version.is_empty() && !SEMVER_RE.is_match(&n.version) {
            return Err(native_err(
                "version",
                &format!("must be a semantic version, got {}", go_quote(&n.version)),
                "use MAJOR.MINOR.PATCH, for example \"1.0.0\"",
            ));
        }
        // Go ranges over a map here; checked in sorted key order.
        for (key, v) in [
            ("bundle.windows.publisher", &n.bundle.windows.publisher),
            ("productName", &n.product_name),
        ] {
            if let Some(b) = control_char(v) {
                return Err(native_err(
                    key,
                    &format!(
                        "contains a control character ({}), got {}",
                        go_u(b),
                        go_quote(v)
                    ),
                    "the name ends up in package metadata (deb control, desktop entry, installer scripts) and must be a single line",
                ));
            }
        }
        for p in &n.platforms {
            if !one_of(p, NATIVE_PLATFORMS) {
                return Err(native_err(
                    "platforms",
                    &format!("has unknown platform {}", go_quote(p)),
                    "use windows, macos or linux",
                ));
            }
        }
        if n.window.width < 0 || n.window.height < 0 {
            return Err(native_err(
                "window",
                "width and height must be >= 0",
                "omit them for the 1280x800 default",
            ));
        }
        if !n.window.title_bar.is_empty() && !one_of(&n.window.title_bar, NATIVE_TITLE_BARS) {
            return Err(native_err(
                "window.titleBar",
                &format!(
                    "must be \"native\", \"hidden\" or \"none\", got {}",
                    go_quote(&n.window.title_bar)
                ),
                "\"native\" uses the system title bar, \"hidden\" keeps window controls over the page, \"none\" removes the frame",
            ));
        }
        validate_chrome(n)?;
        if !n.window.context_menu.is_empty()
            && !one_of(&n.window.context_menu, NATIVE_CONTEXT_MENUS)
        {
            return Err(native_err(
                "window.contextMenu",
                &format!(
                    "must be \"default\", \"none\" or \"custom\", got {}",
                    go_quote(&n.window.context_menu)
                ),
                "\"default\" keeps the engine's menu, \"none\" shows nothing, \"custom\" reports the click so the app can answer with its own menu (menu.onContextMenu)",
            ));
        }
        let known_perms = native_permissions().join(", ");
        for p in &n.permissions {
            if !is_native_permission(p) {
                return Err(native_err(
                    "permissions",
                    &format!("has unknown permission {}", go_quote(p)),
                    &format!(
                        "known permissions: {known_perms}; a plugin permission is written plugin:<plugin>.<permission>"
                    ),
                ));
            }
        }
        if let Some(wp) = &n.window.permissions {
            for p in wp {
                if !is_native_permission(p) {
                    return Err(native_err(
                        "window.permissions",
                        &format!("has unknown permission {}", go_quote(p)),
                        &format!(
                            "known permissions: {known_perms}; a plugin permission is written plugin:<plugin>.<permission>"
                        ),
                    ));
                }
                if !n.permissions.is_empty() && !permission_covered(&n.permissions, p) {
                    return Err(native_err(
                        "window.permissions",
                        &format!(
                            "lists {}, which native.permissions does not allow",
                            go_quote(p)
                        ),
                        "a window scope narrows the app's permissions; add it to native.permissions or remove it here",
                    ));
                }
            }
        }
        for s in &n.deep_links {
            if !SCHEME_RE.is_match(s) {
                return Err(native_err(
                    "deepLinks",
                    &format!("entry {} is not a URL scheme", go_quote(s)),
                    "list the scheme only, lowercase and without \"://\", for example \"acme\"",
                ));
            }
        }
        validate_file_associations(&n.file_associations)?;
        validate_procs(n)?;
        if !n.host.runtime.is_empty() && !one_of(&n.host.runtime, NATIVE_HOST_RUNTIMES) {
            return Err(native_err(
                "host.runtime",
                &format!(
                    "must be one of {}, got {}",
                    NATIVE_HOST_RUNTIMES.join(", "),
                    go_quote(&n.host.runtime)
                ),
                "\"opon\" is embedded and needs no install; node, bun and deno run as a bundled sidecar",
            ));
        }
        if n.host.runtime == "scriptc" && !n.experimental.scriptc {
            return Err(native_err(
                "host.runtime",
                "\"scriptc\" is experimental",
                "set native.experimental.scriptc to true to opt in, or use \"opon\"",
            ));
        }
        for (pkg, rt) in n.host.islands.iter() {
            if !one_of(rt, NATIVE_ISLAND_RUNTIMES) {
                return Err(native_err(
                    "host.islands",
                    &format!(
                        "runtime for {} must be node, bun, deno or opon, got {}",
                        go_quote(pkg),
                        go_quote(rt)
                    ),
                    "an island runs one package in a different runtime from the main host runtime",
                ));
            }
        }
        if !n.memory.is_empty() && !one_of(&n.memory, NATIVE_MEMORY_PROFILES) {
            return Err(native_err(
                "memory",
                &format!(
                    "must be one of {}, got {}",
                    NATIVE_MEMORY_PROFILES.join(", "),
                    go_quote(&n.memory)
                ),
                "\"balanced\" (default) trims the webview, \"minimal\" trims harder at some CPU cost, \"performance\" keeps the engine defaults",
            ));
        }
        check_native_renderer(
            (&n.renderer, "native.renderer"),
            (&n.renderer_window, "native.rendererWindow"),
        )?;
        if !n.renderer_window.is_empty() && n.renderer != "native" {
            warnings.push("native.rendererWindow is set but native.renderer is not \"native\"; the webview ignores it".into());
        }
        validate_scripts(&n.scripts)?;
        if n.scripts != NativeScripts::default() && n.renderer != "native" {
            warnings.push("native.scripts is set but native.renderer is not \"native\"; the webview ignores it".into());
        }
        let m = &n.media;
        for (key, v) in [
            ("camera", &m.camera),
            ("clipboardRead", &m.clipboard_read),
            ("location", &m.location),
            ("microphone", &m.microphone),
            ("notifications", &m.notifications),
            ("screen", &m.screen),
        ] {
            if !v.is_empty() && !one_of(v, NATIVE_MEDIA_POLICIES) {
                return Err(native_err(
                    &format!("media.{key}"),
                    &format!(
                        "must be one of {}, got {}",
                        NATIVE_MEDIA_POLICIES.join(", "),
                        go_quote(v)
                    ),
                    "\"prompt\" asks with a native dialog, \"allow\" and \"deny\" decide without asking",
                ));
            }
        }
        let u = &m.usage;
        for (key, v) in [
            ("media.usage.camera", &u.camera),
            ("media.usage.location", &u.location),
            ("media.usage.microphone", &u.microphone),
            ("media.usage.screenCapture", &u.screen_capture),
        ] {
            if let Some(b) = control_char(v) {
                return Err(native_err(
                    key,
                    &format!(
                        "contains a control character ({}), got {}",
                        go_u(b),
                        go_quote(v)
                    ),
                    "a usage description is one line of text that ends up in Info.plist",
                ));
            }
        }
        if !n.view_transitions.is_empty() && n.view_transitions != "auto" {
            return Err(native_err(
                "viewTransitions",
                &format!(
                    "must be \"auto\" or omitted, got {}",
                    go_quote(&n.view_transitions)
                ),
                "a native build keeps View Transitions off unless you set \"auto\"",
            ));
        }
        if n.host.memory_mb < 0 {
            return Err(native_err(
                "host.memoryMB",
                &format!("must be >= 0, got {}", n.host.memory_mb),
                "omit it for the profile default",
            ));
        }
        if !n.release.compile.is_empty() && !one_of(&n.release.compile, NATIVE_COMPILE_MODES) {
            return Err(native_err(
                "release.compile",
                &format!(
                    "must be \"auto\", \"always\" or \"never\", got {}",
                    go_quote(&n.release.compile)
                ),
                "\"auto\" compiles host code when the runtime supports it",
            ));
        }
        let win = &n.bundle.windows;
        if !win.installer.is_empty() && !one_of(&win.installer, NATIVE_INSTALLERS) {
            return Err(native_err(
                "bundle.windows.installer",
                &format!(
                    "must be \"msix\" or \"nsis\", got {}",
                    go_quote(&win.installer)
                ),
                "pick one installer format",
            ));
        }
        if !win.web_view2.is_empty() && !one_of(&win.web_view2, NATIVE_WEBVIEW2_MODES) {
            return Err(native_err(
                "bundle.windows.webview2",
                &format!(
                    "must be \"download\", \"embed\", \"fixed\" or \"none\", got {}",
                    go_quote(&win.web_view2)
                ),
                "\"download\" (default) fetches Microsoft's bootstrapper at install time, \"embed\" ships it in the installer, \"fixed\" ships a runtime folder, \"none\" leaves it to the app",
            ));
        }
        let (mode, path) = (&win.web_view2, &win.web_view2_path);
        if (mode == "embed" || mode == "fixed") && path.is_empty() {
            return Err(native_err(
                "bundle.windows.webview2Path",
                &format!("is required when webview2 is {}", go_quote(mode)),
                "set it to MicrosoftEdgeWebview2Setup.exe (embed) or the extracted Fixed Version runtime folder (fixed); download them from https://developer.microsoft.com/microsoft-edge/webview2/",
            ));
        } else if !path.is_empty() && mode != "embed" && mode != "fixed" {
            return Err(native_err(
                "bundle.windows.webview2Path",
                "is only used when webview2 is \"embed\" or \"fixed\"",
                "remove it or set webview2",
            ));
        }
        for f in &n.bundle.linux.formats {
            if !one_of(f, NATIVE_LINUX_FORMATS) {
                return Err(native_err(
                    "bundle.linux.formats",
                    &format!("has unknown format {}", go_quote(f)),
                    "use deb, rpm, appimage, flatpak or snap",
                ));
            }
        }
        validate_distribution(n)?;
        let mut seen = std::collections::HashSet::new();
        for (i, spec) in n.plugins.iter().enumerate() {
            if native_plugin_spec_kind(spec).is_empty() {
                return Err(native_err(
                    "plugins",
                    &format!("entry {i} ({}) is not a plugin reference", go_quote(spec)),
                    "use a directory (\"./native-plugins/hello\"), an npm package (\"@acme/krate-sqlite\") or a Go module (\"go:github.com/acme/krate-sqlite@v1.2.0\")",
                ));
            }
            if !seen.insert(spec.as_str()) {
                return Err(native_err(
                    "plugins",
                    &format!("lists {} twice", go_quote(spec)),
                    "remove the duplicate entry",
                ));
            }
        }
        if let Some(u) = &n.updater {
            if u.url.is_empty() || u.public_key.is_empty() {
                return Err(native_err(
                    "updater",
                    "needs both url and publicKey",
                    "updates are verified with the public key; set both, or remove the updater block",
                ));
            }
            if !u.url.starts_with("https://") {
                return Err(native_err(
                    "updater.url",
                    &format!("must be an https URL, got {}", go_quote(&u.url)),
                    "use a URL such as \"https://acme.com/updates/{target}.json\"",
                ));
            }
            if !u.channel.is_empty() && !CHANNEL_RE.is_match(&u.channel) {
                return Err(native_err(
                    "updater.channel",
                    &format!("{} is not a channel name", go_quote(&u.channel)),
                    "use lowercase letters, digits, dots, underscores and dashes, for example \"beta\"",
                ));
            }
            if u.max_starts < 0 || u.health_timeout < 0 {
                return Err(native_err(
                    "updater",
                    "maxStarts and healthTimeout cannot be negative",
                    "omit them for the defaults (1 start, 60 seconds)",
                ));
            }
            if !u.confirm.is_empty() && u.confirm != "auto" && u.confirm != "app" {
                return Err(native_err(
                    "updater.confirm",
                    &format!("{} is not \"auto\" or \"app\"", go_quote(&u.confirm)),
                    "\"auto\" lets the shell confirm a healthy start; \"app\" waits for updater.markHealthy()",
                ));
            }
        }
        Ok(warnings)
    }
}

fn validate_file_associations(list: &[NativeFileAssociation]) -> Result<(), String> {
    let mut seen_ext = std::collections::HashMap::new();
    let mut seen_mime = std::collections::HashMap::new();
    for (i, fa) in list.iter().enumerate() {
        let key = format!("fileAssociations[{i}]");
        if fa.ext.is_empty() {
            return Err(native_err(
                &format!("{key}.ext"),
                "needs at least one extension",
                r#"list the extensions without the dot, for example ext: ["md", "markdown"]"#,
            ));
        }
        for e in fa.ext.iter() {
            if !EXT_RE.is_match(e) {
                let mut hint = "use letters, digits, \"_\", \"+\" and \"-\" only, without a dot or a wildcard, for example \"md\"".to_string();
                if e.starts_with('.') || e.starts_with('*') {
                    hint = format!(
                        "write the extension without the leading dot or wildcard: {}",
                        go_quote(e.trim_start_matches(['.', '*']))
                    );
                }
                return Err(native_err(
                    &format!("{key}.ext"),
                    &format!("entry {} is not a file extension", go_quote(e)),
                    &hint,
                ));
            }
            let l = e.to_lowercase();
            if one_of(&l, NATIVE_NEVER_ASSOCIATE) {
                return Err(native_err(
                    &format!("{key}.ext"),
                    &format!(
                        "{} is an executable or shortcut type the app cannot claim",
                        go_quote(e)
                    ),
                    "associate document types only; claiming launcher types would make every such file open in the app",
                ));
            }
            if let Some(j) = seen_ext.get(&l) {
                return Err(native_err(
                    &format!("{key}.ext"),
                    &format!(
                        "extension {} is already listed by fileAssociations[{j}]",
                        go_quote(e)
                    ),
                    "list each extension once",
                ));
            }
            seen_ext.insert(l, i);
        }
        if let Some(b) = control_char(&fa.name) {
            return Err(native_err(
                &format!("{key}.name"),
                &format!(
                    "contains a control character ({}), got {}",
                    go_u(b),
                    go_quote(&fa.name)
                ),
                "the name ends up in the Info.plist, the registry and the MIME database and must be a single line",
            ));
        }
        if !fa.mime.is_empty() {
            if !MIME_RE.is_match(&fa.mime) {
                return Err(native_err(
                    &format!("{key}.mime"),
                    &format!("is not a media type, got {}", go_quote(&fa.mime)),
                    "use lowercase type/subtype such as \"text/markdown\" or \"application/x-acme-doc\"",
                ));
            }
            if let Some(j) = seen_mime.get(&fa.mime) {
                return Err(native_err(
                    &format!("{key}.mime"),
                    &format!(
                        "media type {} is already used by fileAssociations[{j}]",
                        go_quote(&fa.mime)
                    ),
                    "merge the two entries into one with both extensions",
                ));
            }
            seen_mime.insert(fa.mime.clone(), i);
        }
        if !fa.role.is_empty() && !one_of(&fa.role, NATIVE_FILE_ROLES) {
            return Err(native_err(
                &format!("{key}.role"),
                &format!(
                    "must be \"editor\" or \"viewer\", got {}",
                    go_quote(&fa.role)
                ),
                "\"editor\" can open and save the file, \"viewer\" only shows it",
            ));
        }
        if !fa.icon.is_empty() {
            let ext = crate::paths::ext(&fa.icon).to_lowercase();
            if !matches!(ext.as_str(), ".png" | ".jpg" | ".jpeg") {
                return Err(native_err(
                    &format!("{key}.icon"),
                    &format!("must be a PNG or JPEG image, got {}", go_quote(&fa.icon)),
                    "packaging builds the .icns, .ico and PNG sizes from one image; use a 512x512 or larger PNG",
                ));
            }
        }
    }
    Ok(())
}

fn validate_chrome(n: &NativeConfig) -> Result<(), String> {
    let w = &n.window;
    if !w.backdrop.is_empty() && !BACKDROPS.contains(&w.backdrop.as_str()) {
        return Err(native_err(
            "window.backdrop",
            &format!(
                "must be one of {}, got {}",
                BACKDROPS.join(", "),
                go_quote(&w.backdrop)
            ),
            "backdrops are Windows 11 system materials; use vibrancy for macOS",
        ));
    }
    if !w.vibrancy.is_empty() && !VIBRANCY.contains(&w.vibrancy.as_str()) {
        return Err(native_err(
            "window.vibrancy",
            &format!(
                "must be one of {}, got {}",
                VIBRANCY.join(", "),
                go_quote(&w.vibrancy)
            ),
            "vibrancy materials are macOS NSVisualEffectView materials; use backdrop for Windows",
        ));
    }
    if NativeTitleBarOverlay::enabled(w.title_bar_overlay.as_ref()) {
        let o = w.title_bar_overlay.as_ref().expect("overlay");
        if let Err(e) = normalize_overlay(o) {
            return Err(native_err(
                "window.titleBarOverlay",
                &e,
                "colors are #rgb, #rrggbb or #rrggbbaa; height is 0 to 200",
            ));
        }
        if w.title_bar.is_empty() || w.title_bar == "native" {
            return Err(native_err(
                "window.titleBarOverlay",
                "needs a hidden title bar",
                "set native.window.titleBar to \"hidden\"",
            ));
        }
    }
    if let Some(p) = &w.traffic_light_position
        && (p.x < 0 || p.y < 0 || p.x > 1000 || p.y > 1000)
    {
        return Err(native_err(
            "window.trafficLightPosition",
            &format!("({}, {}) is out of range", p.x, p.y),
            "use 0 to 1000",
        ));
    }
    if !matches!(
        w.tabbing_mode.as_str(),
        "" | "auto" | "preferred" | "disallowed"
    ) {
        return Err(native_err(
            "window.tabbingMode",
            &format!(
                "must be \"auto\", \"preferred\" or \"disallowed\", got {}",
                go_quote(&w.tabbing_mode)
            ),
            "see the window chrome docs",
        ));
    }
    if w.tabbing_identifier.len() > 128 {
        return Err(native_err(
            "window.tabbingIdentifier",
            "is longer than 128 characters",
            "use a short identifier",
        ));
    }
    Ok(())
}

fn validate_distribution(n: &NativeConfig) -> Result<(), String> {
    let mas = &n.bundle.macos.mas;
    if !mas.team_id.is_empty() && !TEAM_ID_RE.is_match(&mas.team_id) {
        return Err(native_err(
            "bundle.macos.mas.teamId",
            &format!("{} is not a 10-character team id", go_quote(&mas.team_id)),
            "copy the Team ID from developer.apple.com/account (ten capital letters and digits, such as ABCDE12345)",
        ));
    }
    for v in &mas.network {
        if v != "client" && v != "server" {
            return Err(native_err(
                "bundle.macos.mas.network",
                &format!("has unknown entry {}", go_quote(v)),
                "use \"client\" and/or \"server\"",
            ));
        }
    }
    let f = &mas.files;
    if !f.is_empty() && f != "read-write" && f != "read-only" && f != "none" {
        return Err(native_err(
            "bundle.macos.mas.files",
            &format!(
                "must be \"read-write\", \"read-only\" or \"none\", got {}",
                go_quote(f)
            ),
            "it sets the entitlement for files the user picks in an open or save panel",
        ));
    }
    let st = &n.bundle.windows.store;
    if !st.identity_name.is_empty() && !STORE_NAME_RE.is_match(&st.identity_name) {
        return Err(native_err(
            "bundle.windows.store.identityName",
            &format!(
                "{} is not a package identity name",
                go_quote(&st.identity_name)
            ),
            "copy Package/Identity/Name from Partner Center (3 to 50 letters, digits, dots and dashes, such as 12345Acme.AcmeNotes)",
        ));
    }
    if !st.publisher_id.is_empty() && !STORE_PUB_RE.is_match(&st.publisher_id) {
        return Err(native_err(
            "bundle.windows.store.publisherId",
            &format!(
                "{} is not a publisher distinguished name",
                go_quote(&st.publisher_id)
            ),
            "copy Package/Identity/Publisher from Partner Center, for example \"CN=01234567-89AB-CDEF-0123-456789ABCDEF\"",
        ));
    }
    if !st.publisher_display_name.is_empty()
        && st.publisher_display_name.contains(['\r', '\n', '<', '>'])
    {
        return Err(native_err(
            "bundle.windows.store.publisherDisplayName",
            "contains a line break or angle bracket",
            "use the publisher display name from Partner Center",
        ));
    }
    let l = &n.bundle.linux;
    if !l.license.is_empty() && !SPDX_RE.is_match(&l.license) {
        return Err(native_err(
            "bundle.linux.license",
            &format!("{} is not an SPDX license expression", go_quote(&l.license)),
            "use an id such as \"MIT\" or \"GPL-3.0-or-later\"; \"LicenseRef-proprietary\" for closed source",
        ));
    }
    if !l.homepage.is_empty()
        && !l.homepage.starts_with("https://")
        && !l.homepage.starts_with("http://")
    {
        return Err(native_err(
            "bundle.linux.homepage",
            &format!("must be an http(s) URL, got {}", go_quote(&l.homepage)),
            "AppStream metadata links to it",
        ));
    }
    if l.summary.contains(['\r', '\n']) {
        return Err(native_err(
            "bundle.linux.summary",
            "must be one line",
            "the long text goes in bundle.linux.description",
        ));
    }
    let r = &l.flatpak.runtime;
    if !r.is_empty() && !FLATPAK_RT_RE.is_match(r) {
        return Err(native_err(
            "bundle.linux.flatpak.runtime",
            &format!("{} is not a runtime id", go_quote(r)),
            "use org.gnome.Platform (WebKitGTK 4.1 ships with it) or org.kde.Platform",
        ));
    }
    let v = &l.flatpak.runtime_version;
    if !v.is_empty() && !RUNTIME_VER_RE.is_match(v) {
        return Err(native_err(
            "bundle.linux.flatpak.runtimeVersion",
            &format!("{} is not a runtime branch", go_quote(v)),
            "use a GNOME release number such as \"48\"",
        ));
    }
    for a in &l.flatpak.finish_args {
        if !a.starts_with("--") {
            return Err(native_err(
                "bundle.linux.flatpak.finishArgs",
                &format!("{} is not a finish-arg", go_quote(a)),
                "finish-args start with --, for example \"--filesystem=xdg-documents\"",
            ));
        }
    }
    let g = &l.snap.grade;
    if !g.is_empty() && g != "stable" && g != "devel" {
        return Err(native_err(
            "bundle.linux.snap.grade",
            &format!("must be \"stable\" or \"devel\", got {}", go_quote(g)),
            "the Snap Store lists only stable grade in the stable channel",
        ));
    }
    let c = &l.snap.confinement;
    if !c.is_empty() && c != "strict" && c != "classic" && c != "devmode" {
        return Err(native_err(
            "bundle.linux.snap.confinement",
            &format!(
                "must be \"strict\", \"classic\" or \"devmode\", got {}",
                go_quote(c)
            ),
            "strict is what the store prefers",
        ));
    }
    Ok(())
}

fn validate_procs(n: &NativeConfig) -> Result<(), String> {
    for (name, w) in n.workers.iter() {
        let key = format!("workers.{name}");
        if !WORKER_NAME_RE.is_match(name) {
            return Err(native_err(
                &key,
                "has a name that is not usable",
                "use letters, digits, '_', '.' and '-' (up to 64, starting with a letter or digit)",
            ));
        }
        let set = [&w.entry, &w.go, &w.exec]
            .iter()
            .filter(|v| !v.is_empty())
            .count();
        if set != 1 {
            return Err(native_err(
                &key,
                "must set exactly one of entry, go and exec",
                "entry is a TypeScript module, go is a Go main package (\"./cmd/indexer\"), exec is a prebuilt executable",
            ));
        }
        if !w.runtime.is_empty() && !one_of(&w.runtime, NATIVE_WORKER_RUNTIMES) {
            return Err(native_err(
                &format!("{key}.runtime"),
                &format!(
                    "must be one of {}, got {}",
                    NATIVE_WORKER_RUNTIMES.join(", "),
                    go_quote(&w.runtime)
                ),
                "runtime picks Node, Bun or Deno for a TypeScript entry; go and exec workers have none",
            ));
        }
        if !w.runtime.is_empty() && w.entry.is_empty() {
            return Err(native_err(
                &format!("{key}.runtime"),
                "only applies to an entry module",
                "remove it for go and exec workers",
            ));
        }
        for p in &w.permissions {
            if !is_native_permission(p) {
                return Err(native_err(
                    &format!("{key}.permissions"),
                    &format!("has unknown permission {}", go_quote(p)),
                    &format!("known permissions: {}", native_permissions().join(", ")),
                ));
            }
            if !n.permissions.is_empty() && !permission_covered(&n.permissions, p) {
                return Err(native_err(
                    &format!("{key}.permissions"),
                    &format!(
                        "lists {}, which native.permissions does not allow",
                        go_quote(p)
                    ),
                    "a worker narrows the app's permissions; add it to native.permissions or remove it here",
                ));
            }
        }
        if let Some(r) = &w.restart {
            if !r.policy.is_empty() && !one_of(&r.policy, NATIVE_WORKER_POLICIES) {
                return Err(native_err(
                    &format!("{key}.restart.policy"),
                    &format!(
                        "must be one of {}, got {}",
                        NATIVE_WORKER_POLICIES.join(", "),
                        go_quote(&r.policy)
                    ),
                    "\"never\" leaves an exited worker stopped, \"onFailure\" restarts a crash, \"always\" restarts every exit",
                ));
            }
            if r.max < 0 || r.backoff_ms < 0 {
                return Err(native_err(
                    &format!("{key}.restart"),
                    "max and backoffMs must be >= 0",
                    "omit them for the defaults (5 restarts, 200 ms)",
                ));
            }
        }
    }
    let mut seen = std::collections::HashSet::new();
    for (i, e) in n.extensions.iter().enumerate() {
        let key = format!("extensions[{i}]");
        let cleaned = crate::paths::clean(e);
        if e.is_empty() || crate::paths::is_abs(e) || cleaned.starts_with("..") {
            return Err(native_err(
                &key,
                &format!(
                    "must be a directory inside the project, got {}",
                    go_quote(e)
                ),
                "list the folder of an unpacked extension, for example \"./extensions/dark\"",
            ));
        }
        let base = crate::paths::base(e);
        if !seen.insert(base.clone()) {
            return Err(native_err(
                &key,
                &format!("two extensions are named {}", go_quote(&base)),
                "extensions are loaded by their folder name; rename one",
            ));
        }
    }
    if let Some(a) = &n.automation
        && (a.port < 0 || a.port > 65535)
    {
        return Err(native_err(
            "automation.port",
            &format!("must be a TCP port, got {}", a.port),
            "omit it for 9222",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checked(renderer: &str, window: &str) -> Result<Vec<String>, String> {
        let native = NativeConfig {
            app_id: "com.example.app".into(),
            renderer: renderer.into(),
            renderer_window: window.into(),
            ..NativeConfig::default()
        };
        let config = Config {
            native: Some(native),
            ..Config::default()
        };
        config.validate_native()
    }

    #[test]
    fn the_renderer_and_its_window() {
        for (renderer, window) in [
            ("", ""),
            ("webview", ""),
            ("native", ""),
            ("native", "gpui"),
        ] {
            assert_eq!(checked(renderer, window), Ok(Vec::new()));
        }
        let e = checked("gtk", "").expect_err("no such renderer");
        assert!(
            e.starts_with("native.renderer must be one of webview, native, got \"gtk\"\n  hint: "),
            "{e}"
        );
        let e = checked("native", "metal").expect_err("no such window");
        assert!(
            e.starts_with("native.rendererWindow must be one of cpu, gpui"),
            "{e}"
        );
        let warnings = checked("", "cpu").expect("only a warning");
        assert!(
            warnings[0].contains("the webview ignores it"),
            "{warnings:?}"
        );
    }
}
