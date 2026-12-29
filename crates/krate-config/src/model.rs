//! The config types, field for field with Go's `internal/config` (field
//! order and json tags decide the output of `krate config`).

use crate::gotype::{Any, Dec, DecodeError, GoMap, GoType, NilVec, Ty, unmarshal};
use crate::json::Json;
use crate::{go_struct, go_struct_impl};

go_struct! {
    pub struct DevServer as "config.DevServer" {
        pub port: i64 => "port";
        pub open: bool => "open";
        /// `krate dev --qr`; command line only.
        pub qr: bool => -;
        /// `krate dev --repl`; command line only.
        pub repl: bool => -;
        /// Set by `krate dev --port`; command line only.
        pub port_fixed: bool => -;
        pub overlay: Option<bool> => "overlay", omitempty;
        pub toolbar: Option<bool> => "toolbar", omitempty;
        pub host: String => "host", omitempty;
        pub editor: String => "editor", omitempty;
        pub proxy: GoMap<String> => "proxy", omitempty;
        pub source_locations: bool => "sourceLocations", omitempty;
    }
}
go_struct_impl!(DevServer);

go_struct! {
    pub struct LogsConfig as "config.LogsConfig" {
        pub enabled: bool => "enabled", omitempty;
        pub dir: String => "dir", omitempty;
        pub keep: i64 => "keep", omitempty;
    }
}
go_struct_impl!(LogsConfig);

go_struct! {
    pub struct ServerConfig as "config.ServerConfig" {
        pub host: String => "host", omitempty;
        pub port: i64 => "port", omitempty;
        pub max_body_size: i64 => "maxBodySize", omitempty;
        pub trust_proxy: bool => "trustProxy", omitempty;
        pub trust_proxy_set: bool => -;
        pub trusted_proxies: i64 => "trustedProxies", omitempty;
        pub shutdown_timeout: i64 => "shutdownTimeout", omitempty;
    }
}
go_struct_impl!(ServerConfig);

go_struct! {
    pub struct CorsConfig as "config.CORSConfig" {
        pub enabled: bool => "enabled", omitempty;
        pub origins: Vec<String> => "origins", omitempty;
        pub methods: Vec<String> => "methods", omitempty;
        pub headers: Vec<String> => "headers", omitempty;
        pub credentials: bool => "credentials", omitempty;
        pub max_age: i64 => "maxAge", omitempty;
    }
}
go_struct_impl!(CorsConfig);

go_struct! {
    pub struct SidecarConfig as "config.SidecarConfig" {
        pub command: String => "command", omitempty;
        pub args: Vec<String> => "args", omitempty;
        pub cwd: String => "cwd", omitempty;
        pub env: GoMap<String> => "env", omitempty;
        pub port: i64 => "port", omitempty;
        pub target: String => "target", omitempty;
        pub prefix: String => "prefix", omitempty;
    }
}
go_struct_impl!(SidecarConfig);

go_struct! {
    pub struct ApiConfig as "config.APIConfig" {
        pub sidecar: Option<SidecarConfig> => "sidecar", omitempty;
    }
}
go_struct_impl!(ApiConfig);

go_struct! {
    pub struct PluginConfig as "config.PluginConfig" {
        pub name: String => "name";
        pub module: String => "module";
        pub order: i64 => "order", omitempty;
        pub options: GoMap<Any> => "options", omitempty;
    }
}
go_struct_impl!(PluginConfig);

go_struct! {
    /// The tailwind block. `enabled_set`/`preflight_set` record that the
    /// config set those keys itself.
    pub struct TailwindCfg as "config.plain" {
        pub enabled: bool => "enabled", omitempty;
        pub enabled_set: bool => -;
        pub scan_dirs: Vec<String> => "scanDirs", omitempty;
        pub content: Vec<String> => "content", omitempty;
        pub preflight: bool => "preflight", omitempty;
        pub preflight_set: bool => -;
        pub strict: bool => "strict", omitempty;
        pub dark_mode: String => "darkMode", omitempty;
        pub execute_config: bool => "executeConfig", omitempty;
    }
}

