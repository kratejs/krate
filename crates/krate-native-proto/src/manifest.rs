//! `app.json`, the description of a built app that the shell runs.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use serde::{Deserialize, Deserializer, Serialize};

use crate::chrome;
use crate::permission::{PermissionSet, PermissionTable, UnknownPermission};
use crate::route;
use crate::worker::WorkerSpec;

/// The name of the manifest inside an app directory.
pub const MANIFEST_FILE: &str = "app.json";
/// The largest app icon the shell reads.
pub const MAX_ICON: usize = 4 << 20;
const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

/// Kinds a media policy covers.
pub const MEDIA_KINDS: [&str; 6] = [
    "camera",
    "microphone",
    "screen",
    "location",
    "notifications",
    "clipboardRead",
];
pub const HOST_CHILD_RUNTIMES: [&str; 4] = ["node", "bun", "deno", "scriptc"];

/// Reads `null` as the default value: Go writes empty lists that way.
pub(crate) fn nil<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::deserialize(d)?.unwrap_or_default())
}

/// These choose the renderer of one run, for tests.
pub const RENDERER_VAR: &str = "KRATE_NATIVE_RENDERER";
pub const RENDERER_WINDOW_VAR: &str = "KRATE_NATIVE_WINDOW";

fn check_renderer(renderer: &str, window: &str) -> Result<(), String> {
    if !["", "webview", "native"].contains(&renderer) {
        return Err(format!("renderer {renderer:?} must be webview or native"));
    }
    if !["", "cpu", "gpui"].contains(&window) {
        return Err(format!("rendererWindow {window:?} must be cpu or gpui"));
    }
    Ok(())
}

fn is_default<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

