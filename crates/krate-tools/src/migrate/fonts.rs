//! next/font imports (Go's fonts.go): Google fonts through generated CSS
//! (self-hosted when the files download), next/font/local and geist fonts
//! as @font-face CSS with the files copied into public/.

use std::collections::{BTreeMap, BTreeSet};

use super::fontmetrics::FontMetricsSource;
use super::fonts_google::{GoogleFontSpec, GoogleFonts, google_family_name, self_host_google_font};
use super::fonts_local::{LocalFonts, PUBLIC_FONT_DIR};
use super::jsscan::{font_slug, insert_import_after_directive};
use super::nextroutes::{relative_module_path, replace_module};
use super::types::{FileKind, ManualItem, PlannedFile, Report, Severity};
use super::util::re;

const NEXT_FONT_HELPER: &str = "src/migrated/next-font.ts";
const NEXT_FONT_CSS: &str = "src/migrated/next-fonts.css";

re!(
    pub(crate) FONT_GOOGLE_IMPORT,
    r#"import\s+(?:type\s+)?\{([^}]*)\}\s+from\s+["']next/font/google["']"#
);
re!(
    pub(crate) FONT_LOCAL_IMPORT,
    r#"import\s+([A-Za-z_$][\w$]*)\s+from\s+["']next/font/local["']\s*;?[ \t]*\r?\n?"#
);

fn preload_link(u: &str) -> String {
    format!("<link rel=\"preload\" href=\"{u}\" as=\"font\" type=\"font/woff2\" crossorigin>")
}

