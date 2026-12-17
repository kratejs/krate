//! The docs search index for `search.engine: "pagefind"`: Pagefind's
//! index and client bundle (`<out>/pagefind/`), built in process from the
//! staged pages, with the Pagefind library the CLI uses.
//!
//! Pages are added in file order and Pagefind names its files by their
//! content, so the output is the same for every build of the same pages.
//! As with the CLI, a site whose pages mark their content with
//! `data-pagefind-body` (docs pages do) indexes only those pages; heading
//! anchors are left out of the text.

use std::path::Path;

/// Pagefind settings from the docs plugin's `search.pagefind`.
#[derive(Clone, Debug)]
pub struct Options {
    /// The directory below the output (`pagefind`).
    pub subdir: String,
    pub exclude_selectors: Vec<String>,
    pub force_language: Option<String>,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            subdir: "pagefind".into(),
            exclude_selectors: vec![".heading-anchor".into()],
            force_language: None,
        }
    }
}

/// Indexes the HTML files of a staged output and writes the bundle into
/// it. Returns the number of files written.
#[cfg(feature = "pagefind")]
pub fn index(out: &Path, html_files: &[String], opts: &Options) -> Result<usize, String> {
    use pagefind::api::PagefindIndex;
    use pagefind::options::PagefindServiceConfig;

    let builder =
        PagefindServiceConfig::builder().exclude_selectors(opts.exclude_selectors.clone());
    let config = match &opts.force_language {
        Some(lang) => builder.force_language(lang.clone()).build(),
        None => builder.build(),
    };
    let pages: Vec<(String, String)> = html_files
        .iter()
        .filter_map(|f| {
            let html = std::fs::read_to_string(out.join(f)).ok()?;
            Some((f.clone(), html))
        })
        .collect();
    // Pagefind is async and spawns blocking tasks: it runs on a runtime
    // of its own, on a thread that is not one of the build's workers.
    let files = std::thread::scope(|s| {
        s.spawn(|| {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| e.to_string())?;
            rt.block_on(async {
                let mut index = PagefindIndex::new(Some(config)).map_err(|e| e.to_string())?;
                for (file, html) in pages {
                    index
                        .add_html_file(Some(file), None, html)
                        .await
                        .map_err(|e| e.to_string())?;
                }
                index.get_files().await.map_err(|e| e.to_string())
            })
        })
        .join()
        .unwrap_or_else(|_| Err("pagefind panicked".into()))
    })?;
    let dir = out.join(&opts.subdir);
    let mut n = 0;
    for f in files {
        let dest = dir.join(&f.filename);
        crate::precompress::write_atomic(&dest, &f.contents).map_err(|e| e.to_string())?;
        n += 1;
    }
    Ok(n)
}

/// Without the `pagefind` feature the index is not built.
#[cfg(not(feature = "pagefind"))]
pub fn index(_out: &Path, _html_files: &[String], _opts: &Options) -> Result<usize, String> {
    Err("this build of Krate has no Pagefind indexer (the pagefind feature)".into())
}
