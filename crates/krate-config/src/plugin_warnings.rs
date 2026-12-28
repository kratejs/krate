//! Non-fatal plugin configuration warnings (Go internal/plugin
//! configwarnings.go ConfigWarnings): unknown option keys for the built-in
//! plugins and option decode errors. The option structs mirror the Go types
//! the built-in plugins decode their `options` into, field for field, because
//! the "known keys" set and the decode errors both come from them.

use std::collections::BTreeMap;

use crate::gotype::{Any, Dec, DecodeError, GoType, StructInfo, Ty, unmarshal};
use crate::json::{Json, go_quote};
use crate::model::{Config, RawMessage};
use crate::{go_struct, go_struct_impl};

go_struct! {
    /// docs.Badge.
    pub struct Badge as "docs.Badge" {
        pub text: String => "text";
        pub variant: String => "variant", omitempty;
    }
}
go_struct_impl!(Badge);

go_struct! {
    /// docs.SidebarItem.
    pub struct SidebarItem as "docs.SidebarItem" {
        pub title: String => "title";
        pub url: String => "url";
        pub active: bool => "active";
        pub children: Vec<SidebarItem> => "children", omitempty;
        pub index_url: String => "indexURL", omitempty;
        pub collapsible: bool => "collapsible", omitempty;
        pub expanded: bool => "expanded", omitempty;
        pub icon: String => "icon", omitempty;
        pub badge: Option<Badge> => "badge", omitempty;
    }
}
go_struct_impl!(SidebarItem);

go_struct! {
    /// The object form of `sidebar`: an anonymous struct in Go.
    pub struct SidebarObject as "" {
        pub from: String => "from";
        pub file: String => "file";
    }
}
go_struct_impl!(SidebarObject);

go_struct! {
    /// plugin.SidebarConfig. Go gives it no json tags, so the unknown-key
    /// walk sees the Go field names; decoding is custom (below).
    pub struct SidebarConfig as "plugin.SidebarConfig" {
        pub mode: String => "Mode";
        pub items: Vec<SidebarItem> => "Items";
        pub file: String => "File";
    }
}

