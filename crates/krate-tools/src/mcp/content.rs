//! create_page and the content tools: read_content, create_content and
//! edit_content (Go's service.go page templates and content handlers).

use std::path::Path;

use serde_json::{Value, json};

use super::service::Service;
use super::tools::{ToolResult, arg_bool, arg_str, error, go_map, json_result, text, unified_diff};

const NO_COLLECTION_HINT: &str =
    " - configure it under content: in krate.config.ts or add a plugin that contributes it";

/// Go's %v of a decoded JSON or frontmatter value.
fn go_v(v: &Value) -> String {
    match v {
        Value::Null => "<nil>".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => match n.as_i64() {
            Some(i) => i.to_string(),
            None => go_float(n.as_f64().unwrap_or(0.0)),
        },
        Value::String(s) => s.clone(),
        Value::Array(a) => format!("[{}]", a.iter().map(go_v).collect::<Vec<_>>().join(" ")),
        Value::Object(m) => {
            let mut keys: Vec<&String> = m.keys().collect();
            keys.sort();
            let parts: Vec<String> = keys
                .iter()
                .map(|k| format!("{k}:{}", go_v(&m[*k])))
                .collect();
            format!("map[{}]", parts.join(" "))
        }
    }
}

/// Go's %v of a float64 (strconv 'g' with the shortest digits).
fn go_float(f: f64) -> String {
    if f.fract() == 0.0 && f.abs() < 1e21 {
        return format!("{}", f as i64);
    }
    let abs = f.abs();
    if (1e-4..1e21).contains(&abs) {
        return format!("{f}");
    }
    let s = format!("{f:e}");
    match s.split_once('e') {
        Some((m, e)) => {
            let (sign, digits) = match e.strip_prefix('-') {
                Some(d) => ('-', d),
                None => ('+', e),
            };
            format!("{m}e{sign}{digits:0>2}")
        }
        None => s,
    }
}

/// Go's renderMarkdownEntry: the frontmatter (keys sorted, slug left out)
/// and the body.
fn render_markdown_entry(fields: &serde_json::Map<String, Value>, body: &str) -> String {
    let mut b = String::from("---\n");
    let mut keys: Vec<&String> = fields.keys().filter(|k| *k != "slug").collect();
    keys.sort();
    for k in keys {
        match &fields[k] {
            Value::String(s) => b.push_str(&format!("{k}: {s}\n")),
            Value::Array(a) => {
                let items: Vec<String> = a.iter().map(go_v).collect();
                b.push_str(&format!("{k}: [{}]\n", items.join(", ")));
            }
            v => b.push_str(&format!("{k}: {}\n", go_v(v))),
        }
    }
    b.push_str("---\n\n");
    if !body.is_empty() {
        b.push_str(body);
        if !body.ends_with('\n') {
            b.push('\n');
        }
    }
    b
}

/// Frontmatter as JSON (Go's map[string]any of frontmatter.Parse).
fn fm_json(m: &krate_markdown::Map) -> serde_json::Map<String, Value> {
    m.iter()
        .map(|(k, v)| {
            (
                k.clone(),
                serde_json::from_str(&v.to_json()).unwrap_or(Value::Null),
            )
        })
        .collect()
}

fn json_fm(v: &Value) -> krate_markdown::Value {
    use krate_markdown::Value as F;
    match v {
        Value::Null => F::Null,
        Value::Bool(b) => F::Bool(*b),
        Value::Number(n) => match n.as_i64() {
            Some(i) => F::Int(i),
            None => F::Float(n.as_f64().unwrap_or(0.0)),
        },
        Value::String(s) => F::Str(s.clone()),
        Value::Array(a) => F::List(a.iter().map(json_fm).collect()),
        Value::Object(m) => F::Map(m.iter().map(|(k, v)| (k.clone(), json_fm(v))).collect()),
    }
}

fn arg_map(a: &Value, k: &str) -> Option<serde_json::Map<String, Value>> {
    a.get(k).and_then(|v| v.as_object()).cloned()
}

