//! CSS pipeline: lightningcss parsing/scoping/minification plus Krate's
//! Tailwind utility generator and reactive CSS signals (csssignals).

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CompiledStyles {
    pub css: String,
    pub module_exports: Vec<(String, String)>,
    pub asset_deps: Vec<String>,
}