/// Declares a manifest block: every field may be missing or null, and a field
/// marked `is_default` is left out when it holds its default.
macro_rules! block {
    ($(#[$meta:meta])* pub struct $name:ident {
        $($(#[$fmeta:meta])* $field:ident: $ty:ty $(= $omit:literal)?,)*
    }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
        #[serde(rename_all = "camelCase", default)]
        pub struct $name {
            $($(#[$fmeta])* #[serde(deserialize_with = "nil")]
              $(#[serde(skip_serializing_if = $omit)])?
              pub $field: $ty,)*
        }
    };
}

block! {
    pub struct Manifest {
        app_id: String,
        product_name: String,
        version: String,
        window: WindowSpec,
        mac: Option<MacSpec> = "is_default",
        /// The built UI, relative to the app directory.
        assets: String,
        fallbacks: Vec<Fallback>,
        #[serde(rename = "hostjs")]
        host_js: Option<HostJsSpec> = "is_default",
        #[serde(rename = "gohost")]
        go_host: Option<GoHostSpec> = "is_default",
        #[serde(rename = "rusthost")]
        rust_host: Option<GoHostSpec> = "is_default",
        #[serde(rename = "hostchildren")]
        host_children: Vec<HostChildSpec> = "is_default",
        workers: Vec<WorkerSpec> = "is_default",
        /// What pages may use of the SDK. Empty means the default set, unless
        /// `strict_permissions` is set.
        permissions: Vec<String> = "is_default",
        strict_permissions: bool = "is_default",
        plugins: Vec<String> = "is_default",
        updater: Option<UpdaterSpec> = "is_default",
        memory: String = "is_default",
        /// Absent in an app that was not scanned: every feature stays on.
        features: Option<Features> = "is_default",
        single_instance: bool = "is_default",
        media: Option<MediaSpec> = "is_default",
        automation: Option<AutomationSpec> = "is_default",
        extensions: Vec<String> = "is_default",
        icon: String = "is_default",
        /// What draws the pages: `webview`, also when empty, or the name of a
        /// backend that the shell was linked with.
        renderer: String = "is_default",
        /// The kind of window of a backend that has several.
        renderer_window: String = "is_default",
        logic: Option<LogicSpec> = "is_default",
        debug: bool,
    }
}

block! {
    /// The compiled code of the pages, which a renderer without a JavaScript
    /// engine needs.
    pub struct LogicSpec {
        /// The file name of the library.
        library: String,
        pages: i64,
        /// How many of the pages run compiled code.
        native: i64,
    }
}

block! {
    pub struct WindowSpec {
        title: String,
        width: i64,
        height: i64,
        resizable: Option<bool> = "is_default",
        /// The route to open.
        path: String,
        /// Limits the page of the main window to a part of the app's
        /// permissions. An empty list leaves it nothing.
        permissions: Option<Vec<String>> = "is_default",
        /// Closing the last window hides it instead of quitting.
        keep_alive: bool = "is_default",
        context_menu: String = "is_default",
        chrome: Option<ChromeSpec> = "is_default",
    }
}

block! {
    pub struct ChromeSpec {
        title_bar: String = "is_default",
        transparent: bool = "is_default",
        backdrop: String = "is_default",
        vibrancy: String = "is_default",
        title_bar_overlay: Option<OverlaySpec> = "is_default",
        traffic_light_position: Option<PointSpec> = "is_default",
        tabbing_identifier: String = "is_default",
        tabbing_mode: String = "is_default",
    }
}

block! {
    pub struct OverlaySpec {
        color: String = "is_default",
        symbol_color: String = "is_default",
        height: i64 = "is_default",
    }
}

block! {
    pub struct PointSpec {
        x: i64,
        y: i64,
    }
}

block! {
    pub struct MacSpec {
        /// No dock icon and no application menu.
        agent: bool = "is_default",
    }
}

block! {
    pub struct Fallback {
        pattern: String,
        file: String,
    }
}

block! {
    pub struct HostJsSpec {
        bundle: String,
        map: String,
        /// Heap limit in MiB; 0 takes the memory profile's.
        #[serde(rename = "memoryMB")]
        memory_mb: i64 = "is_default",
    }
}

block! {
    /// The program of the host code in Go or in Rust.
    pub struct GoHostSpec {
        binary: String,
        /// The hash of the program, when it is in the file of the app.
        sha256: String = "is_default",
        funcs: Vec<String>,
        streams: Vec<String>,
        signals: Vec<String>,
    }
}

block! {
    pub struct HostChildSpec {
        runtime: String,
        /// The script when `command` is set, an executable otherwise.
        entry: String,
        map: String = "is_default",
        /// Starts a script; `{entry}` stands for its absolute path.
        command: Vec<String> = "is_default",
        funcs: Vec<String>,
        streams: Vec<String>,
        signals: Vec<String>,
    }
}

block! {
    pub struct UpdaterSpec {
        url: String,
        public_key: String,
        channel: String = "is_default",
        max_starts: i64 = "is_default",
        health_timeout: i64 = "is_default",
        /// `auto`, or `app` when the app calls `markHealthy` itself.
        confirm: String = "is_default",
    }
}

block! {
    pub struct Features {
        media: bool,
        webaudio: bool,
        webgl: bool,
        webrtc: bool,
        spellcheck: bool,
    }
}

block! {
    pub struct MediaSpec {
        policy: BTreeMap<String, String> = "is_default",
        no_remember: bool = "is_default",
        uses: Vec<String> = "is_default",
    }
}

block! {
    pub struct AutomationSpec {
        port: i64 = "is_default",
    }
}

/// How hard the shell works to keep memory low.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MemoryProfile {
    Performance,
    #[default]
    Balanced,
    Minimal,
}

impl MemoryProfile {
    /// Unknown names mean the default.
    pub fn parse(s: &str) -> Self {
        match s {
            "performance" => Self::Performance,
            "minimal" => Self::Minimal,
            _ => Self::Balanced,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Performance => "performance",
            Self::Balanced => "balanced",
            Self::Minimal => "minimal",
        }
    }

    /// The heap limit of the TypeScript host in MiB.
    pub fn host_memory_mb(self) -> i64 {
        match self {
            Self::Performance => 256,
            Self::Balanced => 64,
            Self::Minimal => 32,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ContextMenuMode {
    #[default]
    Default,
    None,
    /// The click is reported and the app answers with a menu.
    Custom,
}

impl ContextMenuMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "" | "default" => Some(Self::Default),
            "none" => Some(Self::None),
            "custom" => Some(Self::Custom),
            _ => None,
        }
    }
}

/// Reports whether `p` is a relative path that stays inside its base.
pub fn is_local(p: &str) -> bool {
    let windows = cfg!(windows);
    if p.is_empty() || p.starts_with('/') || p.contains('\0') {
        return false;
    }
    if windows && (p.starts_with('\\') || p.contains(':')) {
        return false;
    }
    let mut depth = 0i32;
    for part in p.split(|c| c == '/' || (windows && c == '\\')) {
        match part {
            "" | "." => {}
            ".." => depth -= 1,
            _ if windows && reserved_on_windows(part) => return false,
            _ => depth += 1,
        }
        if depth < 0 {
            return false;
        }
    }
    true
}

fn reserved_on_windows(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or(part).trim_end_matches(' ');
    let upper = stem.to_ascii_uppercase();
    let numbered = |prefix: &str| {
        upper
            .strip_prefix(prefix)
            .is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit())
    };
    ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&upper.as_str())
        || numbered("COM")
        || numbered("LPT")
}

fn local(field: &str, p: &str) -> Result<(), String> {
    if p.is_empty() {
        return Err(format!("{field} is required"));
    }
    if !is_local(p) {
        return Err(format!(
            "{field} {p:?} must be a relative path inside the app directory"
        ));
    }
    Ok(())
}

/// Whether `s` can be a native plugin's name.
pub fn valid_plugin_name(s: &str) -> bool {
    (2..=40).contains(&s.len())
        && s.starts_with(|c: char| c.is_ascii_lowercase())
        && s.split('-').all(|w| {
            !w.is_empty()
                && w.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        })
}

fn valid_app_id(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_alphanumeric())
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

fn default_to(field: &mut String, value: &str) {
    if field.is_empty() {
        value.clone_into(field);
    }
}

fn add_exe(path: &mut String) {
    if cfg!(windows) && !path.to_ascii_lowercase().ends_with(".exe") {
        path.push_str(".exe");
    }
}

fn no_empty_ids(field: &str, lists: [&[String]; 3]) -> Result<(), String> {
    if lists.iter().any(|l| l.iter().any(String::is_empty)) {
        return Err(format!("{field}: empty function id"));
    }
    Ok(())
}

impl Manifest {
    /// Parses and checks a manifest and fills in defaults. `name` is the file
    /// name for messages. `table` knows the app's plugin permissions.
    pub fn parse(json: &[u8], name: &str, table: &Arc<PermissionTable>) -> Result<Self, String> {
        let mut m: Self = serde_json::from_slice(json).map_err(|e| format!("{name}: {e}"))?;
        m.normalize(table).map_err(|e| format!("{name}: {e}"))?;
        Ok(m)
    }

    /// The permissions the app grants.
    pub fn permission_set(
        &self,
        table: &Arc<PermissionTable>,
    ) -> Result<PermissionSet, UnknownPermission> {
        if self.strict_permissions && self.permissions.is_empty() {
            return Ok(table.none());
        }
        table.parse(&self.permissions)
    }

    /// What draws the pages, and in what kind of window. `var` reads the
    /// environment, which has the last word in a run.
    pub fn renderer_choice(
        &self,
        var: impl Fn(&str) -> Option<String>,
    ) -> Result<(String, String), String> {
        let pick = |name: &str, own: &str, default: &str| {
            let given = var(name).filter(|v| !v.is_empty());
            let value = given.unwrap_or_else(|| own.to_owned());
            if value.is_empty() {
                default.into()
            } else {
                value
            }
        };
        let renderer: String = pick(RENDERER_VAR, &self.renderer, "webview");
        let window: String = pick(RENDERER_WINDOW_VAR, &self.renderer_window, "cpu");
        check_renderer(&renderer, &window)
            .map_err(|e| format!("{e} (from app.json or {RENDERER_VAR}, {RENDERER_WINDOW_VAR})"))?;
        Ok((renderer, window))
    }

    pub fn memory_profile(&self) -> MemoryProfile {
        MemoryProfile::parse(&self.memory)
    }

    /// The optional webview features to keep on.
    pub fn webview_features(&self) -> Features {
        self.features.clone().unwrap_or(Features {
            media: true,
            webaudio: true,
            webgl: true,
            webrtc: true,
            spellcheck: true,
        })
    }

    fn normalize(&mut self, table: &Arc<PermissionTable>) -> Result<(), String> {
        if !valid_app_id(&self.app_id) {
            return Err(format!(
                "appId {:?} must be a reverse-DNS style id such as com.acme.app",
                self.app_id
            ));
        }
        default_to(&mut self.product_name, &self.app_id);
        self.window.normalize(&self.product_name)?;
        if let Some(n) = self.plugins.iter().find(|n| !valid_plugin_name(n)) {
            return Err(format!("plugins: {n:?} is not a valid plugin name"));
        }
        self.check_permissions(table)?;
        if let Some(media) = &self.media {
            for (kind, policy) in &media.policy {
                if !MEDIA_KINDS.contains(&kind.as_str()) {
                    return Err(format!("media.policy has unknown kind {kind:?}"));
                }
                if !["prompt", "allow", "deny"].contains(&policy.as_str()) {
                    return Err(format!(
                        "media.policy.{kind} must be prompt, allow or deny, got {policy:?}"
                    ));
                }
            }
        }
        if let Some(a) = &self.automation
            && !(0..=65535).contains(&a.port)
        {
            return Err(format!("automation.port {} is not a port", a.port));
        }
        if !self.icon.is_empty() {
            local("icon", &self.icon)?;
        }
        let mut names = HashSet::new();
        for (i, e) in self.extensions.iter().enumerate() {
            local(&format!("extensions[{i}]"), e)?;
            let name = extension_name(e);
            if !names.insert(name) {
                return Err(format!(
                    "extensions[{i}]: two extensions are named {name:?}"
                ));
            }
        }
        if !["", "balanced", "minimal", "performance"].contains(&self.memory.as_str()) {
            return Err(format!(
                "memory {:?} must be balanced, minimal or performance",
                self.memory
            ));
        }
        check_renderer(&self.renderer, &self.renderer_window)?;
        default_to(&mut self.assets, "dist");
        local("assets", &self.assets)?;
        for (i, f) in self.fallbacks.iter().enumerate() {
            route::check_pattern(&f.pattern).map_err(|e| format!("fallbacks[{i}]: {e}"))?;
            local(&format!("fallbacks[{i}].file"), &f.file)?;
        }
        if let Some(h) = &self.host_js {
            if h.memory_mb < 0 {
                return Err(format!(
                    "hostjs.memoryMB {} must not be negative",
                    h.memory_mb
                ));
            }
            local("hostjs.bundle", &h.bundle)?;
            if !h.map.is_empty() {
                local("hostjs.map", &h.map)?;
            }
        }
        let hosts = [
            ("gohost", &mut self.go_host),
            ("rusthost", &mut self.rust_host),
        ];
        for (field, host) in hosts {
            if let Some(h) = host {
                local(&format!("{field}.binary"), &h.binary)?;
                add_exe(&mut h.binary);
                no_empty_ids(field, [&h.funcs, &h.streams, &h.signals])?;
            }
        }
        let mut entries = HashSet::new();
        for (i, h) in self.host_children.iter_mut().enumerate() {
            let field = format!("hostchildren[{i}]");
            h.normalize(&field)?;
            if !entries.insert(h.entry.clone()) {
                return Err(format!("{field}.entry {:?} is listed twice", h.entry));
            }
        }
        Ok(())
    }

    fn check_permissions(&self, table: &Arc<PermissionTable>) -> Result<(), String> {
        let set = self
            .permission_set(table)
            .map_err(|e| format!("permissions: {e}"))?;
        let subset = |field: &str, list: &[String]| {
            table
                .expand_all(list)
                .map_err(|e| format!("{field}: {e}"))?;
            match list.iter().find(|n| !set.allows(n)) {
                Some(n) => Err(format!("{field}: {n:?} is not in the app's permissions")),
                None => Ok(()),
            }
        };
        if let Some(list) = &self.window.permissions {
            subset("window.permissions", list)?;
        }
        let mut names = HashSet::new();
        for (i, w) in self.workers.iter().enumerate() {
            w.validate().map_err(|e| format!("workers[{i}]: {e}"))?;
            if !names.insert(&w.name) {
                return Err(format!("workers[{i}]: {:?} is declared twice", w.name));
            }
            local(&format!("workers[{i}].entry"), &w.entry)?;
            subset(&format!("workers[{i}].permissions"), &w.permissions)?;
        }
        Ok(())
    }
}

/// The name an extension is addressed by: the last part of its path.
pub fn extension_name(path: &str) -> &str {
    path.trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(path)
}

/// Checks the bytes of an app icon.
pub fn check_icon(name: &str, data: &[u8]) -> Result<(), String> {
    if data.len() > MAX_ICON {
        return Err(format!(
            "icon: {name} is larger than {} MiB",
            MAX_ICON >> 20
        ));
    }
    if !data.starts_with(PNG_SIGNATURE) {
        return Err(format!("icon: {name} is not a PNG"));
    }
    Ok(())
}

impl WindowSpec {
    fn normalize(&mut self, product: &str) -> Result<(), String> {
        default_to(&mut self.title, product);
        if self.width <= 0 {
            self.width = 1024;
        }
        if self.height <= 0 {
            self.height = 768;
        }
        default_to(&mut self.path, "/");
        if !self.path.starts_with('/') {
            return Err(format!("window.path {:?} must start with /", self.path));
        }
        if let Some(c) = &self.chrome {
            c.validate().map_err(|e| format!("window.chrome: {e}"))?;
        }
        if ContextMenuMode::parse(&self.context_menu).is_none() {
            return Err(format!(
                "window.contextMenu must be \"default\", \"none\" or \"custom\", got {:?}",
                self.context_menu
            ));
        }
        Ok(())
    }

    pub fn is_resizable(&self) -> bool {
        self.resizable.unwrap_or(true)
    }
}

impl ChromeSpec {
    pub fn validate(&self) -> Result<(), String> {
        let bar = &self.title_bar;
        if !bar.is_empty() && !chrome::TITLE_BARS.contains(&bar.as_str()) {
            return Err(format!(
                "titleBar {bar:?} must be one of {}",
                chrome::TITLE_BARS.join(", ")
            ));
        }
        let b = &self.backdrop;
        if !b.is_empty() && chrome::value_of(&chrome::BACKDROPS, b).is_none() {
            return Err(format!(
                "backdrop {b:?} must be one of {}",
                chrome::names(&chrome::BACKDROPS)
            ));
        }
        let v = &self.vibrancy;
        if !v.is_empty() && chrome::value_of(&chrome::VIBRANCIES, v).is_none() {
            return Err(format!(
                "vibrancy {v:?} must be one of {}",
                chrome::names(&chrome::VIBRANCIES)
            ));
        }
        if let Some(o) = &self.title_bar_overlay {
            o.validate()?;
        }
        if let Some(p) = &self.traffic_light_position
            && !((0..=1000).contains(&p.x) && (0..=1000).contains(&p.y))
        {
            return Err(format!(
                "trafficLightPosition ({}, {}) is out of range 0..1000",
                p.x, p.y
            ));
        }
        let mode = &self.tabbing_mode;
        if !mode.is_empty() && chrome::value_of(&chrome::TABBING_MODES, mode).is_none() {
            return Err(format!(
                "tabbingMode {mode:?} must be auto, preferred or disallowed"
            ));
        }
        if self.tabbing_identifier.chars().count() > 128 {
            return Err("tabbingIdentifier is longer than 128 characters".into());
        }
        Ok(())
    }

    /// Whether every page gets the drag region script: a window without the
    /// native title bar almost always draws its own.
    pub fn needs_script(&self) -> bool {
        self.transparent || !matches!(self.title_bar.as_str(), "" | "native")
    }
}

impl OverlaySpec {
    pub fn validate(&self) -> Result<(), String> {
        if !(0..=chrome::MAX_OVERLAY_HEIGHT).contains(&self.height) {
            return Err(format!(
                "titleBarOverlay.height {} is out of range 0..{}",
                self.height,
                chrome::MAX_OVERLAY_HEIGHT
            ));
        }
        for (field, color) in [("color", &self.color), ("symbolColor", &self.symbol_color)] {
            if !color.is_empty() {
                chrome::parse_color(color).map_err(|e| format!("titleBarOverlay.{field}: {e}"))?;
            }
        }
        Ok(())
    }
}

impl HostChildSpec {
    fn normalize(&mut self, field: &str) -> Result<(), String> {
        if !HOST_CHILD_RUNTIMES.contains(&self.runtime.as_str()) {
            return Err(format!(
                "{field}.runtime {:?} must be one of {}",
                self.runtime,
                HOST_CHILD_RUNTIMES.join(", ")
            ));
        }
        local(&format!("{field}.entry"), &self.entry)?;
        if self.command.is_empty() {
            add_exe(&mut self.entry);
        } else if self.command[0].is_empty() || !self.command.iter().any(|c| c == "{entry}") {
            return Err(format!(
                "{field}.command must name a program and contain {{entry}}"
            ));
        }
        if !self.map.is_empty() {
            local(&format!("{field}.map"), &self.map)?;
        }
        no_empty_ids(field, [&self.funcs, &self.streams, &self.signals])
    }
}