/// Go's validateContentSlug.
fn validate_slug(slug: &str) -> Result<(), String> {
    let clean = slug.trim().trim_matches('/').replace('\\', "/");
    let q = super::policy::quote(slug);
    if clean.is_empty() || clean == "." {
        return Err(format!("invalid slug {q}"));
    }
    if Path::new(&clean).is_absolute() {
        return Err(format!("invalid slug {q}: must be relative"));
    }
    if clean
        .split('/')
        .any(|s| s == ".." || s.is_empty() || s.contains('\\'))
    {
        return Err(format!("invalid slug {q}"));
    }
    Ok(())
}

/// Go's strings.TrimSuffix(s, filepath.Ext(s)).
fn trim_ext(s: &str) -> &str {
    let base_start = s.rfind('/').map_or(0, |i| i + 1);
    match s[base_start..].rfind('.') {
        Some(i) => &s[..base_start + i],
        None => s,
    }
}

/// Go's pageComponentName.
fn page_component_name(rel: &str) -> String {
    let stem = rel.strip_suffix(".tsx").unwrap_or(rel);
    let base = stem.rsplit('/').next().unwrap_or(stem);
    let base = base.strip_suffix(".ts").unwrap_or(base);
    let base = base.replace(['[', ']'], "");
    let mut b = String::new();
    let mut upper = true;
    for c in base.chars() {
        if matches!(c, '-' | '_' | '.') {
            upper = true;
            continue;
        }
        if upper {
            b.extend(c.to_uppercase());
            upper = false;
        } else {
            b.push(c);
        }
    }
    if b.is_empty() { "Page".into() } else { b }
}

