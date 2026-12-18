//! The per-page plugin hooks of a build, called on the page workers.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use krate_diag::{Diagnostic, Severity};

use super::{MarkdownCtx, PageCtx, PageResult, ParseCtx, PluginHost, RenderCtx};

/// The plugin's page HTML with what it added around the page's own HTML
/// between `<!--krate:plugin-->` markers, which hydration passes over
/// (otherwise the added nodes would not match the page's tree and be
/// replaced). HTML the plugin rewrote inside the page is kept as written.
fn bracket_additions(before: &str, after: String) -> String {
    if after == before || before.is_empty() {
        return after;
    }
    let Some(at) = after.find(before) else {
        return after;
    };
    let mark = |s: &str| {
        if s.is_empty() {
            String::new()
        } else {
            format!("<!--krate:plugin-->{s}<!--/krate:plugin-->")
        }
    };
    format!(
        "{}{before}{}",
        mark(&after[..at]),
        mark(&after[at + before.len()..])
    )
}

/// The page hooks of one build and what they produced: failures, the
/// stylesheets plugins injected and each page's result for AfterBuild.
#[derive(Debug)]
pub struct PageRun {
    pub host: Arc<PluginHost>,
    diagnostics: Mutex<Vec<Diagnostic>>,
    /// Injected CSS by output path (`_krate/plugin.<hash>.css`): pages
    /// injecting the same CSS share one file.
    css: Mutex<BTreeMap<String, String>>,
    results: Mutex<BTreeMap<String, PageResult>>,
}

impl PageRun {
    pub fn new(host: Arc<PluginHost>) -> PageRun {
        PageRun {
            host,
            diagnostics: Mutex::default(),
            css: Mutex::default(),
            results: Mutex::default(),
        }
    }

    /// Records a hook failure: the build reports it and fails, and the
    /// page keeps what it had.
    pub fn failed(&self, hook: &str, page: &Path, err: &str) {
        self.diagnostics.lock().expect("plugin diagnostics").push(
            Diagnostic::error(format!("{hook} ({}): {err}", page.display()))
                .with_hint("a community plugin's hook failed; see the plugin's message"),
        );
    }

    /// Records a warning (a docs Markdown transform that failed keeps the
    /// page's own HTML, as in Go).
    pub fn warn(&self, msg: String) {
        self.diagnostics
            .lock()
            .expect("plugin diagnostics")
            .push(Diagnostic::error(msg).with_severity(Severity::Warning));
    }

    pub fn take_diagnostics(&self) -> Vec<Diagnostic> {
        std::mem::take(&mut *self.diagnostics.lock().expect("plugin diagnostics"))
    }

    /// The injected stylesheets: (path relative to the output, CSS).
    pub fn stylesheets(&self) -> Vec<(String, String)> {
        self.css
            .lock()
            .expect("plugin css")
            .iter()
            .map(|(p, c)| (p.clone(), c.clone()))
            .collect()
    }

    /// Each page's result, ordered by output file.
    pub fn results(&self) -> Vec<PageResult> {
        self.results
            .lock()
            .expect("plugin results")
            .values()
            .cloned()
            .collect()
    }

    /// AfterParse, before the page's module compiles.
    pub fn parsed(&self, source: &Path) {
        if !self.host.has("AfterParse") {
            return;
        }
        let mut ctx = ParseCtx {
            page: source.to_string_lossy().into_owned(),
            program: None,
        };
        if let Err(e) = self.host.after_parse(&mut ctx) {
            self.failed("AfterParse", source, &e);
        }
    }