impl GoType for SidebarConfig {
    fn ty() -> Ty {
        static INFO: StructInfo = SidebarConfig::INFO;
        Ty::Struct(&INFO)
    }
    fn go_type() -> String {
        "plugin.SidebarConfig".into()
    }
    fn decode(&mut self, v: &Json, d: &mut Dec) -> Result<(), DecodeError> {
        match v {
            Json::Null => {}
            Json::String(s) => self.mode = s.clone(),
            Json::Array(_) => {
                if let Err(e) = unmarshal(v, &mut self.items) {
                    return Err(d.fatal(e));
                }
            }
            Json::Object(_) => {
                let mut obj = SidebarObject::default();
                if let Err(e) = unmarshal(v, &mut obj) {
                    return Err(d.fatal(e));
                }
                if obj.from == "file" || !obj.file.is_empty() {
                    self.mode = "file".into();
                    self.file = obj.file;
                } else {
                    self.mode = "auto".into();
                }
            }
            _ => {
                return Err(d.fatal(DecodeError::Msg(
                    "sidebar must be a string, an array, or an object".into(),
                )));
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
    pub struct SocialLink as "plugin.SocialLink" {
        pub icon: String => "icon";
        pub url: String => "url";
        pub name: String => "name", omitempty;
    }
}
go_struct_impl!(SocialLink);

go_struct! {
    pub struct PagefindOptions as "plugin.PagefindOptions" {
        pub exclude_selectors: Vec<String> => "excludeSelectors";
        pub include_characters: String => "includeCharacters";
        pub force_language: String => "forceLanguage";
        pub output_subdir: String => "outputSubdir";
        pub verbose: bool => "verbose";
    }
}
go_struct_impl!(PagefindOptions);

go_struct! {
    pub struct DocsSearchOptions as "plugin.DocsSearchOptions" {
        pub enabled: bool => "enabled";
        pub engine: String => "engine";
        pub max_results: i64 => "maxResults";
        pub placeholder: String => "placeholder", omitempty;
        pub hotkey: String => "hotkey", omitempty;
        pub pagefind: Option<PagefindOptions> => "pagefind";
        pub load: String => "load", omitempty;
    }
}
go_struct_impl!(DocsSearchOptions);

go_struct! {
    pub struct EditLinkConfig as "plugin.EditLinkConfig" {
        pub base: String => "base", omitempty;
        pub pattern: String => "pattern", omitempty;
    }
}
go_struct_impl!(EditLinkConfig);

go_struct! {
    pub struct DocsPluginOptions as "plugin.DocsPluginOptions" {
        pub content_dir: String => "contentDir";
        pub title: String => "title";
        pub layout: String => "layout";
        pub theme: RawMessage => "theme";
        pub sidebar: SidebarConfig => "sidebar";
        pub links: Vec<SocialLink> => "links";
        pub search: Option<DocsSearchOptions> => "search";
        pub edit_link_base: String => "editLinkBase";
        pub edit_link: EditLinkConfig => "editLink";
        pub last_updated: Option<bool> => "lastUpdated", omitempty;
        pub toc: Option<bool> => "toc", omitempty;
        pub breadcrumbs: Option<bool> => "breadcrumbs", omitempty;
        pub pagination: Option<bool> => "pagination", omitempty;
        pub root_layout: bool => "rootLayout", omitempty;
        pub default_theme: String => "defaultTheme", omitempty;
        pub theme_script: Option<bool> => "themeScript", omitempty;
        pub page_markdown: Option<bool> => "pageMarkdown", omitempty;
    }
}
go_struct_impl!(DocsPluginOptions);

go_struct! {
    pub struct SitemapPluginOptions as "plugin.SitemapPluginOptions" {
        pub base_url: String => "baseUrl";
        pub change_freq: String => "changeFreq", omitempty;
        pub priority: String => "priority", omitempty;
        pub exclude: Vec<String> => "exclude", omitempty;
    }
}
go_struct_impl!(SitemapPluginOptions);

go_struct! {
    pub struct FeedPluginOptions as "plugin.FeedPluginOptions" {
        pub base_url: String => "baseUrl";
        pub content_dir: String => "contentDir", omitempty;
        pub title: String => "title", omitempty;
        pub description: String => "description", omitempty;
        pub language: String => "language", omitempty;
        pub feed_type: String => "type", omitempty;
        pub count: i64 => "count", omitempty;
        pub path_prefix: String => "pathPrefix", omitempty;
    }
}
go_struct_impl!(FeedPluginOptions);

go_struct! {
    pub struct LlmsPluginOptions as "plugin.LLMsPluginOptions" {
        pub base_url: String => "baseUrl";
        pub content_dir: String => "contentDir", omitempty;
        pub title: String => "title", omitempty;
        pub description: String => "description", omitempty;
        pub path_prefix: String => "pathPrefix", omitempty;
        pub full: Option<bool> => "full", omitempty;
    }
}
go_struct_impl!(LlmsPluginOptions);

go_struct! {
    pub struct RobotsRule as "plugin.RobotsRule" {
        pub user_agent: String => "userAgent", omitempty;
        pub allow: Vec<String> => "allow", omitempty;
        pub disallow: Vec<String> => "disallow", omitempty;
    }
}
go_struct_impl!(RobotsRule);

go_struct! {
    pub struct RobotsPluginOptions as "plugin.RobotsPluginOptions" {
        pub allow: String => "allow", omitempty;
        pub disallow: String => "disallow", omitempty;
        pub sitemap: String => "sitemap", omitempty;
        pub rules: Vec<RobotsRule> => "rules", omitempty;
    }
}
go_struct_impl!(RobotsPluginOptions);

/// The built-in plugin names that have an option type (Go's
/// builtinOptionTypes).
pub const BUILTIN_PLUGINS: &[&str] = &["docs", "sitemap", "feed", "llms", "robots"];

fn option_ty(name: &str) -> Option<Ty> {
    Some(match name {
        "docs" => DocsPluginOptions::ty(),
        "sitemap" => SitemapPluginOptions::ty(),
        "feed" => FeedPluginOptions::ty(),
        "llms" => LlmsPluginOptions::ty(),
        "robots" => RobotsPluginOptions::ty(),
        _ => return None,
    })
}

/// Go's PluginConfig.ParseOptions into a fresh value of the built-in
/// plugin's option type: the error text, or Ok.
fn parse_options(name: &str, options: &BTreeMap<String, Any>) -> Result<(), String> {
    // json.Marshal of the map, then Unmarshal into the option struct.
    let json = Json::Object(
        options
            .iter()
            .map(|(k, v)| (k.clone(), v.encode()))
            .collect(),
    );
    fn run<T: GoType + Default>(json: &Json) -> Result<(), String> {
        let mut dest = T::default();
        unmarshal(json, &mut dest)
            .map_err(|e| format!("unmarshaling plugin options into *{}: {e}", T::go_type()))
    }
    match name {
        "docs" => run::<DocsPluginOptions>(&json),
        "sitemap" => run::<SitemapPluginOptions>(&json),
        "feed" => run::<FeedPluginOptions>(&json),
        "llms" => run::<LlmsPluginOptions>(&json),
        "robots" => run::<RobotsPluginOptions>(&json),
        _ => Ok(()),
    }
}

fn info_of(t: Ty) -> Option<&'static StructInfo> {
    match t.deref() {
        Ty::Struct(info) => Some(info),
        _ => None,
    }
}

/// Go's unknownObjectKeys: the keys of raw that are not fields of the struct.
fn unknown_object_keys(
    info: &'static StructInfo,
    raw: &BTreeMap<String, Any>,
    path: &str,
) -> Vec<String> {
    let mut out = Vec::new();
    for (k, v) in raw {
        match info.field(k) {
            None => out.push(format!("{path}{k}")),
            Some(f) => out.extend(unknown_child_keys((f.ty)(), v, &format!("{path}{k}."))),
        }
    }
    out
}

/// Go's unknownChildKeys: recurses through pointers and slices into structs.
fn unknown_child_keys(t: Ty, v: &Any, path: &str) -> Vec<String> {
    let mut t = t;
    while let Ty::Ptr(f) | Ty::Slice(f) = t {
        t = f();
    }
    let Some(info) = info_of(t) else {
        return Vec::new();
    };
    match v {
        Any::Object(m) => unknown_object_keys(info, m, path),
        Any::Array(items) => items
            .iter()
            .filter_map(Any::as_object)
            .flat_map(|m| unknown_object_keys(info, m, path))
            .collect(),
        _ => Vec::new(),
    }
}

/// Go's plugin.ConfigWarnings: unknown option keys for built-in plugins,
/// option decode errors and docs option notes, sorted.
pub fn config_warnings(cfg: &Config) -> Vec<String> {
    let mut out = Vec::new();
    for pc in &cfg.plugins {
        let Some(options) = pc.options.0.as_ref() else {
            continue;
        };
        if let Some(info) = option_ty(&pc.name).and_then(info_of) {
            for k in unknown_object_keys(info, options, "") {
                out.push(format!(
                    "unknown {} option {} (ignored)",
                    pc.name,
                    go_quote(&k)
                ));
            }
        }
        // A decode failure means the plugin will not run at all.
        if let Err(e) = parse_options(&pc.name, options) {
            out.push(format!("{} options do not decode: {e}", pc.name));
        }
        if pc.name == "docs" {
            if let Some(Any::String(v)) = options.get("defaultTheme")
                && !v.is_empty()
                && v != "light"
                && v != "dark"
                && v != "system"
            {
                out.push(format!(
                    "docs.defaultTheme {} is not light, dark or system (using system)",
                    go_quote(v)
                ));
            }
            if let Some(Any::String(v)) = options.get("editLinkBase")
                && !v.is_empty()
            {
                out.push(
                    "docs.editLinkBase is deprecated; use docs.editLink.base (or docs.editLink.pattern)"
                        .into(),
                );
            }
        }
    }
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::PluginConfig;

    fn cfg_with(name: &str, options: Json) -> Config {
        let mut cfg = Config::default();
        let mut pc = PluginConfig {
            name: name.into(),
            ..Default::default()
        };
        let mut d = Dec::new();
        pc.options.decode(&options, &mut d).unwrap();
        cfg.plugins.push(pc);
        cfg
    }

    fn obj(src: &str) -> Json {
        crate::json::parse(src.as_bytes()).unwrap()
    }

    #[test]
    fn unknown_nested_keys() {
        let cfg = cfg_with(
            "docs",
            obj(
                r#"{"title":"x","search":{"enabled":true,"typo":1},"links":[{"icon":"a","bad":1}]}"#,
            ),
        );
        assert_eq!(
            config_warnings(&cfg),
            vec![
                "unknown docs option \"links.bad\" (ignored)".to_string(),
                "unknown docs option \"search.typo\" (ignored)".to_string(),
            ]
        );
    }

    #[test]
    fn decode_error_text() {
        let cfg = cfg_with("sitemap", obj(r#"{"baseUrl":5}"#));
        assert_eq!(
            config_warnings(&cfg),
            vec!["sitemap options do not decode: unmarshaling plugin options into *plugin.SitemapPluginOptions: json: cannot unmarshal number into Go struct field SitemapPluginOptions.baseUrl of type string".to_string()]
        );
    }
}