/// Rewrites next/font imports.
pub(crate) fn migrate_next_fonts(rep: &mut Report, root: &str) {
    let mut lf = LocalFonts::new(root);
    let mut gf = GoogleFonts::new(FontMetricsSource::new(root));
    let mut fonts: BTreeSet<String> = BTreeSet::new();
    let mut helper_use: BTreeSet<String> = BTreeSet::new();
    let mut google_manual: Vec<ManualItem> = Vec::new();
    let n = rep.files.len();
    for i in 0..n {
        let f = &rep.files[i];
        if f.kind == FileKind::Public || f.content.is_empty() {
            continue;
        }
        let mut src = f.text();
        let mut bindings: BTreeMap<String, String> = BTreeMap::new();
        for m in FONT_GOOGLE_IMPORT.captures_iter(&src) {
            for item in m[1].split(',') {
                let mut name = item.trim();
                let mut local = "";
                if let Some(idx) = name.find(" as ") {
                    local = name[idx + 4..].trim();
                    name = name[..idx].trim();
                }
                if !name.is_empty() {
                    fonts.insert(name.to_string());
                    if local.is_empty() {
                        local = name;
                    }
                    bindings.insert(local.to_string(), name.to_string());
                }
            }
        }
        if !bindings.is_empty() && !f.source.is_empty() {
            let source = f.source.clone();
            let mut scratch = Report::default();
            let (out, left) = gf.rewrite_calls(&mut scratch, &source, &src, &bindings);
            google_manual.extend(scratch.manual);
            helper_use.extend(left.into_values());
            if out != src {
                src = out;
                let f = &mut rep.files[i];
                f.set_text(src.clone());
                f.rewrites
                    .push("migrated next/font/google calls to generated CSS".into());
            }
        } else {
            helper_use.extend(bindings.into_values());
        }
        let f = &mut rep.files[i];
        if let Some(out) = lf.rewrite(f, &src) {
            let out = insert_import_after_directive(
                &out,
                &format!(
                    "import \"{}\";\n",
                    relative_module_path(&f.target, NEXT_FONT_CSS)
                ),
            );
            f.set_text(out);
            f.dependencies.push(NEXT_FONT_CSS.into());
        }
    }
    rep.manual.extend(google_manual);
    rep.manual.append(&mut lf.manual);
    rep.files.append(&mut lf.pending);
    for u in &lf.preload {
        rep.head_links.push(preload_link(u));
    }
    if fonts.is_empty() && !lf.used() {
        return;
    }
    for exp in &helper_use {
        gf.add(GoogleFontSpec {
            family: google_family_name(exp),
            variable: format!("--font-{}", font_slug(exp)),
            ..Default::default()
        });
    }
    gf.order.sort_by(|a, b| a.id.cmp(&b.id));
    let mut css = String::new();
    let mut imports = BTreeSet::new();
    let mut self_hosted_css = String::new();
    let mut self_hosted_files: Vec<PlannedFile> = Vec::new();
    let mut self_hosted_preloads = Vec::new();
    let mut any_remote_google = false;
    for o in &gf.order {
        if !imports.insert(o.url.clone()) {
            continue;
        }
        match self_host_google_font(&o.url, &o.id, rep.offline) {
            Some((local_css, files, preloads)) => {
                self_hosted_css.push_str(&local_css);
                if !local_css.ends_with('\n') {
                    self_hosted_css.push('\n');
                }
                self_hosted_files.extend(files);
                self_hosted_preloads.extend(preloads);
            }
            None => {
                any_remote_google = true;
                css.push_str(&format!(
                    "@import url({});\n",
                    krate_config::json::go_quote(&o.url)
                ));
            }
        }
    }
    if !self_hosted_css.is_empty() {
        css.push_str(&format!(
            "\n/* Google fonts self-hosted into public/{PUBLIC_FONT_DIR}. */\n"
        ));
        css.push_str(&self_hosted_css);
    }
    rep.files.extend(self_hosted_files);
    for u in &self_hosted_preloads {
        rep.head_links.push(preload_link(u));
    }
    if !gf.order.is_empty() {
        css.push_str("\n/* Google fonts loaded by the migration helper. */\n");
    }
    let mut faces = BTreeSet::new();
    for o in &gf.order {
        if let Some(face) = &o.face
            && faces.insert(face.name.clone())
        {
            css.push_str(&face.css());
        }
    }
    for o in &gf.order {
        css.push_str(&o.css());
    }
    if lf.used() {
        if !gf.order.is_empty() {
            css.push('\n');
        }
        css.push_str(&format!(
            "/* Local and geist fonts, self-hosted from public/{PUBLIC_FONT_DIR}. */\n"
        ));
        css.push_str(&lf.css);
    }
    let mut helper = String::from(
        "import \"./next-fonts.css\";\n\nfunction __krateFont(family: string): any {\n  const slug = family.toLowerCase().replace(/[^a-z0-9]+/g, \"-\").replace(/^-|-$/g, \"\");\n  return (_options?: any) => ({\n    className: \"krate-font-\" + slug,\n    variable: \"krate-font-\" + slug + \"-variable\",\n    style: { fontFamily: family },\n  });\n}\n\n",
    );
    for name in &fonts {
        helper.push_str(&format!(
            "export const {name} = __krateFont({});\n",
            krate_config::json::go_quote(&google_family_name(name))
        ));
    }
    if !fonts.is_empty() {
        for f in rep.files.iter_mut() {
            let src = f.text();
            if !src.contains("next/font/google") {
                continue;
            }
            let rel = relative_module_path(&f.target, NEXT_FONT_HELPER);
            f.set_text(replace_module(&src, "next/font/google", &rel));
            f.rewrites
                .push("rewrote next/font imports to generated helper".into());
            f.dependencies.push(NEXT_FONT_HELPER.into());
            f.dependencies.push(NEXT_FONT_CSS.into());
        }
    }
    if rep.files.iter().any(|f| f.target == NEXT_FONT_HELPER) {
        rep.warn("next-font helper already planned; next/font imports use it");
        return;
    }
    let mut css_file = PlannedFile::new(FileKind::Asset, "", NEXT_FONT_CSS).with_content(css);
    css_file.rewrites.push("generated font CSS".into());
    rep.files.push(css_file);
    if fonts.is_empty() {
        return;
    }
    let mut helper_file =
        PlannedFile::new(FileKind::Asset, "", NEXT_FONT_HELPER).with_content(helper);
    helper_file
        .rewrites
        .push("generated next/font helper".into());
    rep.files.push(helper_file);
    if any_remote_google {
        rep.warn("next/font/google fonts load from fonts.googleapis.com at runtime (the migrator does not download font files, unlike next/font which self-hosts them); to self-host, download the font files, declare them with @font-face in src/migrated/next-fonts.css (or migrate to next/font/local) and remove the @import lines");
        rep.head_links
            .push("<link rel=\"preconnect\" href=\"https://fonts.googleapis.com\">".into());
        rep.head_links.push(
            "<link rel=\"preconnect\" href=\"https://fonts.gstatic.com\" crossorigin>".into(),
        );
    }
    let no_face: Vec<String> = gf
        .order
        .iter()
        .filter(|o| o.face.is_none() && !o.spec.no_adjust)
        .map(|o| o.spec.family.clone())
        .collect();
    if !no_face.is_empty() {
        rep.manual.push(ManualItem {
            source: NEXT_FONT_CSS.into(),
            reason: format!("next/font adds a metric-adjusted fallback face and preloads the font files; the migration could not write the fallback face for {} (the project has no next package with font metrics) and does not preload files it has not downloaded", no_face.join(", ")),
            hint: "for each family add a face that takes the same space as the web font, so text does not jump when it arrives: @font-face { font-family: \"Inter Fallback\"; src: local(\"Arial\"); size-adjust: 107%; ascent-override: 90%; descent-override: 22%; line-gap-override: 0%; } (Times New Roman for a serif family; take the numbers from the font's metrics, for example with capsize) and list it after the family in the font stack; once the files are self-hosted add <link rel=\"preload\" as=\"font\" type=\"font/woff2\" crossorigin href=\"/fonts/Inter.woff2\"> to the head config".into(),
            severity: Severity::Advisory,
        });
    }
}