    /// AfterRender over the page's own HTML, then AfterMarkdownParse for a
    /// Markdown page. Returns the head markup and stylesheets to add.
    pub fn rendered(
        &self,
        source: &Path,
        out_name: &str,
        html: &mut String,
        has_js: bool,
    ) -> (String, Vec<String>) {
        let page = source.to_string_lossy().into_owned();
        let mut head = String::new();
        let mut styles = Vec::new();
        if self.host.has("AfterRender") {
            let mut ctx = RenderCtx {
                page: page.clone(),
                html: std::mem::take(html),
                head_html: String::new(),
                has_js,
                raw_css: String::new(),
            };
            let before = ctx.html.clone();
            match self.host.after_render(&mut ctx) {
                Ok(()) => {
                    *html = bracket_additions(&before, ctx.html);
                    head = ctx.head_html;
                    let css = ctx.raw_css.trim_start_matches('\n');
                    if !css.trim().is_empty() {
                        styles.push(self.stylesheet(css));
                    }
                }
                Err(e) => {
                    *html = before;
                    self.failed("AfterRender", source, &e);
                }
            }
        }
        let markdown = matches!(
            source.extension().and_then(|e| e.to_str()),
            Some("md" | "mdx")
        );
        if markdown && self.host.has("AfterMarkdownParse") {
            let mut ctx = MarkdownCtx {
                page,
                html: html.clone(),
                title: String::new(),
                route: out_name.to_owned(),
            };
            let before = html.clone();
            match self.host.after_markdown(&mut ctx) {
                Ok(()) => *html = bracket_additions(&before, ctx.html),
                Err(e) => self.failed("AfterMarkdownParse", source, &e),
            }
        }
        (head, styles)
    }

    /// The path of the shared stylesheet holding `css`.
    fn stylesheet(&self, css: &str) -> String {
        let hash = blake3::hash(css.as_bytes()).to_hex();
        let path = format!("_krate/plugin.{}.css", &hash[..10]);
        self.css
            .lock()
            .expect("plugin css")
            .entry(path.clone())
            .or_insert_with(|| css.to_owned());
        path
    }

    /// AfterPage over the page with its layouts (`body`, `head`), then
    /// keeps the result for AfterBuild.
    #[allow(clippy::too_many_arguments)]
    pub fn finished(
        &self,
        source: &Path,
        html_file: &str,
        out_name: &str,
        error_page: bool,
        has_js: bool,
        body: &mut String,
        head: &mut String,
    ) {
        let page = source.to_string_lossy().into_owned();
        if self.host.has("AfterPage") {
            let mut ctx = PageCtx {
                page: page.clone(),
                out_name: out_name.to_owned(),
                html: body.clone(),
                head_html: head.clone(),
                has_js,
                is_error_page: error_page,
            };
            match self.host.after_page(&mut ctx) {
                Ok(()) => {
                    *body = ctx.html;
                    *head = ctx.head_html;
                }
                Err(e) => self.failed("AfterPage", source, &e),
            }
        }
        if self.host.has("AfterBuild") {
            self.results.lock().expect("plugin results").insert(
                html_file.to_owned(),
                PageResult {
                    page,
                    out_name: out_name.to_owned(),
                    html: body.clone(),
                    head_html: head.clone(),
                    has_js,
                    is_error_page: error_page,
                },
            );
        }
    }

    /// `markdown.plugins` over a docs page's Markdown HTML.
    pub fn docs_markdown(&self, source: &Path, title: &str, url: &str, html: String) -> String {
        let mut ctx = MarkdownCtx {
            page: source.to_string_lossy().into_owned(),
            html: html.clone(),
            title: title.to_owned(),
            route: url.to_owned(),
        };
        match self.host.markdown_transforms(&mut ctx) {
            Ok(()) => ctx.html,
            Err(e) => {
                self.warn(format!("markdown plugin ({}): {e}", source.display()));
                html
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::bracket_additions;

    #[test]
    fn additions_around_the_page_are_bracketed() {
        assert_eq!(
            bracket_additions("<p>a</p>", "<div>b</div><p>a</p>".into()),
            "<!--krate:plugin--><div>b</div><!--/krate:plugin--><p>a</p>"
        );
        assert_eq!(
            bracket_additions("<p>a</p>", "<p>a</p><i></i>".into()),
            "<p>a</p><!--krate:plugin--><i></i><!--/krate:plugin-->"
        );
        assert_eq!(bracket_additions("<p>a</p>", "<p>x</p>".into()), "<p>x</p>");
    }
}
