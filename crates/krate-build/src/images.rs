//! `<Image>`: responsive variants (placeholder until the image stage).

use std::io;
use std::path::Path;

use krate_diag::Diagnostic;

/// What the image stage did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub sources: usize,
    pub variants: usize,
    pub cache_hits: usize,
}

#[derive(Debug)]
pub struct Images {}

impl Images {
    pub fn new(_root: &Path, _public: &Path, _cfg: &krate_config::Config) -> Self {
        Images {}
    }

    pub fn render(
        &self,
        _tag: &krate_ir::ir::Builtin<'_>,
        _file: &str,
    ) -> Result<Option<String>, Box<Diagnostic>> {
        Ok(None)
    }

    pub fn write_variants(&self, _out: &Path) -> io::Result<Report> {
        Ok(Report::default())
    }
}