impl GoType for TailwindCfg {
    fn ty() -> Ty {
        static INFO: crate::gotype::StructInfo = TailwindCfg::INFO;
        Ty::Struct(&INFO)
    }
    fn go_type() -> String {
        "config.TailwindCfg".into()
    }
    fn decode(&mut self, v: &Json, d: &mut Dec) -> Result<(), DecodeError> {
        let mut inner = Dec::new();
        let r = self
            .decode_fields(v, &mut inner)
            .and_then(|()| inner.finish());
        if let Err(e) = r {
            return Err(d.fatal(e));
        }
        if let Json::Object(_) = v {
            if v.get("enabled").is_some_and(|x| *x != Json::Null) {
                self.enabled_set = true;
            }
            if v.get("preflight").is_some_and(|x| *x != Json::Null) {
                self.preflight_set = true;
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

/// A string or an array of strings in JSON.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StringList(pub Vec<String>);

impl GoType for StringList {
    fn ty() -> Ty {
        Ty::Slice(String::ty)
    }
    fn go_type() -> String {
        "config.StringList".into()
    }
    fn decode(&mut self, v: &Json, d: &mut Dec) -> Result<(), DecodeError> {
        match v {
            Json::Null => self.0.clear(),
            Json::String(s) => self.0 = vec![s.clone()],
            other => {
                let mut arr: Vec<String> = Vec::new();
                if let Err(e) = unmarshal(other, &mut arr) {
                    return Err(d.fatal(e));
                }
                self.0 = arr;
            }
        }
        Ok(())
    }
    fn encode(&self) -> Json {
        self.0.encode()
    }
    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

go_struct! {
    pub struct HighlightConfig as "config.HighlightConfig" {
        pub languages: StringList => "languages", omitempty;
    }
}
go_struct_impl!(HighlightConfig);

go_struct! {
    pub struct CspConfig as "config.CSPConfig" {
        pub enabled: bool => "enabled", omitempty;
        pub directive: String => "directive", omitempty;
    }
}
go_struct_impl!(CspConfig);

go_struct! {
    pub struct CacheConfig as "config.CacheConfig" {
        pub adapter: String => "adapter", omitempty;
        pub url: String => "url", omitempty;
        pub url_env: String => "urlEnv", omitempty;
        pub prefix: String => "prefix", omitempty;
        pub timeout_ms: i64 => "timeoutMs", omitempty;
        pub ttl_seconds: i64 => "ttlSeconds", omitempty;
        pub options: GoMap<Any> => "options", omitempty;
    }
}
go_struct_impl!(CacheConfig);

go_struct! {
    pub struct ReactConfig as "config.ReactConfig" {
        pub islands: Vec<String> => "islands", omitempty;
    }
}
go_struct_impl!(ReactConfig);

go_struct! {
    pub struct SsrConfig as "config.SSRConfig" {
        pub renderer_port: i64 => "rendererPort", omitempty;
        pub timeout: i64 => "timeout", omitempty;
        pub max_cache_size: i64 => "maxCacheSize", omitempty;
        pub cache_memory: i64 => "cacheMemory", omitempty;
        pub node_heap_limit: i64 => "nodeHeapLimit", omitempty;
        pub middleware_runtime: String => "middlewareRuntime", omitempty;
        pub api_runtime: String => "apiRuntime", omitempty;
        pub scriptc_strict: bool => "scriptcStrict", omitempty;
        pub api_workers: i64 => "apiWorkers", omitempty;
        pub api_route_workers: GoMap<i64> => "apiRouteWorkers", omitempty;
        pub api_isolation: bool => "apiIsolation", omitempty;
        pub node_workers: i64 => "nodeWorkers", omitempty;
        pub ssr_runtime: String => "ssrRuntime", omitempty;
        pub renderer_workers: i64 => "rendererWorkers", omitempty;
        pub streaming: bool => "streaming", omitempty;
    }
}
go_struct_impl!(SsrConfig);

/// Whether a runtime setting names the engine in the server's own process.
/// "quickjs" is its old name.
pub fn is_embedded_runtime(name: &str) -> bool {
    name.eq_ignore_ascii_case("opon") || name.eq_ignore_ascii_case("quickjs")
}

impl SsrConfig {
    /// The runtime of the sidecar process, for what does not run in the
    /// server's own: `ssrRuntime`, else the other two, else Node.
    pub fn sidecar_runtime(&self) -> &str {
        if !is_embedded_runtime(&self.ssr_runtime) {
            return &self.ssr_runtime;
        }
        [&self.api_runtime, &self.middleware_runtime]
            .into_iter()
            .find(|r| matches!(r.to_ascii_lowercase().as_str(), "node" | "bun" | "deno"))
            .map_or("node", String::as_str)
    }
}

go_struct! {
    pub struct PathAlias as "config.PathAlias" {
        pub prefix: String => "prefix";
        pub targets: NilVec<String> => "targets";
    }
}
go_struct_impl!(PathAlias);

/// pathAliases: an array of { prefix, targets } or a tsconfig-style object.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PathAliases(pub Vec<PathAlias>);

impl GoType for PathAliases {
    fn ty() -> Ty {
        Ty::Slice(PathAlias::ty)
    }
    fn go_type() -> String {
        "config.PathAliases".into()
    }
    fn decode(&mut self, v: &Json, d: &mut Dec) -> Result<(), DecodeError> {
        match v {
            Json::Null => {
                self.0.clear();
                Ok(())
            }
            Json::Array(_) => {
                let mut arr: Vec<PathAlias> = Vec::new();
                unmarshal(v, &mut arr).map_err(|e| d.fatal(e))?;
                self.0 = arr;
                Ok(())
            }
            Json::Object(pairs) => {
                // Go ranges over a map here (random order); keys are sorted.
                let mut map = std::collections::BTreeMap::new();
                for (k, raw) in pairs {
                    map.insert(k.clone(), raw.clone());
                }
                let mut out = Vec::new();
                for (prefix, raw) in map {
                    let targets = match &raw {
                        Json::String(s) => vec![s.clone()],
                        Json::Array(_) => {
                            let mut t: Vec<String> = Vec::new();
                            unmarshal(&raw, &mut t).map_err(|e| d.fatal(e))?;
                            t
                        }
                        _ => {
                            return Err(d.fatal(DecodeError::Msg(format!(
                                "pathAliases value for {} must be a string or string[]",
                                crate::json::go_quote(&prefix)
                            ))));
                        }
                    };
                    if !targets.is_empty() {
                        out.push(PathAlias {
                            prefix,
                            targets: NilVec(Some(targets)),
                        });
                    }
                }
                self.0 = out;
                Ok(())
            }
            _ => Err(d.fatal(DecodeError::Msg(
                "pathAliases must be an object or an array of { prefix, targets }".into(),
            ))),
        }
    }
    fn encode(&self) -> Json {
        self.0.encode()
    }
    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

go_struct! {
    /// A redirect, rewrite or header rule condition.
    pub struct RouteCondition as "routesource.Condition" {
        pub type_: String => "type";
        pub key: String => "key", omitempty;
        pub value: String => "value", omitempty;
    }
}
go_struct_impl!(RouteCondition);

go_struct! {
    pub struct Redirect as "config.Redirect" {
        pub source: String => "source";
        pub destination: String => "destination";
        pub permanent: bool => "permanent";
        pub status_code: i64 => "statusCode", omitempty;
        pub has: Vec<RouteCondition> => "has", omitempty;
        pub missing: Vec<RouteCondition> => "missing", omitempty;
        pub base_path: Option<bool> => "basePath", omitempty;
    }
}
go_struct_impl!(Redirect);

impl Redirect {
    /// The HTTP status the redirect answers with.
    pub fn status(&self) -> i64 {
        if self.status_code != 0 {
            self.status_code
        } else if self.permanent {
            301
        } else {
            302
        }
    }

    pub fn in_base_path(&self) -> bool {
        self.base_path.unwrap_or(true)
    }
}

/// Whether code is a status a redirect rule may use.
pub fn is_redirect_status(code: i64) -> bool {
    matches!(code, 301 | 302 | 303 | 307 | 308)
}

go_struct! {
    pub struct Rewrite as "config.Rewrite" {
        pub source: String => "source";
        pub destination: String => "destination";
        pub has: Vec<RouteCondition> => "has", omitempty;
        pub missing: Vec<RouteCondition> => "missing", omitempty;
    }
}
go_struct_impl!(Rewrite);

go_struct! {
    pub struct SeoConfig as "config.SEOConfig" {
        pub base_url: String => "baseUrl", omitempty;
        pub site_name: String => "siteName", omitempty;
        pub description: String => "description", omitempty;
        pub image: String => "image", omitempty;
        pub title_template: String => "titleTemplate", omitempty;
        pub twitter: String => "twitter", omitempty;
        pub theme_color: String => "themeColor", omitempty;
        pub locale: String => "locale", omitempty;
        pub icon: String => "icon", omitempty;
    }
}
go_struct_impl!(SeoConfig);

/// HTML attributes for <html> or <body>.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AttrMap(pub GoMap<String>);

impl GoType for AttrMap {
    fn ty() -> Ty {
        Ty::Map(String::ty)
    }
    fn go_type() -> String {
        "config.AttrMap".into()
    }
    fn decode(&mut self, v: &Json, d: &mut Dec) -> Result<(), DecodeError> {
        let mut raw: GoMap<Any> = GoMap::default();
        if let Err(e) = unmarshal(v, &mut raw) {
            return Err(d.fatal(DecodeError::wrap("expected an object of attributes: ", e)));
        }
        let map = raw.0.unwrap_or_default();
        match attr_map_from(&map) {
            Ok(m) => {
                *self = m;
                Ok(())
            }
            Err(msg) => Err(d.fatal(DecodeError::Msg(msg))),
        }
    }
    fn encode(&self) -> Json {
        self.0.encode()
    }
    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Go's AttrMapFrom. Keys are checked in sorted order (Go's map order is
/// random, so only the first invalid key can differ).
pub fn attr_map_from(raw: &std::collections::BTreeMap<String, Any>) -> Result<AttrMap, String> {
    let mut out = std::collections::BTreeMap::new();
    for (k, v) in raw {
        if !valid_attr_name(k) {
            return Err(format!(
                "site attributes: {} is not a valid HTML attribute name (use names like class, lang or data-theme)",
                crate::json::go_quote(k)
            ));
        }
        match v {
            Any::String(s) => {
                out.insert(k.clone(), s.clone());
            }
            Any::Number(f) => {
                out.insert(k.clone(), crate::json::format_float_f(*f));
            }
            Any::Bool(b) => {
                if *b {
                    out.insert(k.clone(), String::new());
                }
            }
            Any::Null => {}
            _ => {
                return Err(format!(
                    "attribute {} must be a string, number or boolean",
                    crate::json::go_quote(k)
                ));
            }
        }
    }
    Ok(AttrMap(GoMap::from_map(out)))
}

fn valid_attr_name(k: &str) -> bool {
    if k.is_empty() {
        return false;
    }
    for (i, c) in k.bytes().enumerate() {
        let alpha = c.is_ascii_alphabetic() || c == b'_' || c == b':';
        if (i == 0 && !alpha) || (!alpha && !c.is_ascii_digit() && c != b'-' && c != b'.') {
            return false;
        }
    }
    true
}

go_struct! {
    pub struct SiteConfig as "config.SiteConfig" {
        pub url: String => "url", omitempty;
        pub name: String => "name", omitempty;
        pub description: String => "description", omitempty;
        pub image: String => "image", omitempty;
        pub title_template: String => "titleTemplate", omitempty;
        pub twitter: String => "twitter", omitempty;
        pub theme_color: String => "themeColor", omitempty;
        pub locale: String => "locale", omitempty;
        pub icon: String => "icon", omitempty;
        pub html_attributes: AttrMap => "htmlAttributes", omitempty;
        pub body_attributes: AttrMap => "bodyAttributes", omitempty;
    }
}
go_struct_impl!(SiteConfig);

impl SiteConfig {
    pub(crate) fn is_zero(&self) -> bool {
        self.url.is_empty()
            && self.name.is_empty()
            && self.description.is_empty()
            && self.image.is_empty()
            && self.title_template.is_empty()
            && self.twitter.is_empty()
            && self.theme_color.is_empty()
            && self.locale.is_empty()
            && self.icon.is_empty()
            && self.html_attributes.0.is_empty()
            && self.body_attributes.0.is_empty()
    }
}

go_struct! {
    pub struct RobotsConfig as "config.RobotsConfig" {
        pub allow: String => "allow", omitempty;
        pub disallow: String => "disallow", omitempty;
        pub sitemap: String => "sitemap", omitempty;
    }
}
go_struct_impl!(RobotsConfig);

go_struct! {
    pub struct I18nConfig as "config.I18nConfig" {
        pub default_locale: String => "defaultLocale", omitempty;
        pub locales: Vec<String> => "locales", omitempty;
        pub locale_labels: GoMap<String> => "localeLabels", omitempty;
        pub routing: String => "routing", omitempty;
    }
}
go_struct_impl!(I18nConfig);

go_struct! {
    pub struct VersionsConfig as "config.VersionsConfig" {
        pub current: String => "current", omitempty;
        pub versions: Vec<String> => "versions", omitempty;
        pub labels: GoMap<String> => "labels", omitempty;
        pub banner: Option<bool> => "banner", omitempty;
    }
}
go_struct_impl!(VersionsConfig);

go_struct! {
    pub struct DceCfg as "config.DceCfg" {
        pub css: Option<bool> => "css", omitempty;
        pub js: Option<bool> => "js", omitempty;
        pub aggressive: Option<bool> => "aggressive", omitempty;
    }
}
go_struct_impl!(DceCfg);

go_struct! {
    pub struct GoApiDep as "config.GoAPIDep" {
        pub path: String => "path";
        pub version: String => "version";
    }
}
go_struct_impl!(GoApiDep);

go_struct! {
    pub struct GoApiReplace as "config.GoAPIReplace" {
        pub from: String => "from";
        pub to: String => "to";
    }
}
go_struct_impl!(GoApiReplace);

go_struct! {
    pub struct GoApiCfg as "config.GoAPICfg" {
        pub enabled: Option<bool> => "enabled", omitempty;
        pub module: String => "module", omitempty;
        pub deps: Vec<GoApiDep> => "deps", omitempty;
        pub replaces: Vec<GoApiReplace> => "replaces", omitempty;
        pub tidy: Option<bool> => "tidy", omitempty;
    }
}
go_struct_impl!(GoApiCfg);

go_struct! {
    pub struct GoDep as "config.GoDep" {
        pub path: String => "path";
        pub version: String => "version";
    }
}
go_struct_impl!(GoDep);

go_struct! {
    pub struct GoExclude as "config.GoExclude" {
        pub path: String => "path";
        pub version: String => "version";
    }
}
go_struct_impl!(GoExclude);

go_struct! {
    pub struct GoReplace as "config.GoReplace" {
        pub from: String => "from";
        pub to: String => "to";
    }
}
go_struct_impl!(GoReplace);

go_struct! {
    pub struct GoCfg as "config.GoCfg" {
        pub enabled: Option<bool> => "enabled", omitempty;
        pub module: String => "module", omitempty;
        pub deps: Vec<GoDep> => "deps", omitempty;
        pub replaces: Vec<GoReplace> => "replaces", omitempty;
        pub exclude: Vec<GoExclude> => "exclude", omitempty;
        pub tidy: Option<bool> => "tidy", omitempty;
        pub component_dirs: Vec<String> => "componentDirs", omitempty;
        pub api_dirs: Vec<String> => "apiDirs", omitempty;
        pub api_enabled: Option<bool> => "apiEnabled", omitempty;
    }
}
go_struct_impl!(GoCfg);

go_struct! {
    pub struct FontsCfg as "config.FontsCfg" {
        pub preload: Option<bool> => "preload", omitempty;
        pub display: String => "display", omitempty;
        pub preload_limit: i64 => "preloadLimit", omitempty;
    }
}
go_struct_impl!(FontsCfg);

go_struct! {
    pub struct CompatConfig as "config.CompatConfig" {
        pub mode: String => "mode", omitempty;
        pub user_agent: bool => "userAgent", omitempty;
    }
}
go_struct_impl!(CompatConfig);

impl CompatConfig {
    /// The normalized compat mode (default "modern").
    pub fn mode_or_default(&self) -> String {
        let m = self.mode.trim().to_lowercase();
        if m.is_empty() { "modern".into() } else { m }
    }
}

go_struct! {
    pub struct CompressConfig as "config.CompressConfig" {
        pub brotli: Option<bool> => "brotli", omitempty;
        pub gzip: Option<bool> => "gzip", omitempty;
    }
}
go_struct_impl!(CompressConfig);

go_struct! {
    pub struct ClientRuntimeConfig as "config.ClientRuntimeConfig" {
        pub exports: String => "exports", omitempty;
    }
}
go_struct_impl!(ClientRuntimeConfig);

go_struct! {
    pub struct MarkdownConfig as "markdown.Config" {
        pub root: String => "root";
        pub gfm: bool => "gfm";
        pub heading_anchors: bool => "headingAnchors";
        pub admonitions: bool => "admonitions";
        pub code_highlight: bool => "codeHighlight";
        pub code_theme: String => "codeTheme";
        /// The dark-mode theme (`codeTheme: { light, dark }`).
        pub code_theme_dark: String => -;
        pub math: bool => "math";
        pub mermaid: bool => "mermaid";
        pub plugins: Vec<String> => "plugins", omitempty;
    }
}

impl MarkdownConfig {
    /// markdown.DefaultConfig().
    pub fn go_default() -> Self {
        MarkdownConfig {
            gfm: true,
            heading_anchors: true,
            admonitions: true,
            code_highlight: true,
            code_theme: "github".into(),
            code_theme_dark: "krate-dark".into(),
            ..Default::default()
        }
    }

    /// Applies a `codeTheme` value: a name for both modes or { light, dark }.
    pub fn set_code_theme(&mut self, v: &Any) -> bool {
        match v {
            Any::String(t) => {
                if !t.is_empty() {
                    self.code_theme = t.clone();
                    self.code_theme_dark = t.clone();
                }
                true
            }
            Any::Object(m) => {
                let mut light = "github".to_string();
                let mut dark = "krate-dark".to_string();
                if let Some(Any::String(s)) = m.get("light")
                    && !s.is_empty()
                {
                    light = s.clone();
                }
                if let Some(Any::String(s)) = m.get("dark")
                    && !s.is_empty()
                {
                    dark = s.clone();
                }
                self.code_theme = light;
                self.code_theme_dark = dark;
                true
            }
            _ => false,
        }
    }
}

impl GoType for MarkdownConfig {
    fn ty() -> Ty {
        static INFO: crate::gotype::StructInfo = MarkdownConfig::INFO;
        Ty::Struct(&INFO)
    }
    fn go_type() -> String {
        "markdown.Config".into()
    }
    fn decode(&mut self, v: &Json, d: &mut Dec) -> Result<(), DecodeError> {
        // Go decodes into struct { *plain; CodeTheme json.RawMessage }: the
        // codeTheme key goes to the raw field, the others to the promoted
        // fields with "plain" in their error path.
        let mut inner = Dec::new();
        let mut theme: Option<Json> = None;
        let r = match v {
            Json::Object(pairs) => {
                let mut rest = Vec::new();
                for (k, val) in pairs {
                    if k == "codeTheme" || k.eq_ignore_ascii_case("codetheme") {
                        theme = Some(val.clone());
                    } else {
                        rest.push((k.clone(), val.clone()));
                    }
                }
                inner.push_prefix("plain");
                let r = self.decode_fields(&Json::Object(rest), &mut inner);
                inner.pop_prefix();
                r
            }
            Json::Null => Ok(()),
            other => {
                inner.type_error(other.kind_word(), Ty::Struct(&ANON_INFO), "struct { *markdown.plain; CodeTheme json.RawMessage \"json:\\\"codeTheme\\\"\" }");
                Ok(())
            }
        };
        if let Err(e) = r.and_then(|()| inner.finish()) {
            return Err(d.fatal(e));
        }
        if let Some(raw) = theme {
            let mut any = Any::Null;
            if let Err(e) = unmarshal(&raw, &mut any) {
                return Err(d.fatal(e));
            }
            self.set_code_theme(&any);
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

static ANON_INFO: crate::gotype::StructInfo = crate::gotype::StructInfo {
    go_name: "",
    fields: &[],
};

go_struct! {
    pub struct ImageRemotePattern as "config.ImageRemotePattern" {
        pub hostname: String => "hostname";
        pub pathname: String => "pathname", omitempty;
        pub protocol: String => "protocol", omitempty;
        pub port: Option<String> => "port", omitempty;
        pub search: Option<String> => "search", omitempty;
    }
}
go_struct_impl!(ImageRemotePattern);

go_struct! {
    pub struct ImagesConfig as "config.ImagesConfig" {
        pub breakpoints: Vec<i64> => "breakpoints", omitempty;
        pub quality: i64 => "quality", omitempty;
        pub sizes: String => "sizes", omitempty;
        pub placeholder: Option<bool> => "placeholder", omitempty;
        pub formats: Vec<String> => "formats", omitempty;
        pub unoptimized: bool => "unoptimized", omitempty;
        pub remote_patterns: Vec<ImageRemotePattern> => "remotePatterns", omitempty;
    }
}
go_struct_impl!(ImagesConfig);

go_struct! {
    pub struct CloudflareDeployConfig as "config.CloudflareDeployConfig" {
        pub cache: bool => "cache", omitempty;
    }
}
go_struct_impl!(CloudflareDeployConfig);

go_struct! {
    pub struct DeployConfig as "config.DeployConfig" {
        pub target: String => "target", omitempty;
        pub options: GoMap<String> => "options", omitempty;
        pub worker: String => "worker", omitempty;
        pub cloudflare: Option<CloudflareDeployConfig> => "cloudflare", omitempty;
    }
}
go_struct_impl!(DeployConfig);

go_struct! {
    pub struct SecurityConfig as "config.SecurityConfig" {
        pub content_type_options: Option<bool> => "contentTypeOptions", omitempty;
        pub frame_options: String => "frameOptions", omitempty;
        pub referrer_policy: String => "referrerPolicy", omitempty;
        pub permissions_policy: String => "permissionsPolicy", omitempty;
        pub hsts: String => "hsts", omitempty;
    }
}
go_struct_impl!(SecurityConfig);

/// Whether a configured security header value means "do not send".
pub fn header_disabled(v: &str) -> bool {
    matches!(v.trim().to_lowercase().as_str(), "off" | "none" | "false")
}

go_struct! {
    pub struct HeaderRule as "config.HeaderRule" {
        pub source: String => "source";
        pub headers: GoMap<String> => "headers";
        pub has: Vec<RouteCondition> => "has", omitempty;
        pub missing: Vec<RouteCondition> => "missing", omitempty;
    }
}

/// A json.RawMessage: the value as written, null included.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RawMessage(pub Option<Json>);

impl GoType for RawMessage {
    fn ty() -> Ty {
        Ty::Slice(|| Ty::Int)
    }
    fn go_type() -> String {
        "json.RawMessage".into()
    }
    fn decode(&mut self, v: &Json, _d: &mut Dec) -> Result<(), DecodeError> {
        self.0 = Some(v.clone());
        Ok(())
    }
    fn encode(&self) -> Json {
        self.0.clone().unwrap_or(Json::Null)
    }
    fn is_empty(&self) -> bool {
        self.0.is_none()
    }
}

go_struct! {
    pub struct HeaderRuleRaw as "" {
        source: String => "source";
        headers: RawMessage => "headers";
        has: Vec<RouteCondition> => "has";
        missing: Vec<RouteCondition> => "missing";
    }
}
go_struct_impl!(HeaderRuleRaw);

go_struct! {
    pub struct HeaderPair as "" {
        key: String => "key";
        value: String => "value";
    }
}
go_struct_impl!(HeaderPair);

impl GoType for HeaderRule {
    fn ty() -> Ty {
        static INFO: crate::gotype::StructInfo = HeaderRule::INFO;
        Ty::Struct(&INFO)
    }
    fn go_type() -> String {
        "config.HeaderRule".into()
    }
    fn decode(&mut self, v: &Json, d: &mut Dec) -> Result<(), DecodeError> {
        let mut raw = HeaderRuleRaw::default();
        unmarshal(v, &mut raw).map_err(|e| d.fatal(e))?;
        let mut out = HeaderRule {
            source: raw.source,
            has: raw.has,
            missing: raw.missing,
            ..Default::default()
        };
        const WRAP: &str = "headers: expected an object or an array of { key, value } objects: ";
        match &raw.headers.0 {
            None | Some(Json::Null) => {}
            Some(h @ Json::Array(_)) => {
                let mut pairs: Vec<HeaderPair> = Vec::new();
                unmarshal(h, &mut pairs).map_err(|e| d.fatal(DecodeError::wrap(WRAP, e)))?;
                let mut map = std::collections::BTreeMap::new();
                for p in pairs {
                    map.retain(|k: &String, _| !k.eq_ignore_ascii_case(&p.key));
                    map.insert(p.key, p.value);
                }
                out.headers = GoMap::from_map(map);
            }
            Some(h) => {
                let mut m: GoMap<String> = GoMap::default();
                unmarshal(h, &mut m).map_err(|e| d.fatal(DecodeError::wrap(WRAP, e)))?;
                out.headers = m;
            }
        }
        *self = out;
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
    pub struct HeadScript as "config.HeadScript" {
        pub src: String => "src", omitempty;
        pub content: String => "content", omitempty;
        pub type_: String => "type", omitempty;
        pub async_: bool => "async", omitempty;
        pub defer: bool => "defer", omitempty;
        pub module: bool => "module", omitempty;
        pub attrs: GoMap<String> => "attrs", omitempty;
    }
}
go_struct_impl!(HeadScript);

go_struct! {
    pub struct HeadMeta as "config.HeadMeta" {
        pub name: String => "name", omitempty;
        pub property: String => "property", omitempty;
        pub http_equiv: String => "httpEquiv", omitempty;
        pub charset: String => "charset", omitempty;
        pub content: String => "content", omitempty;
    }
}
go_struct_impl!(HeadMeta);

go_struct! {
    pub struct HeadLink as "config.HeadLink" {
        pub rel: String => "rel";
        pub href: String => "href";
        pub as_: String => "as", omitempty;
        pub type_: String => "type", omitempty;
        pub cross_origin: String => "crossOrigin", omitempty;
        pub media: String => "media", omitempty;
        pub sizes: String => "sizes", omitempty;
    }
}
go_struct_impl!(HeadLink);

go_struct! {
    pub struct HeadConfig as "config.alias" {
        pub meta: Vec<HeadMeta> => "meta", omitempty;
        pub links: Vec<HeadLink> => "links", omitempty;
        pub scripts: Vec<HeadScript> => "scripts", omitempty;
        pub raw: Vec<String> => "raw", omitempty;
    }
}

impl GoType for HeadConfig {
    fn ty() -> Ty {
        static INFO: crate::gotype::StructInfo = HeadConfig::INFO;
        Ty::Struct(&INFO)
    }
    fn go_type() -> String {
        "config.HeadConfig".into()
    }
    fn decode(&mut self, v: &Json, d: &mut Dec) -> Result<(), DecodeError> {
        if let Json::Array(_) = v {
            let mut raw: Vec<String> = Vec::new();
            unmarshal(v, &mut raw).map_err(|e| d.fatal(e))?;
            self.raw = raw;
            return Ok(());
        }
        let mut a = HeadConfig::default();
        let mut inner = Dec::new();
        a.decode_fields(v, &mut inner)
            .and_then(|()| inner.finish())
            .map_err(|e| d.fatal(e))?;
        *self = a;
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
    pub struct AuthProvider as "config.AuthProvider" {
        pub id: String => "id";
        pub type_: String => "type", omitempty;
        pub name: String => "name", omitempty;
        pub enabled: Option<bool> => "enabled", omitempty;
        pub options: GoMap<Any> => "options", omitempty;
    }
}
go_struct_impl!(AuthProvider);

go_struct! {
    pub struct AuthSession as "config.AuthSession" {
        pub strategy: String => "strategy", omitempty;
        pub max_age: i64 => "maxAge", omitempty;
        pub update_age: i64 => "updateAge", omitempty;
    }
}
go_struct_impl!(AuthSession);

go_struct! {
    pub struct AuthPages as "config.AuthPages" {
        pub sign_in: String => "signIn", omitempty;
        pub sign_out: String => "signOut", omitempty;
        pub error: String => "error", omitempty;
        pub verify_request: String => "verifyRequest", omitempty;
        pub new_user: String => "newUser", omitempty;
        pub two_factor: String => "twoFactor", omitempty;
    }
}
go_struct_impl!(AuthPages);

go_struct! {
    pub struct AuthCookies as "config.AuthCookies" {
        pub prefix: String => "prefix", omitempty;
        pub secure: Option<bool> => "secure", omitempty;
        pub same_site: String => "sameSite", omitempty;
        pub domain: String => "domain", omitempty;
    }
}
go_struct_impl!(AuthCookies);

go_struct! {
    pub struct AuthAdapter as "config.AuthAdapter" {
        pub dialect: String => "dialect", omitempty;
        pub tables: GoMap<String> => "tables", omitempty;
    }
}
go_struct_impl!(AuthAdapter);

go_struct! {
    pub struct AuthTwoFactor as "config.AuthTwoFactor" {
        pub enabled: bool => "enabled", omitempty;
        pub issuer: String => "issuer", omitempty;
        pub digits: i64 => "digits", omitempty;
        pub period: i64 => "period", omitempty;
        pub algorithm: String => "algorithm", omitempty;
        pub window: i64 => "window", omitempty;
        pub backup_codes: i64 => "backupCodes", omitempty;
        pub required: bool => "required", omitempty;
    }
}
go_struct_impl!(AuthTwoFactor);

go_struct! {
    pub struct AuthPasskeys as "config.AuthPasskeys" {
        pub enabled: bool => "enabled", omitempty;
        pub allow_sign_up: Option<bool> => "allowSignUp", omitempty;
        pub rp_name: String => "rpName", omitempty;
        pub rp_id: String => "rpId", omitempty;
        pub origins: Vec<String> => "origins", omitempty;
        pub user_verification: String => "userVerification", omitempty;
        pub resident_key: String => "residentKey", omitempty;
        pub attestation: String => "attestation", omitempty;
        pub timeout: i64 => "timeout", omitempty;
        pub algorithms: NilVec<String> => "algorithms", omitempty;
    }
}
go_struct_impl!(AuthPasskeys);

go_struct! {
    pub struct AuthProtect as "config.AuthProtect" {
        pub source: String => "source";
        pub roles: Vec<String> => "roles", omitempty;
        pub redirect: String => "redirect", omitempty;
        pub status: i64 => "status", omitempty;
    }
}
go_struct_impl!(AuthProtect);

go_struct! {
    pub struct AuthRateLimit as "config.AuthRateLimit" {
        pub enabled: Option<bool> => "enabled", omitempty;
        pub max: i64 => "max", omitempty;
        pub window: i64 => "window", omitempty;
    }
}
go_struct_impl!(AuthRateLimit);

go_struct! {
    pub struct AuthRedirects as "config.AuthRedirects" {
        pub signed_in: String => "signedIn", omitempty;
        pub signed_out: String => "signedOut", omitempty;
        pub allowed: Vec<String> => "allowed", omitempty;
    }
}
go_struct_impl!(AuthRedirects);

go_struct! {
    pub struct AuthAccountLinks as "config.AuthAccountLinks" {
        pub automatic: bool => "automatic", omitempty;
    }
}
go_struct_impl!(AuthAccountLinks);

go_struct! {
    pub struct AuthConfig as "config.AuthConfig" {
        pub enabled: Option<bool> => "enabled", omitempty;
        pub base_path: String => "basePath", omitempty;
        pub trust_host: Option<bool> => "trustHost", omitempty;
        pub debug: bool => "debug", omitempty;
        pub providers: Vec<AuthProvider> => "providers", omitempty;
        pub session: AuthSession => "session", omitempty;
        pub pages: AuthPages => "pages", omitempty;
        pub cookies: AuthCookies => "cookies", omitempty;
        pub adapter: AuthAdapter => "adapter", omitempty;
        pub two_factor: AuthTwoFactor => "twoFactor", omitempty;
        pub passkeys: AuthPasskeys => "passkeys", omitempty;
        pub protect: Vec<AuthProtect> => "protect", omitempty;
        pub rate_limit: AuthRateLimit => "rateLimit", omitempty;
        pub redirects: AuthRedirects => "redirects", omitempty;
        pub linking: AuthAccountLinks => "linking", omitempty;
    }
}
go_struct_impl!(AuthConfig);

/// tsconfig.json compilerOptions that change how TypeScript is lowered.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TsCompilerOptions {
    pub experimental_decorators: bool,
    pub use_define_for_class_fields: Option<bool>,
}

impl GoType for TsCompilerOptions {
    fn ty() -> Ty {
        Ty::Any
    }
    fn go_type() -> String {
        "config.TSCompilerOptions".into()
    }
    fn decode(&mut self, _v: &Json, _d: &mut Dec) -> Result<(), DecodeError> {
        Ok(())
    }
    fn encode(&self) -> Json {
        Json::Null
    }
    fn is_empty(&self) -> bool {
        true
    }
}

go_struct! {
    /// The resolved krate config.
    pub struct Config as "config.Config" {
        pub entry: String => "entry";
        pub out_dir: String => "outDir";
        pub pages_dir: String => "pagesDir";
        pub public_dir: String => "publicDir";
        pub extends: StringList => "extends", omitempty;
        pub minify: bool => "minify";
        pub search: bool => "search", omitempty;
        pub minify_html: bool => "minifyHTML", omitempty;
        pub minify_css: bool => "minifyCSS", omitempty;
        pub minify_js: bool => "minifyJS", omitempty;
        pub sourcemap: bool => "sourcemap";
        pub dev_server: DevServer => "devServer";
        pub logs: LogsConfig => "logs", omitempty;
        pub update_check: Option<bool> => "updateNotifier", omitempty;
        pub server: ServerConfig => "server", omitempty;
        pub cors: CorsConfig => "cors", omitempty;
        pub api: ApiConfig => "api", omitempty;
        pub plugins: Vec<PluginConfig> => "plugins", omitempty;
        pub markdown: MarkdownConfig => "markdown", omitempty;
        pub highlight: HighlightConfig => "highlight", omitempty;
        pub tailwind: TailwindCfg => "tailwind", omitempty;
        pub csp: CspConfig => "csp", omitempty;
        pub runtime: String => "runtime", omitempty;
        pub client_runtime: ClientRuntimeConfig => "clientRuntime", omitempty;
        pub ssr: SsrConfig => "ssr", omitempty;
        pub cache: CacheConfig => "cache", omitempty;
        pub path_aliases: PathAliases => "pathAliases", omitempty;
        pub ts_base_dir: String => "tsBaseDir", omitempty;
        /// tsconfig baseUrl, absolute; empty when tsconfig sets none.
        pub ts_base_url: String => -;
        pub redirects: Vec<Redirect> => "redirects", omitempty;
        pub rewrites: Vec<Rewrite> => "rewrites", omitempty;
        pub seo: SeoConfig => "seo", omitempty;
        pub site: SiteConfig => "site", omitempty;
        pub robots: RobotsConfig => "robots", omitempty;
        pub i18n: I18nConfig => "i18n", omitempty;
        pub versions: VersionsConfig => "versions", omitempty;
        pub dce: DceCfg => "dce", omitempty;
        pub fonts: FontsCfg => "fonts", omitempty;
        pub go_api: GoApiCfg => "goApi", omitempty;
        pub go: GoCfg => "go", omitempty;
        pub compat: CompatConfig => "compat", omitempty;
        pub compress: CompressConfig => "compress", omitempty;
        pub head: HeadConfig => "head", omitempty;
        pub security: SecurityConfig => "security", omitempty;
        pub headers: Vec<HeaderRule> => "headers", omitempty;
        pub images: ImagesConfig => "images", omitempty;
        pub deploy: DeployConfig => "deploy", omitempty;
        pub auth: AuthConfig => "auth", omitempty;
        pub react: ReactConfig => "react", omitempty;
        pub server_external_packages: Vec<String> => "serverExternalPackages", omitempty;
        pub output_file_tracing_includes: GoMap<Vec<String>> => "outputFileTracingIncludes", omitempty;
        pub output_file_tracing_root: String => "outputFileTracingRoot", omitempty;
        pub env_dir: String => "envDir", omitempty;
        pub env_prefix: StringList => "envPrefix", omitempty;
        pub shared_chunks: Option<bool> => "sharedChunks", omitempty;
        pub base_path: String => "basePath", omitempty;
        pub spa: Option<bool> => "spa", omitempty;
        pub trailing_slash: String => "trailingSlash", omitempty;
        pub prefetch: String => "prefetch", omitempty;
        /// "auto" (default) or "off"; set from `viewTransitions`.
        pub view_transitions: String => -;
        /// Partial Prerendering, from `ppr`.
        pub ppr: bool => -;
        pub ppr_revalidate: i64 => -;
        pub output: String => "output", omitempty;
        pub server_components: Vec<String> => "serverComponents", omitempty;
        pub runtime_components: Vec<String> => "runtimeComponents", omitempty;
        pub server_dirs: Vec<String> => "serverDirs", omitempty;
        pub css_import_roots: Vec<String> => "cssImportRoots", omitempty;
        pub runtime_dirs: Vec<String> => "runtimeDirs", omitempty;
        pub host_functions: Vec<String> => "hostFunctions", omitempty;
        pub host_dirs: Vec<String> => "hostDirs", omitempty;
        pub native: Option<crate::native::NativeConfig> => "native", omitempty;
        pub content: GoMap<Any> => "content", omitempty;
        pub checks: GoMap<Any> => "checks", omitempty;
        /// tsconfig.json compilerOptions; not a config key.
        pub ts_compiler_options: TsCompilerOptions => -;
    }
}
go_struct_impl!(Config);