/// Go's humanizeRoute.
fn humanize_route(p: &str) -> String {
    p.trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .map(|seg| {
            let seg = seg.replace('-', " ");
            let mut c = seg.chars();
            match c.next() {
                Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Go's dynamicParamOf.
fn dynamic_param_of(rel: &str) -> String {
    let mut name = "slug".to_string();
    for seg in rel.strip_suffix(".tsx").unwrap_or(rel).split('/') {
        if seg.starts_with('[') {
            name = seg.trim_matches(['[', ']', '.']).to_string();
        }
    }
    name
}

/// Go's routeToPageFile.
fn route_to_page_file(route: &str) -> Result<String, String> {
    if route.is_empty() {
        return Err("empty route".into());
    }
    for seg in route.split('/') {
        if seg.is_empty()
            || seg == "."
            || seg == ".."
            || (seg.contains("..") && !seg.starts_with('['))
        {
            return Err(format!(
                "invalid route segment {}",
                super::policy::quote(seg)
            ));
        }
    }
    Ok(format!("{route}.tsx"))
}

const DEFAULT_LAYOUT: &str = "import './global.css';\n\nexport default function Layout(children) {\n  return (\n    <div class=\"layout\">\n      <nav>\n        <Link href=\"/\" prefetch={false}>Home</Link>\n      </nav>\n      <main>{children}</main>\n      <footer>Krate</footer>\n    </div>\n  );\n}\n";

impl Service {
    fn collection_canonical(&self, name: &str) -> Option<String> {
        (!name.is_empty() && self.content_collections().contains_key(name)).then(|| name.into())
    }

    /// Go's inferCollectionFromPage.
    fn infer_collection(&self, route: &str) -> String {
        let segs: Vec<&str> = route.trim_matches('/').split('/').collect();
        for (name, c) in self.content_collections() {
            if segs.iter().any(|s| !s.is_empty() && c.dir.contains(s)) {
                return name;
            }
        }
        String::new()
    }

    /// Go's contentPath (pluginapi.SafeJoin).
    fn content_path(&self, rel_dir: &str, name: &str) -> Result<std::path::PathBuf, String> {
        let rel = krate_config::paths::clean(&format!("{rel_dir}/{name}"));
        if rel == ".." || rel.starts_with("../") || Path::new(&rel).is_absolute() {
            return Err("outside".into());
        }
        Ok(self.root.join(rel))
    }

    /// Reads `<slug>.md`, else `<slug>.mdx`: (file name, text). An empty
    /// error means neither exists.
    fn read_entry(&self, dir: &str, clean: &str, slug: &str) -> Result<(String, String), String> {
        let invalid = || format!("invalid slug {}", super::policy::quote(slug));
        for ext in ["md", "mdx"] {
            let rel = format!("{clean}.{ext}");
            let p = self.content_path(dir, &rel).map_err(|_| invalid())?;
            if let Ok(t) = std::fs::read(&p) {
                return Ok((rel, String::from_utf8_lossy(&t).into_owned()));
            }
        }
        Err(String::new())
    }

    /// The body as HTML, rendered as the build renders Markdown (code
    /// highlighted), like Go's markdown.RenderToHTML.
    fn markdown_html(&self, file: &Path, body: &str) -> String {
        let Ok(cfg) = self.config() else {
            return String::new();
        };
        let env = krate_build::markdown::MarkdownEnv::new(
            &cfg,
            &self.root,
            std::sync::Arc::new(krate_highlight::Registry::new()),
            None,
        );
        krate_markdown::render(body, &env.config, &env.host(file)).html
    }

    /// Go's GenerateTypes after create_page: the content collections are
    /// loaded and validated, and their problems reported.
    fn content_problems(&self) -> Vec<String> {
        let Ok(cfg) = self.config() else {
            return Vec::new();
        };
        let env = krate_build::markdown::MarkdownEnv::new(
            &cfg,
            &self.root,
            std::sync::Arc::new(krate_highlight::Registry::new()),
            None,
        );
        let (_, diags) =
            krate_build::content::Content::load(&self.root, &self.content_collections(), &env);
        diags.into_iter().map(|d| d.message).collect()
    }

    fn no_collection(raw: &str) -> ToolResult {
        error(format!(
            "no collection named {}{NO_COLLECTION_HINT}",
            super::policy::quote(raw)
        ))
    }

    fn no_entry(slug: &str, col: &str) -> ToolResult {
        error(format!(
            "no entry {} in collection {}",
            super::policy::quote(slug),
            super::policy::quote(col)
        ))
    }

    pub(super) fn read_content(&self, a: &Value) -> ToolResult {
        let raw = arg_str(a, "collection");
        if raw.is_empty() {
            return error("provide collection");
        }
        let Some(col) = self.collection_canonical(&raw) else {
            return Self::no_collection(&raw);
        };
        let (abs_dir, dir) = match self.content_dir(&col) {
            Ok(v) => v,
            Err(e) => return error(e),
        };
        let slug = arg_str(a, "slug");
        if slug.is_empty() {
            let mut entries = Vec::new();
            for f in super::resources::walk_content_files(&abs_dir) {
                let mut e = vec![
                    ("slug", json!(trim_ext(&f))),
                    (
                        "path",
                        json!(krate_config::paths::clean(&format!("{dir}/{f}"))),
                    ),
                ];
                if let Ok(t) = std::fs::read_to_string(abs_dir.join(&f))
                    && let (Some(d), _) = krate_markdown::frontmatter::parse(&t)
                    && !d.is_empty()
                {
                    e.push(("data", Value::Object(fm_json(&d))));
                }
                entries.push(go_map(e));
            }
            return json_result(go_map(vec![
                ("collection", json!(col)),
                ("entries", json!(entries)),
            ]));
        }
        if let Err(e) = validate_slug(&slug) {
            return error(e);
        }
        let clean = trim_ext(&slug).to_string();
        let (rel_file, text) = match self.read_entry(&dir, &clean, &slug) {
            Ok(v) => v,
            Err(e) if !e.is_empty() => return error(e),
            Err(_) => return Self::no_entry(&slug, &col),
        };
        let proj = krate_config::paths::clean(&format!("{dir}/{rel_file}"));
        if self.policy.denied(&proj) {
            return error(format!(
                "refusing to read {proj}: it {}",
                self.policy.denied_reason(&proj)
            ));
        }
        let (data, body) = krate_markdown::frontmatter::parse(&text);
        let mut out = vec![
            ("collection", json!(col)),
            ("slug", json!(clean)),
            ("path", json!(proj)),
            ("content", json!(text)),
            (
                "data",
                Value::Object(data.as_ref().map(fm_json).unwrap_or_default()),
            ),
            ("body", json!(body)),
        ];
        if rel_file.to_ascii_lowercase().ends_with(".md") {
            let file = self.root.join(&proj);
            out.push(("html", json!(self.markdown_html(&file, body))));
        }
        json_result(go_map(out))
    }

    fn schema_errors(&self, col: &str, data: &serde_json::Map<String, Value>) -> Vec<String> {
        let cols = self.content_collections();
        let Some(c) = cols.get(col) else {
            return Vec::new();
        };
        let fm: krate_markdown::Map = data.iter().map(|(k, v)| (k.clone(), json_fm(v))).collect();
        krate_build::content::validate(&c.schema, &fm)
    }

    pub(super) fn create_content(&self, a: &Value) -> ToolResult {
        let raw = arg_str(a, "collection");
        if raw.is_empty() {
            return error("provide collection");
        }
        let Some(col) = self.collection_canonical(&raw) else {
            return Self::no_collection(&raw);
        };
        let slug = arg_str(a, "slug");
        if slug.is_empty() {
            return error("provide slug");
        }
        if let Err(e) = validate_slug(&slug) {
            return error(e);
        }
        let apply = arg_bool(a, "apply", false);
        let (_, dir) = match self.content_dir(&col) {
            Ok(v) => v,
            Err(e) => return error(e),
        };
        let clean = trim_ext(&slug).to_string();
        let rel = krate_config::paths::clean(&format!("{dir}/{clean}.md"));
        let Ok(abs) = self.content_path(&dir, &format!("{clean}.md")) else {
            return error(format!("invalid slug {}", super::policy::quote(&slug)));
        };
        if !self.policy.writable(&rel) {
            return error(format!(
                "refusing to create {rel}: it {}",
                self.policy.denied_reason(&rel)
            ));
        }
        if abs.exists() {
            return error(format!("entry already exists: {rel}"));
        }
        let data = arg_map(a, "data").unwrap_or_default();
        let errs = self.schema_errors(&col, &data);
        if !errs.is_empty() {
            return error(format!(
                "frontmatter does not satisfy the {col} schema:\n{}",
                errs.join("\n")
            ));
        }
        let out = render_markdown_entry(&data, &arg_str(a, "body"));
        let diff = unified_diff(&rel, "", &out);
        if !apply {
            return text(format!(
                "Dry run (apply: true to write). Would create:\n\n{diff}"
            ));
        }
        let mut tx = super::tx::Transaction::new(&self.root, &self.policy);
        if let Err(e) = tx
            .stage_write(&abs, &rel, &out, "")
            .and_then(|_| tx.commit())
        {
            return error(e);
        }
        text(format!("Created {rel}\n\n{diff}"))
    }

    pub(super) fn edit_content(&self, a: &Value) -> ToolResult {
        let raw = arg_str(a, "collection");
        if raw.is_empty() {
            return error("provide collection");
        }
        let Some(col) = self.collection_canonical(&raw) else {
            return Self::no_collection(&raw);
        };
        let slug = arg_str(a, "slug");
        if slug.is_empty() {
            return error("provide slug");
        }
        if let Err(e) = validate_slug(&slug) {
            return error(e);
        }
        let apply = arg_bool(a, "apply", false);
        let (_, dir) = match self.content_dir(&col) {
            Ok(v) => v,
            Err(e) => return error(e),
        };
        let expected = arg_str(a, "expectedSha256");
        let clean = trim_ext(&slug).to_string();
        let (rel_file, original) = match self.read_entry(&dir, &clean, &slug) {
            Ok(v) => v,
            Err(e) if !e.is_empty() => return error(e),
            Err(_) => return Self::no_entry(&slug, &col),
        };
        let proj = krate_config::paths::clean(&format!("{dir}/{rel_file}"));
        let full = arg_str(a, "content");
        let data = arg_map(a, "data");
        let body = arg_str(a, "body");
        let find = arg_str(a, "find");
        let replace = arg_str(a, "replace");
        let replace_all = arg_bool(a, "replaceAll", false);
        let modes = [!full.is_empty(), data.is_some(), !find.is_empty()]
            .iter()
            .filter(|b| **b)
            .count();
        if modes == 0 {
            return error(
                "provide content (full replace), data (frontmatter rewrite), or find+replace (targeted edit)",
            );
        }
        if modes > 1 {
            return error("provide only one of content, data, or find+replace");
        }
        let mut out = if !full.is_empty() {
            full
        } else if !find.is_empty() {
            let n = original.matches(find.as_str()).count();
            if n == 0 {
                return error(format!("find text not found in {proj}"));
            }
            if n > 1 && !replace_all {
                return error(format!(
                    "{} matches {n} places in {proj}; narrow the find text or pass replaceAll: true",
                    super::policy::quote(&find)
                ));
            }
            original.replace(find.as_str(), &replace)
        } else {
            let (ex, ex_body) = krate_markdown::frontmatter::parse(&original);
            let mut ex = ex.as_ref().map(fm_json).unwrap_or_default();
            for (k, v) in data.unwrap_or_default() {
                ex.insert(k, v);
            }
            let b = if body.is_empty() {
                ex_body.to_string()
            } else {
                body
            };
            render_markdown_entry(&ex, b.trim_start_matches(['\r', '\n']))
        };
        let new_data = krate_markdown::frontmatter::parse(&out)
            .0
            .as_ref()
            .map(fm_json)
            .unwrap_or_default();
        let errs = self.schema_errors(&col, &new_data);
        if !errs.is_empty() {
            return error(format!(
                "refusing to edit {proj}: frontmatter would not satisfy the {col} schema:\n{}",
                errs.join("\n")
            ));
        }
        if original.contains("\r\n") && out != original {
            out = out.replace('\n', "\r\n");
        }
        let diff = unified_diff(&proj, &original, &out);
        if !apply {
            return text(format!("Dry run (apply: true to write).\n\n{diff}"));
        }
        let Ok(abs) = self.content_path(&dir, &rel_file) else {
            return error(format!("invalid slug {}", super::policy::quote(&slug)));
        };
        if !self.policy.writable(&proj) {
            return error(format!(
                "refusing to edit {proj}: it {}",
                self.policy.denied_reason(&proj)
            ));
        }
        let mut tx = super::tx::Transaction::new(&self.root, &self.policy);
        if let Err(e) = tx
            .stage_write(&abs, &proj, &out, &expected)
            .and_then(|_| tx.commit())
        {
            return error(e);
        }
        text(format!("Updated {proj}\n\n{diff}"))
    }

    /// Go's renderPageTemplate.
    fn render_page_template(&self, tmpl: &str, rel: &str, a: &Value) -> Result<String, String> {
        let mut title = arg_str(a, "title");
        if title.is_empty() {
            title = humanize_route(rel.trim_start_matches('/').trim_end_matches(".tsx"));
            if title.is_empty() {
                title = "Home".into();
            }
        }
        let component = page_component_name(rel);
        let mut b = String::new();
        match tmpl {
            "blank" => {
                b.push_str(&format!("export default function {component}() {{\n"));
                b.push_str("  return (\n    <main>\n      <p>Add your page content here.</p>\n    </main>\n  );\n}\n");
            }
            "static" => {
                b.push_str(&format!("export default function {component}() {{\n"));
                b.push_str("  return (\n    <main>\n      <Head>\n");
                b.push_str(&format!("        <title>{title}</title>\n"));
                b.push_str("      </Head>\n");
                b.push_str(&format!("      <h1>{title}</h1>\n"));
                b.push_str("      <p>Write about this page.</p>\n    </main>\n  );\n}\n");
            }
            _ => {
                let mut col = arg_str(a, "collection");
                if col.is_empty() {
                    col = self.infer_collection("/x");
                    if col.is_empty() {
                        return Err(format!(
                            "the {tmpl} template needs a collection (use collection: \"name\")"
                        ));
                    }
                }
                let q = super::policy::quote(&col);
                b.push_str("import { getCollection } from 'krate/content';\n\n");
                if tmpl == "content-list" {
                    b.push_str(&format!("const posts = getCollection({q});\n\n"));
                    b.push_str(&format!("export default function {component}() {{\n"));
                    b.push_str("  return (\n    <main>\n");
                    b.push_str(&format!("      <h1>{title}</h1>\n"));
                    b.push_str("      <ul>\n        {posts.map((post) => (\n          <li>\n            <Link href={");
                    let base = rel.trim_end_matches(".tsx");
                    let base = base.strip_suffix("/index").unwrap_or(base);
                    b.push_str(&format!("`/{base}/${{post.slug}}`"));
                    b.push_str("}>{post.data.title}</Link>\n          </li>\n        ))}\n      </ul>\n    </main>\n  );\n}\n");
                } else {
                    let param = dynamic_param_of(rel);
                    b.push_str(&format!("export function generateStaticParams() {{\n  return getCollection({q}).map((p) => ({{ {param}: p.slug }}));\n}}\n\n"));
                    b.push_str(&format!(
                        "export default function {component}({{ params }}) {{\n"
                    ));
                    b.push_str(&format!("  const item = getCollection({q}).find((p) => p.slug === params.{param});\n"));
                    b.push_str("\n  if (!item) return <main><h1>Not found</h1></main>;\n\n");
                    b.push_str("  return (\n    <main>\n      <Head>\n        <title>{item.data.title}</title>\n      </Head>\n      <h1>{item.data.title}</h1>\n      <div class=\"body\" dangerouslySetInnerHTML={{ __html: item.html }}></div>\n    </main>\n  );\n}\n");
                }
            }
        }
        Ok(b)
    }

    /// Go's renderContentEntry.
    fn render_content_entry(
        &self,
        col: &str,
        m: &serde_json::Map<String, Value>,
    ) -> Result<(String, String), String> {
        if col.is_empty() {
            return Err("contentEntry requires a collection".into());
        }
        let slug = m.get("slug").and_then(|v| v.as_str()).unwrap_or("");
        if slug.is_empty() {
            return Err("contentEntry requires a slug".into());
        }
        let dir = self
            .content_collections()
            .get(col)
            .map(|c| c.dir.clone())
            .unwrap_or_default();
        if dir.is_empty() {
            return Err(format!(
                "unknown collection {}{NO_COLLECTION_HINT}",
                super::policy::quote(col)
            ));
        }
        let rel = krate_config::paths::clean(&format!("{dir}/{slug}.md"));
        Ok((
            rel,
            render_markdown_entry(m, &format!("Content for **{slug}**.")),
        ))
    }

    pub(super) fn create_page(&self, a: &Value) -> ToolResult {
        let route_arg = match super::tools::require_str(a, "route") {
            Ok(r) => r,
            Err(r) => return r,
        };
        let apply = arg_bool(a, "apply", false);
        let route = super::pages::normalize_route(&route_arg);
        if route == "/" || route.is_empty() {
            return error("a non-root route is required");
        }
        let clean = route.trim_start_matches('/');
        if Path::new(clean).is_absolute() {
            return error(format!("invalid route: {route_arg}"));
        }
        let rel = match route_to_page_file(clean) {
            Ok(r) => r,
            Err(e) => return error(e),
        };
        let cfg = match self.config() {
            Ok(c) => c,
            Err(e) => return error(e),
        };
        let pages_dir = self.root.join(&cfg.pages_dir);
        let abs = pages_dir.join(&rel);
        let display = self.rel_to_root(&abs);
        let mut content = arg_str(a, "content");
        if content.is_empty() {
            let mut tmpl = arg_str(a, "template");
            if tmpl.is_empty() {
                tmpl = "static".into();
            }
            if !matches!(
                tmpl.as_str(),
                "static" | "content-list" | "detail" | "blank"
            ) {
                return error(format!(
                    "unknown template: {tmpl} (static|content-list|detail|blank)"
                ));
            }
            content = match self.render_page_template(&tmpl, &rel, a) {
                Ok(c) => c,
                Err(e) => return error(e),
            };
        }
        let mut entry: Option<(String, String)> = None;
        if !arg_bool(a, "withEntry", false)
            && let Some(m) = arg_map(a, "contentEntry")
        {
            let mut col = arg_str(a, "collection");
            if col.is_empty() {
                col = self.infer_collection(&route);
            }
            match self.render_content_entry(&col, &m) {
                Ok(e) => entry = Some(e),
                Err(e) => return error(e),
            }
        }
        let layout = (arg_bool(a, "withLayout", false) && !pages_dir.join("_layout.tsx").exists())
            .then(|| ("_layout.tsx".to_string(), DEFAULT_LAYOUT.to_string()));
        let mut reports = vec![
            format!("diff --git a/{display} b/{display}"),
            unified_diff(&display, "", &content),
        ];
        for (r, c) in entry.iter().chain(layout.iter()) {
            reports.push(format!("diff --git {r}"));
            reports.push(unified_diff(r, "", c));
        }
        if !apply {
            return text(format!(
                "Dry run (apply: true to write). Would create:\n\n{}",
                reports.join("\n")
            ));
        }
        let (abs, page_rel) = match self.resolve_edit_target(&display) {
            Ok(v) => v,
            Err(e) => return error(e),
        };
        if abs.exists() {
            return error(format!("page already exists: {display}"));
        }
        let mut tx = super::tx::Transaction::new(&self.root, &self.policy);
        if let Err(e) = super::files::validate_source(&page_rel, &content) {
            return error(e);
        }
        if let Err(e) = tx.stage_write(&abs, &page_rel, &content, "") {
            return error(e);
        }
        let mut created = vec![display.clone()];
        if let Some((erel, ec)) = &entry {
            let (eabs, erel2) = match self.resolve_edit_target(erel) {
                Ok(v) => v,
                Err(e) => return error(e),
            };
            if eabs.exists() {
                return error(format!("content entry already exists: {erel}"));
            }
            if let Err(e) = tx.stage_write(&eabs, &erel2, ec, "") {
                return error(e);
            }
            created.push(erel.clone());
        }
        if let Some((lrel, lc)) = &layout {
            let lproj = self.rel_to_root(&pages_dir.join("_layout.tsx"));
            let (labs, lrel2) = match self.resolve_edit_target(&lproj) {
                Ok(v) => v,
                Err(e) => return error(e),
            };
            if let Err(e) = super::files::validate_source(&lrel2, lc) {
                return error(e);
            }
            if let Err(e) = tx.stage_write(&labs, &lrel2, lc, "") {
                return error(e);
            }
            created.push(lrel.clone());
        }
        if let Err(e) = tx.commit() {
            return error(e);
        }
        let problems = self.content_problems();
        if !problems.is_empty() {
            return error(format!(
                "created files but type generation reported:\n{}",
                problems.join("\n")
            ));
        }
        text(format!(
            "Created {}\n\n{}",
            created.join(", "),
            reports.join("\n")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_names_and_entries_follow_go() {
        assert_eq!(page_component_name("blog/[slug].tsx"), "Slug");
        assert_eq!(page_component_name("about-us.tsx"), "AboutUs");
        assert_eq!(
            humanize_route("/docs/getting-started"),
            "Docs Getting started"
        );
        assert_eq!(dynamic_param_of("blog/[...rest].tsx"), "rest");
        assert!(route_to_page_file("a/../b").is_err());
        assert_eq!(trim_ext("a.b/c.md"), "a.b/c");
        assert_eq!(trim_ext("a.b/c"), "a.b/c");
        let m: serde_json::Map<String, Value> = serde_json::from_str(
            r#"{"slug":"x","title":"Hi","tags":["a",1],"n":1.5,"ok":true,"meta":{"b":1,"a":"z"}}"#,
        )
        .unwrap();
        assert_eq!(
            render_markdown_entry(&m, "Body"),
            "---\nmeta: map[a:z b:1]\nn: 1.5\nok: true\ntags: [a, 1]\ntitle: Hi\n---\n\nBody\n"
        );
        assert!(validate_slug("../x").is_err());
        assert!(validate_slug("a/b").is_ok());
    }
}
